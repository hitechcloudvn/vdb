//! Vòng giám sát: sức khoẻ, số liệu, chuyển đổi dự phòng, sao lưu theo lịch, dọn dẹp.
use crate::{App, Shared, billing, docker::Host, engines::Cluster, models::*, ops, placement};
use anyhow::Result;
use futures_util::{StreamExt, future::join_all};
use serde_json::json;
use sqlx::Connection;
use std::time::Duration;
use uuid::Uuid;
use vdb_core::state;

/// Số lần kiểm tra hỏng liên tiếp (mỗi lần cách 10 giây) trước khi tự chuyển đổi.
const FAILOVER_AFTER: i32 = 3;
const REBUILD_AFTER: i32 = 60;

pub async fn run(app: Shared) -> Result<()> {
    loop {
        // Chỉ một tiến trình giám sát tại một thời điểm; khoá tự nhả khi kết nối đứt.
        let mut lead = sqlx::PgConnection::connect(&app.cfg.database_url).await?;
        while !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock(7302)").fetch_one(&mut lead).await? {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let mut n = 0u64;
        while lead.ping().await.is_ok() {
            let started = tokio::time::Instant::now();
            if let Err(e) = check_nodes(&app).await { tracing::error!("giám sát node: {e:#}"); }
            if let Err(e) = check_instances(&app, n.is_multiple_of(6), n.is_multiple_of(30)).await { tracing::error!("giám sát instance: {e:#}"); }
            if n.is_multiple_of(6) {
                if let Err(e) = billing::tick(&app).await { tracing::error!("billing: {e:#}"); }
                if let Err(e) = crate::mail::invoices(&app).await { tracing::error!("thư hoá đơn: {e:#}"); }
                if let Err(e) = backups(&app).await { tracing::error!("lịch sao lưu: {e:#}"); }
                if let Err(e) = crate::alerts::tick(&app).await { tracing::error!("cảnh báo: {e:#}"); }
                if let Err(e) = cleanup(&app).await { tracing::error!("dọn dẹp: {e:#}"); }
            }
            n += 1;
            tokio::time::sleep_until(started + Duration::from_secs(10)).await;
        }
    }
}

async fn check_nodes(app: &App) -> Result<()> {
    let nodes: Vec<Node> = sqlx::query_as("SELECT * FROM nodes").fetch_all(&app.db).await?;
    join_all(nodes.iter().map(|n| async move {
        let r = async { Host::connect(n, &app.cfg)?.ping().await }.await;
        let q = match &r {
            Ok(()) => sqlx::query("UPDATE nodes SET healthy = true, last_error = NULL, last_seen_at = now() WHERE id = $1").bind(n.id),
            Err(e) => sqlx::query("UPDATE nodes SET healthy = false, last_error = $2 WHERE id = $1").bind(n.id).bind(format!("{e:#}")),
        };
        if let Err(e) = q.execute(&app.db).await { tracing::error!("ghi trạng thái node: {e}"); }
    })).await;
    Ok(())
}

async fn check_instances(app: &App, metrics: bool, disk: bool) -> Result<()> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.id FROM instances i WHERE i.state = 'running'
         AND NOT EXISTS (SELECT 1 FROM operations o WHERE o.instance_id = i.id AND o.status IN ('queued','running') AND o.kind NOT IN ('backup','import'))").fetch_all(&app.db).await?;
    futures_util::stream::iter(ids).for_each_concurrent(16, |id| async move {
        if let Err(e) = check_instance(app, id, metrics, disk).await {
            tracing::warn!(instance = %id, "kiểm tra: {e:#}");
        }
    }).await;
    Ok(())
}

