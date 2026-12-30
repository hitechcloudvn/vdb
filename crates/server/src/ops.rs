//! Hàng đợi thao tác bền vững: mỗi thao tác chạy lại được từ đầu nếu tiến trình chết giữa chừng.
use crate::{App, Shared, billing, pitr, engines::{Cluster, import::Source, restore_path}, models::*, placement};
use anyhow::{Context, Result, bail};
use futures_util::{StreamExt, TryStreamExt, future::try_join_all};
use object_store::{ObjectStoreExt, buffered::BufWriter, path::Path as ObjPath};
use serde_json::{Value, json};
use sqlx::PgExecutor;
use std::time::Duration;
use uuid::Uuid;
use vdb_core::{Family, state};

const MAX_ATTEMPTS: i32 = 3;

pub async fn enqueue(db: impl PgExecutor<'_>, instance: Uuid, kind: &str, payload: Value, actor: &str) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO operations (id, instance_id, kind, payload, actor) VALUES ($1,$2,$3,$4,$5)")
        .bind(id).bind(instance).bind(kind).bind(payload).bind(actor).execute(db).await?;
    Ok(id)
}

pub async fn run(app: Shared) -> Result<()> {
    let worker = Uuid::now_v7().to_string();
    loop {
        let op: Option<Operation> = match sqlx::query_as(
            "UPDATE operations SET status = 'running', worker = $1, attempts = attempts + 1, lease_until = now() + interval '60 seconds'
             WHERE id = (SELECT id FROM operations
                         WHERE (status = 'queued' AND run_after <= now()) OR (status = 'running' AND lease_until < now())
                         ORDER BY created_at FOR UPDATE SKIP LOCKED LIMIT 1)
             RETURNING *").bind(&worker).fetch_optional(&app.db).await {
            Ok(op) => op,
            Err(e) => {
                tracing::error!("đọc hàng đợi: {e}");
                None
            }
        };
        let Some(op) = op else {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        };
        tracing::info!(op = %op.id, kind = op.kind, instance = %op.instance_id, "bắt đầu");
        let result = tokio::select! {
            r = execute(&app, &op) => r,
            // Mất quyền giữ thao tác: dừng ngay để không có hai worker cùng sửa một instance.
            () = keep_lease(&app, op.id, &worker) => { tracing::warn!(op = %op.id, "mất lease"); continue }
        };
        if let Err(e) = finish(&app, &op, result).await {
            tracing::error!(op = %op.id, "ghi kết quả thao tác: {e:#}");
        }
    }
}

async fn keep_lease(app: &App, id: Uuid, worker: &str) {
    let mut last_ok = tokio::time::Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(15)).await;
        match sqlx::query("UPDATE operations SET lease_until = now() + interval '60 seconds' WHERE id = $1 AND worker = $2 AND status = 'running'")
            .bind(id).bind(worker).execute(&app.db).await {
            Ok(r) if r.rows_affected() == 0 => return,
            Ok(_) => last_ok = tokio::time::Instant::now(),
            Err(_) if last_ok.elapsed() > Duration::from_secs(50) => return,
            Err(_) => {}
        }
    }
}