async fn check_instance(app: &App, id: Uuid, metrics: bool, disk: bool) -> Result<()> {
    let c = placement::load(app, id).await?;
    let checks = join_all(c.members.iter().filter(|m| m.state == "ready").map(|m| {
        let c = &c;
        async move {
            let probe = async {
                c.health(m).await?;
                if m.role == "replica" { c.lag(m).await.map(Some) } else { Ok(None) }
            };
            let r = tokio::time::timeout(Duration::from_secs(20), probe).await.unwrap_or_else(|_| Err(anyhow::anyhow!("quá thời gian")));
            if metrics && r.is_ok() && let Err(e) = record(app, c, m, disk).await {
                tracing::debug!(member = %m.id, "số liệu: {e:#}");
            }
            (m, r)
        }
    })).await;
    let mut failed_primary = false;
    let mut healthy_replica = false;
    let mut broken = false;
    for (m, r) in checks {
        // Thao tác mới có thể vừa bắt đầu; chỉ ghi khi member vẫn đúng vai trò cũ.
        let failures: Option<i32> = match &r {
            Ok(lag) => sqlx::query_scalar("UPDATE members SET healthy = true, failures = 0, lag_seconds = $2 WHERE id = $1 AND role = $3 AND state = 'ready' RETURNING failures")
                .bind(m.id).bind(lag).bind(&m.role).fetch_optional(&app.db).await?,
            Err(e) => {
                tracing::warn!(instance = %id, node = m.ordinal, role = m.role, "không khoẻ: {e:#}");
                sqlx::query_scalar("UPDATE members SET healthy = false, failures = failures + 1 WHERE id = $1 AND role = $2 AND state = 'ready' RETURNING failures")
                    .bind(m.id).bind(&m.role).fetch_optional(&app.db).await?
            }
        };
        let n = failures.unwrap_or(0);
        match m.role.as_str() {
            "primary" => failed_primary = n >= FAILOVER_AFTER,
            // Khi primary chết, lag() báo mất liên kết nhưng replica vẫn dùng được: xét riêng health().
            "replica" => {
                healthy_replica |= r.is_ok() || (m.failures < REBUILD_AFTER && c.health(m).await.is_ok());
                broken |= n >= REBUILD_AFTER;
            }
            _ => {}
        }
    }
    if failed_primary && healthy_replica && app.cfg.auto_failover {
        let from = c.primary()?.id;
        let mut tx = app.db.begin().await?;
        ops::enqueue(&mut *tx, id, "failover", ops::failover_payload(from, None), "auto").await?;
        ops::set_state(&mut *tx, id, state::UPDATING, Some("Node chính gặp sự cố, đang chuyển sang replica")).await?;
        tx.commit().await?;
        tracing::error!(instance = %id, "primary hỏng, bắt đầu chuyển đổi tự động");
    } else if !failed_primary && (broken || c.members.iter().any(|m| m.state == "pending" && m.role == "replica")) {
        sqlx::query("UPDATE members SET state = 'pending' WHERE instance_id = $1 AND role = 'replica' AND failures >= $2").bind(id).bind(REBUILD_AFTER).execute(&app.db).await?;
        // Dựng lại thất bại thì chờ 10 phút rồi thử tiếp.
        let recent: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM operations WHERE instance_id = $1 AND kind = 'rebuild' AND created_at > now() - interval '10 minutes')").bind(id).fetch_one(&app.db).await?;
        if !recent {
            ops::enqueue(&app.db, id, "rebuild", json!({}), "auto").await?;
        }
    }
    Ok(())
}

async fn record(app: &App, c: &Cluster, m: &Member, disk: bool) -> Result<()> {
    let s = c.host(m)?.stats(&m.container()).await?;
    let d = if disk { c.disk_bytes(m).await.ok() } else { None };
    sqlx::query("INSERT INTO metrics (member_id, cpu_percent, mem_bytes, disk_bytes, net_rx, net_tx) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
        .bind(m.id).bind(s.cpu_percent).bind(s.mem_bytes).bind(d).bind(s.net_rx).bind(s.net_tx).execute(&app.db).await?;
    Ok(())
}

pub async fn start_backup(app: &App, i: &Instance, kind: &str, actor: &str) -> sqlx::Result<Uuid> {
    let bid = Uuid::now_v7();
    let mut tx = app.db.begin().await?;
    let keep = (kind == "scheduled").then_some(i.backup_retention_days);
    sqlx::query("INSERT INTO backups (id, instance_id, project_id, engine, version, kind, state, expires_at) VALUES ($1,$2,$3,$4,$5,$6,'running', now() + make_interval(days => $7))")
        .bind(bid).bind(i.id).bind(i.project_id).bind(i.engine.as_str()).bind(&i.version).bind(kind).bind(keep).execute(&mut *tx).await?;
    ops::enqueue(&mut *tx, i.id, "backup", json!({"backup_id": bid.to_string()}), actor).await?;
    tx.commit().await?;
    Ok(bid)
}

async fn backups(app: &App) -> Result<()> {
    // Trong khung giờ đã hẹn, mỗi 20 giờ một bản; bản lỗi không tính nên được thử lại ngay trong khung.
    let due: Vec<Instance> = sqlx::query_as(
        "SELECT i.* FROM instances i WHERE i.state = 'running' AND i.backup_enabled AND EXTRACT(HOUR FROM now() AT TIME ZONE 'UTC') = i.backup_hour
         AND NOT EXISTS (SELECT 1 FROM backups b WHERE b.instance_id = i.id AND b.kind = 'scheduled' AND b.state IN ('running','completed') AND b.created_at > now() - interval '20 hours')
         AND NOT EXISTS (SELECT 1 FROM operations o WHERE o.instance_id = i.id AND o.status IN ('queued','running'))").fetch_all(&app.db).await?;
    for i in due {
        start_backup(app, &i, "scheduled", "schedule").await?;
    }
    Ok(())
}

async fn cleanup(app: &App) -> Result<()> {
    // Không xoá bản sao lưu đang được một instance khác dùng để khôi phục.
    let expired: Vec<Backup> = sqlx::query_as(
        "SELECT * FROM backups b WHERE (state = 'deleting' OR (expires_at < now() AND state <> 'running'))
         AND NOT EXISTS (SELECT 1 FROM instances i WHERE i.restore_backup_id = b.id AND i.state IN ('awaiting_payment','provisioning','error'))").fetch_all(&app.db).await?;
    for b in expired {
        ops::purge_backup(app, &b).await?;
    }
    for q in ["DELETE FROM metrics WHERE at < now() - interval '7 days'", "DELETE FROM sessions WHERE expires_at < now()", "DELETE FROM app_codes WHERE expires_at < now()",
        "DELETE FROM operations WHERE finished_at < now() - interval '90 days'"] {
        sqlx::query(q).execute(&app.db).await?;
    }
    Ok(())
}