async fn finish(app: &App, op: &Operation, result: Result<()>) -> Result<()> {
    let Err(e) = result else {
        sqlx::query("UPDATE operations SET payload = payload - 'source', status = 'succeeded', error = NULL, finished_at = now(), lease_until = NULL WHERE id = $1").bind(op.id).execute(&app.db).await?;
        tracing::info!(op = %op.id, kind = op.kind, "xong");
        return Ok(());
    };
    let msg = format!("{e:#}");
    tracing::warn!(op = %op.id, kind = op.kind, attempt = op.attempts, "lỗi: {msg}");
    // Nguồn dữ liệu do khách khai, thử lại ngay thường vẫn lỗi như cũ.
    if op.attempts < MAX_ATTEMPTS && op.kind != "import" {
        sqlx::query("UPDATE operations SET status = 'queued', error = $2, run_after = now() + interval '20 seconds' * attempts, lease_until = NULL WHERE id = $1")
            .bind(op.id).bind(msg).execute(&app.db).await?;
        return Ok(());
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE operations SET payload = payload - 'source', status = 'failed', error = $2, finished_at = now(), lease_until = NULL WHERE id = $1").bind(op.id).bind(&msg).execute(&mut *tx).await?;
    match op.kind.as_str() {
        "backup" => {
            sqlx::query("UPDATE backups SET state = 'failed', error = $2, completed_at = now() WHERE id = ($1->>'backup_id')::uuid").bind(&op.payload).bind(&msg).execute(&mut *tx).await?;
        }
        // Primary vẫn phục vụ, monitor sẽ xếp lại việc dựng replica.
        "rebuild" | "import" => {}
        _ => set_state(&mut *tx, op.instance_id, state::ERROR, Some("Thao tác gần nhất thất bại, đội vận hành đã được báo")).await?,
    }
    tx.commit().await?;
    Ok(())
}

pub async fn step(app: &App, op: &Operation, text: &str) -> Result<()> {
    sqlx::query("UPDATE operations SET step = $2 WHERE id = $1").bind(op.id).bind(text).execute(&app.db).await?;
    Ok(())
}

pub async fn set_state(db: impl PgExecutor<'_>, id: Uuid, s: &str, reason: Option<&str>) -> sqlx::Result<()> {
    sqlx::query("UPDATE instances SET state = $2, state_reason = $3 WHERE id = $1").bind(id).bind(s).bind(reason).execute(db).await?;
    Ok(())
}

async fn member_state(app: &App, m: &Member, s: &str) -> Result<()> {
    sqlx::query("UPDATE members SET state = $2, healthy = ($2 = 'ready'), failures = 0 WHERE id = $1").bind(m.id).bind(s).execute(&app.db).await?;
    Ok(())
}

fn clustered(c: &Cluster) -> bool {
    matches!(c.engine().family(), Family::Search | Family::Streaming)
}

async fn execute(app: &App, op: &Operation) -> Result<()> {
    let id = op.instance_id;
    match op.kind.as_str() {
        "provision" => {
            step(app, op, "Chọn node").await?;
            placement::place(app, id).await?;
            build(app, op).await?;
            set_state(&app.db, id, state::RUNNING, None).await?;
        }
        "apply" => {
            placement::resize(app, id).await?;
            rolling(app, op).await?;
            set_state(&app.db, id, state::RUNNING, None).await?;
        }
        "scale" => {
            scale(app, op).await?;
            set_state(&app.db, id, state::RUNNING, None).await?;
        }
        "restart" => {
            let c = placement::load(app, id).await?;
            for m in rolling_order(&c) {
                step(app, op, &format!("Khởi động lại node {}", m.ordinal)).await?;
                c.host(m)?.restart(&m.container()).await?;
                c.wait_ready(m).await?;
            }
            set_state(&app.db, id, state::RUNNING, None).await?;
        }
        "start" => {
            let c = placement::load(app, id).await?;
            step(app, op, "Khởi động các node").await?;
            for m in &c.members {
                c.host(m)?.start(&m.container()).await?;
            }
            try_join_all(c.members.iter().map(|m| c.wait_ready(m))).await?;
            set_state(&app.db, id, state::RUNNING, None).await?;
        }
        "stop" => {
            let c = placement::load(app, id).await?;
            // Dừng primary trước để replica nhận nốt dữ liệu.
            for m in rolling_order(&c).into_iter().rev() {
                step(app, op, &format!("Dừng node {}", m.ordinal)).await?;
                c.host(m)?.stop(&m.container()).await?;
            }
            sqlx::query("UPDATE members SET healthy = false WHERE instance_id = $1").bind(id).execute(&app.db).await?;
            let to = op.payload["state"].as_str().unwrap_or(state::STOPPED);
            set_state(&app.db, id, to, op.payload["reason"].as_str()).await?;
        }
        "failover" => {
            failover(app, op).await?;
            set_state(&app.db, id, state::RUNNING, None).await?;
        }
        "rebuild" => rebuild_replicas(app, op).await?,
        "backup" if op.payload["pitr"] == true => {
            step(app, op, "Chụp bản nền để khôi phục về thời điểm").await?;
            pitr::base(app, op).await?;
        }
        "backup" => backup(app, op).await?,
        "import" => {
            let sealed = op.payload["source"].as_str().context("thiếu thông tin nguồn")?;
            let src: Source = serde_json::from_str(&app.vault.open(sealed)?)?;
            step(app, op, &format!("Chép dữ liệu vào {}", src.target)).await?;
            let ip = crate::alerts::resolve(app, &src.host, src.port).await?[0].ip();
            crate::engines::import::run(&placement::load(app, id).await?, &src, ip).await?;
        }
        "delete" => delete(app, op).await?,
        k => bail!("loại thao tác lạ: {k}"),
    }
    Ok(())
}

/// Dựng mọi member chưa sẵn sàng.
async fn build(app: &App, op: &Operation) -> Result<()> {
    let c = placement::load(app, op.instance_id).await?;
    if clustered(&c) {
        if c.members.iter().all(|m| m.state == "ready") {
            return Ok(());
        }
        step(app, op, "Khởi động các node").await?;
        try_join_all(c.members.iter().map(|m| c.recreate(m))).await?;
        step(app, op, "Chờ cụm hình thành").await?;
        try_join_all(c.members.iter().map(|m| c.wait_ready(m))).await?;
        step(app, op, "Tạo tài khoản").await?;
        c.bootstrap_primary(&c.members[0]).await?;
        for m in &c.members {
            member_state(app, m, "ready").await?;
        }
        return Ok(());
    }
    if c.primary()?.state != "ready" {
        let p = c.primary()?;
        let c = if c.inst.pitr_source.is_some() {
            pitr::restore(app, &c, p, op).await?;
            placement::load(app, op.instance_id).await?
        } else {
            step(app, op, "Khởi tạo node chính").await?;
            c.recreate(p).await?;
            c.wait_ready(p).await?;
            c
        };
        let p = c.primary()?;
        step(app, op, "Tạo database và tài khoản").await?;
        c.bootstrap_primary(p).await?;
        if let Some(b) = c.inst.restore_backup_id {
            step(app, op, "Khôi phục từ bản sao lưu").await?;
            restore(app, &c, p, b).await?;
        }
        member_state(app, p, "ready").await?;
    }
    rebuild_replicas(app, op).await
}

/// Dựng lại từ đầu mọi replica đang ở trạng thái pending.
async fn rebuild_replicas(app: &App, op: &Operation) -> Result<()> {
    let c = placement::load(app, op.instance_id).await?;
    for m in c.members.iter().filter(|m| m.role == "replica" && m.state == "pending") {
        step(app, op, &format!("Đồng bộ replica {}", m.ordinal)).await?;
        c.host(m)?.destroy(&m.container()).await?;
        c.recreate(m).await?;
        c.wait_ready(m).await?;
        c.bootstrap_replica(m).await?;
        // Đợi luồng sao chép chạy thật rồi mới đưa vào phục vụ.
        let mut last = Ok(0.0);
        for _ in 0..60 {
            last = c.lag(m).await;
            if last.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        last?;
        member_state(app, m, "ready").await?;
    }
    Ok(())
}

/// Replica trước, primary sau cùng.
fn rolling_order(c: &Cluster) -> Vec<&Member> {
    let mut v: Vec<&Member> = c.members.iter().collect();
    v.sort_by_key(|m| (m.role == "primary", m.ordinal));
    v
}

async fn rolling(app: &App, op: &Operation) -> Result<()> {
    let c = placement::load(app, op.instance_id).await?;
    let mut order = rolling_order(&c);
    if c.primary_first().await {
        order.rotate_right(1);
    }
    for m in order {
        step(app, op, &format!("Áp dụng cấu hình cho node {}", m.ordinal)).await?;
        c.catch_up(m).await;
        c.recreate(m).await?;
        c.wait_ready(m).await?;
    }
    Ok(())
}

async fn scale(app: &App, op: &Operation) -> Result<()> {
    let c = placement::load(app, op.instance_id).await?;
    let want = c.inst.node_count as usize;
    if c.members.len() > want {
        let mut extra: Vec<&Member> = c.members.iter().filter(|m| m.role == "replica").collect();
        extra.sort_by_key(|m| std::cmp::Reverse(m.ordinal));
        for m in extra.into_iter().take(c.members.len() - want) {
            step(app, op, &format!("Gỡ replica {}", m.ordinal)).await?;
            c.host(m)?.destroy(&m.container()).await?;
            sqlx::query("DELETE FROM members WHERE id = $1").bind(m.id).execute(&app.db).await?;
        }
        if want == 1 {
            sqlx::query("DELETE FROM endpoints WHERE instance_id = $1 AND kind = 'ro'").bind(op.instance_id).execute(&app.db).await?;
        }
        return Ok(());
    }
    placement::place(app, op.instance_id).await?;
    rebuild_replicas(app, op).await
}

async fn failover(app: &App, op: &Operation) -> Result<()> {
    let c = placement::load(app, op.instance_id).await?;
    let old = c.primary()?;
    // Chạy lại sau khi đã đổi vai trò thì không đổi thêm lần nữa.
    if op.payload["from"].as_str() == Some(&old.id.to_string()) {
        step(app, op, "Chọn replica").await?;
        let mut best: Option<(f64, &Member)> = None;
        for m in c.members.iter().filter(|m| m.role == "replica" && m.state == "ready") {
            if op.payload["target"].as_str().is_some_and(|t| t != m.id.to_string()) {
                continue;
            }
            // Primary chết thì liên kết sao chép báo lỗi; replica còn sống vẫn được chọn.
            if c.health(m).await.is_err() {
                continue;
            }
            let lag = c.lag(m).await.unwrap_or(m.lag_seconds.unwrap_or(1e6));
            if best.is_none_or(|(l, _)| lag < l) {
                best = Some((lag, m));
            }
        }
        let (_, new) = best.context("không có replica khoẻ để chuyển sang")?;
        step(app, op, "Dừng primary cũ").await?;
        // Node hỏng có thể không trả lời; gateway chỉ định tuyến theo vai trò trong DB nên ghi vẫn không tới nó.
        let stopped = tokio::time::timeout(Duration::from_secs(75), async { c.host(old)?.stop(&old.container()).await }).await;
        if !matches!(stopped, Ok(Ok(()))) && op.actor != "auto" {
            bail!("không dừng được primary cũ, huỷ chuyển đổi có kế hoạch");
        }
        step(app, op, &format!("Nâng node {} lên primary", new.ordinal)).await?;
        c.promote(new).await?;
        let mut tx = app.db.begin().await?;
        sqlx::query("UPDATE members SET role = 'replica', state = 'pending', healthy = false, lag_seconds = NULL WHERE instance_id = $1").bind(op.instance_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE members SET role = 'primary', state = 'ready', healthy = true, failures = 0 WHERE id = $1").bind(new.id).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    let c = placement::load(app, op.instance_id).await?;
    c.refresh_files(c.primary()?).await?;
    // Primary mới đã phục vụ. Node cũ có thể còn hỏng, monitor sẽ thử dựng lại sau.
    if let Err(e) = rebuild_replicas(app, op).await {
        tracing::warn!(instance = %op.instance_id, "chưa dựng lại được replica sau chuyển đổi: {e:#}");
    }
    Ok(())
}

pub fn backup_path(app: &App, id: Uuid, object: &str) -> ObjPath {
    app.store_prefix.clone().join(id.to_string()).join(object)
}

async fn backup(app: &App, op: &Operation) -> Result<()> {
    let bid: Uuid = op.payload["backup_id"].as_str().and_then(|s| s.parse().ok()).context("thiếu backup_id")?;
    let c = placement::load(app, op.instance_id).await?;
    // Ưu tiên replica để không gây tải lên primary.
    let mut src = c.primary()?;
    for m in c.members.iter().filter(|m| m.role == "replica" && m.state == "ready" && m.healthy) {
        if c.lag(m).await.is_ok_and(|l| l < 30.0) {
            src = m;
            break;
        }
    }
    let (mut objects, mut size) = (vec![], 0);
    for (name, cmd) in c.backup_streams()? {
        step(app, op, &format!("Sao lưu {name}")).await?;
        let mut w = BufWriter::new(app.store.clone(), backup_path(app, bid, &name));
        size += c.host(src)?.exec_to_store(&src.container(), &cmd, &mut w).await?;
        objects.push(name);
    }
    sqlx::query("UPDATE backups SET state = 'completed', objects = $2, databases = $3, size_bytes = $4, completed_at = now(), error = NULL WHERE id = $1")
        .bind(bid).bind(objects).bind(&c.databases).bind(size).execute(&app.db).await?;
    Ok(())
}

async fn restore(app: &App, c: &Cluster, m: &Member, backup: Uuid) -> Result<()> {
    let b: Backup = sqlx::query_as("SELECT * FROM backups WHERE id = $1 AND state = 'completed'").bind(backup).fetch_optional(&app.db).await?.context("bản sao lưu không còn")?;
    let path = restore_path(c.engine());
    for o in &b.objects {
        let got = app.store.get(&backup_path(app, b.id, o)).await?;
        let size = got.meta.size;
        let data = got.into_stream().map_err(std::io::Error::other).boxed();
        c.host(m)?.upload_stream(&m.container(), path, c.uid(), size, data).await?;
        c.restore_object(m, o).await.with_context(|| format!("khôi phục {o}"))?;
        c.sh(m, &format!("rm -f {path}"), &[]).await?;
    }
    Ok(())
}

pub async fn purge_backup(app: &App, b: &Backup) -> Result<()> {
    sqlx::query("UPDATE backups SET state = 'deleting' WHERE id = $1").bind(b.id).execute(&app.db).await?;
    for o in &b.objects {
        match app.store.delete(&backup_path(app, b.id, o)).await {
            Err(e) if !matches!(e, object_store::Error::NotFound { .. }) => return Err(e.into()),
            _ => {}
        }
    }
    sqlx::query("DELETE FROM backups WHERE id = $1").bind(b.id).execute(&app.db).await?;
    Ok(())
}

async fn delete(app: &App, op: &Operation) -> Result<()> {
    let c = placement::load(app, op.instance_id).await?;
    for m in &c.members {
        step(app, op, &format!("Xoá node {}", m.ordinal)).await?;
        c.host(m)?.destroy(&m.container()).await?;
    }
    let mut tx = app.db.begin().await?;
    for t in ["DELETE FROM members WHERE instance_id = $1", "DELETE FROM endpoints WHERE instance_id = $1",
        "DELETE FROM db_users WHERE instance_id = $1", "DELETE FROM db_databases WHERE instance_id = $1"] {
        sqlx::query(t).bind(op.instance_id).execute(&mut *tx).await?;
    }
    billing::void_unpaid(&mut tx, op.instance_id).await?;
    sqlx::query("UPDATE instances SET state = $2, state_reason = NULL, deleted_at = now(), sys_secret = '' WHERE id = $1")
        .bind(op.instance_id).bind(state::DELETED).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub fn failover_payload(from: Uuid, target: Option<Uuid>) -> Value {
    json!({"from": from.to_string(), "target": target.map(|t| t.to_string())})
}
