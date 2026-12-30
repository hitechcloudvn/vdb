//! Khôi phục PostgreSQL về thời điểm bất kỳ: gom WAL lên kho mỗi phút, chụp bản nền mỗi ngày,
//! rồi dựng instance mới từ bản nền gần nhất và phát lại WAL tới đúng thời điểm.
use crate::{App, Shared, engines::{Cluster, postgres::{self, SEED, WAL}}, models::*, ops, placement};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use futures_util::{StreamExt, TryStreamExt};
use object_store::{ObjectStoreExt, buffered::BufWriter, path::Path as ObjPath};
use serde_json::json;
use sqlx::Connection;
use std::{collections::HashSet, time::Duration};
use uuid::Uuid;

/// Kho của instance còn đang được một lần khôi phục khác cần tới.
const IN_USE: &str = "EXISTS (SELECT 1 FROM instances r WHERE r.pitr_source = i.id AND r.state IN ('awaiting_payment','provisioning','error'))";

fn path(app: &App, instance: Uuid, object: &str) -> ObjPath {
    app.store_prefix.clone().join("pitr").join(instance.to_string()).join(object)
}
fn base_object(id: Uuid) -> String {
    format!("base-{id}.tar.gz")
}
fn wal_object(name: &str) -> String {
    format!("wal-{name}.gz")
}

/// Vị trí của file WAL không kể timeline. `None`: file lịch sử timeline. Lỗi khi tên lạ.
fn wal_seq(name: &str) -> Result<Option<&str>> {
    let hex = |s: &str| s.bytes().all(|c| c.is_ascii_digit() || (b'A'..=b'F').contains(&c));
    let (stem, rest) = name.split_once('.').unwrap_or((name, ""));
    match (stem.len(), rest) {
        (8, "history") if hex(stem) => Ok(None),
        (24, "" | "partial") if hex(stem) => Ok(Some(&stem[8..])),
        (24, r) if hex(stem) && r.strip_suffix(".backup").is_some_and(|o| o.len() == 8 && hex(o)) => Ok(Some(&stem[8..])),
        _ => bail!("tên file WAL lạ: {name}"),
    }
}

pub async fn run(app: Shared) -> Result<()> {
    loop {
        // Chỉ một tiến trình gom WAL; khoá tự nhả khi kết nối đứt.
        let mut lead = sqlx::PgConnection::connect(&app.cfg.database_url).await?;
        while !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock(7303)").fetch_one(&mut lead).await? {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        while lead.ping().await.is_ok() {
            let started = tokio::time::Instant::now();
            if let Err(e) = tick(&app).await { tracing::error!("PITR: {e:#}"); }
            tokio::time::sleep_until(started + Duration::from_secs(60)).await;
        }
    }
}

async fn tick(app: &App) -> Result<()> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM instances i WHERE state = 'running' AND pitr_enabled
         AND NOT EXISTS (SELECT 1 FROM operations o WHERE o.instance_id = i.id AND o.status IN ('queued','running') AND o.kind NOT IN ('backup','import'))").fetch_all(&app.db).await?;
    futures_util::stream::iter(ids).for_each_concurrent(8, |id| async move {
        let r = tokio::time::timeout(Duration::from_secs(300), ship(app, id)).await.unwrap_or_else(|_| Err(anyhow::anyhow!("gom WAL quá 5 phút")));
        let err = r.err().map(|e| format!("{e:#}"));
        if let Some(e) = &err { tracing::warn!(instance = %id, "gom WAL: {e}"); }
        let _ = sqlx::query("UPDATE instances SET pitr_error = $2 WHERE id = $1").bind(id).bind(err).execute(&app.db).await;
    }).await;
    // Bản nền chạy trong hàng đợi như sao lưu thường; lỗi thì nghỉ 30 phút.
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM instances i WHERE state = 'running' AND pitr_enabled
         AND NOT EXISTS (SELECT 1 FROM pitr_bases b WHERE b.instance_id = i.id AND b.at > now() - interval '24 hours')
         AND NOT EXISTS (SELECT 1 FROM operations o WHERE o.instance_id = i.id AND (o.status IN ('queued','running')
             OR (o.kind = 'backup' AND o.payload ? 'pitr' AND o.status = 'failed' AND o.finished_at > now() - interval '30 minutes')))").fetch_all(&app.db).await?;
    for id in due {
        ops::enqueue(&app.db, id, "backup", json!({"pitr": true}), "schedule").await?;
    }
    clean(app).await
}

async fn list(c: &Cluster, m: &Member) -> Result<Vec<String>> {
    // Chỉ lấy file đã đổi tên xong; file đang chép có đuôi .tmp.
    let out = c.sh(m, &format!("ls -1 {WAL} | grep -v '\\.tmp$' | head -n 500 || true"), &[]).await?;
    Ok(out.lines().map(str::to_string).collect())
}
async fn remove(c: &Cluster, m: &Member, names: &[String]) -> Result<()> {
    if names.is_empty() { return Ok(()); }
    c.sh(m, &format!("cd {WAL} && rm -f -- {}", names.join(" ")), &[]).await.map(drop)
}

async fn ship(app: &App, id: Uuid) -> Result<()> {
    let c = placement::load(app, id).await?;
    let p = c.primary()?;
    // Một giao dịch rỗng sau mốc giờ: thiếu nó thì instance ít ghi không phát lại được tới mốc,
    // vì PostgreSQL chỉ biết đã qua mốc khi gặp giao dịch kế tiếp.
    let out = postgres::sql(&c, p, "postgres", "SELECT extract(epoch FROM clock_timestamp());\nSELECT pg_current_xact_id();\nSELECT pg_walfile_name(pg_switch_wal());").await?;
    let lines: Vec<&str> = out.lines().collect();
    let [at, _, last] = lines[..] else { bail!("PostgreSQL trả kết quả lạ") };
    let at: f64 = at.parse()?;
    let mut names = list(&c, p).await?;
    for _ in 0..20 {
        if names.iter().any(|n| n == last) { break; }
        tokio::time::sleep(Duration::from_secs(1)).await;
        names = list(&c, p).await?;
    }
    for (i, n) in names.iter().enumerate() {
        let seq = wal_seq(n)?;
        let mut w = BufWriter::new(app.store.clone(), path(app, id, &wal_object(n)));
        let size = c.host(p)?.exec_to_store(&p.container(), &crate::docker::sh(format!("exec gzip -1 -c {WAL}/{n}")), &mut w).await?;
        sqlx::query("INSERT INTO pitr_wal (instance_id, name, wal_seq, size_bytes) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(id).bind(n).bind(seq).bind(size).execute(&app.db).await?;
        // Dọn dần để lượt gom bị cắt giữa chừng không phải làm lại từ đầu.
        if i % 20 == 19 { remove(&c, p, &names[i - 19..=i]).await?; }
    }
    remove(&c, p, &names).await?;
    let base: Option<String> = sqlx::query_scalar("SELECT wal_seq FROM pitr_bases WHERE instance_id = $1 ORDER BY at DESC LIMIT 1").bind(id).fetch_optional(&app.db).await?;
    if let Some(b) = base && !contiguous(app, id, &b, None).await? {
        ops::enqueue(&app.db, id, "backup", json!({"pitr": true}), "schedule").await?;
        bail!("nhật ký bị thiếu một đoạn, đang chụp bản nền mới");
    }
    if names.iter().any(|n| n == last) {
        let mut tx = app.db.begin().await?;
        sqlx::query("UPDATE pitr_wal SET covers = to_timestamp($2) WHERE instance_id = $1 AND covers IS NULL").bind(id).bind(at).execute(&mut *tx).await?;
        sqlx::query("UPDATE instances SET pitr_until = to_timestamp($2) WHERE id = $1 AND pitr_enabled").bind(id).bind(at).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    // Replica cũng cất WAL, để khi nó lên thay primary thì phần chưa kịp gom vẫn còn. File đã có trong kho thì bỏ.
    for m in c.members.iter().filter(|m| m.role == "replica" && m.state == "ready" && m.healthy) {
        let mine = list(&c, m).await?;
        for n in &mine { wal_seq(n)?; }
        let known: Vec<String> = sqlx::query_scalar("SELECT name FROM pitr_wal WHERE instance_id = $1 AND name = ANY($2)").bind(id).bind(&mine).fetch_all(&app.db).await?;
        remove(&c, m, &known).await?;
    }
    if !names.iter().any(|n| n == last) { bail!("PostgreSQL chưa cất xong WAL, sẽ gom tiếp ở lượt sau"); }
    Ok(())
}

/// Chụp bản nền từ primary, chạy trong hàng đợi thao tác.
pub async fn base(app: &App, op: &Operation) -> Result<()> {
    let c = placement::load(app, op.instance_id).await?;
    let p = c.primary()?;
    let name = postgres::sql(&c, p, "postgres", "SELECT pg_walfile_name(pg_current_wal_lsn())").await?;
    let seq = wal_seq(name.trim())?.context("vị trí WAL")?.to_string();
    let id = Uuid::now_v7();
    let mut w = BufWriter::new(app.store.clone(), path(app, c.inst.id, &base_object(id)));
    let size = c.host(p)?.exec_to_store(&p.container(), &postgres::base_backup(), &mut w).await?;
    let at: f64 = postgres::sql(&c, p, "postgres", "SELECT extract(epoch FROM clock_timestamp())").await?.trim().parse()?;
    sqlx::query("INSERT INTO pitr_bases (id, instance_id, wal_seq, at, size_bytes) VALUES ($1,$2,$3,to_timestamp($4),$5)")
        .bind(id).bind(c.inst.id).bind(seq).bind(at).bind(size).execute(&app.db).await?;
    Ok(())
}

/// Các file WAL từ bản nền tới mốc (hoặc tới file mới nhất) có liền nhau không.
async fn contiguous(app: &App, id: Uuid, base: &str, target: Option<DateTime<Utc>>) -> sqlx::Result<bool> {
    // Mỗi 256 file 16 MB tăng phần đầu của số thứ tự lên một.
    sqlx::query_scalar(
        "WITH n AS (SELECT DISTINCT ('x' || left(s, 8))::bit(32)::bigint * 256 + ('x' || right(s, 8))::bit(32)::bigint AS n
           FROM (SELECT wal_seq s FROM pitr_wal WHERE instance_id = $1 AND wal_seq >= $2 AND name !~ '[.]'
                 AND ($3::timestamptz IS NULL OR covers <= (SELECT min(covers) FROM pitr_wal WHERE instance_id = $1 AND covers >= $3))
                 UNION ALL SELECT $2) x)
         SELECT count(*) = max(n) - min(n) + 1 AND ($3 IS NULL OR EXISTS (SELECT 1 FROM pitr_wal WHERE instance_id = $1 AND wal_seq = $2)) FROM n").bind(id).bind(base).bind(target).fetch_one(&app.db).await
}

/// Bản nền dùng để khôi phục về `at`, nếu chuỗi nhật ký tới đó còn nguyên.
pub async fn base_for(app: &App, id: Uuid, at: DateTime<Utc>) -> sqlx::Result<Option<(Uuid, String)>> {
    let b: Option<(Uuid, String)> = sqlx::query_as("SELECT id, wal_seq FROM pitr_bases WHERE instance_id = $1 AND at <= $2 ORDER BY at DESC LIMIT 1").bind(id).bind(at).fetch_optional(&app.db).await?;
    Ok(match b { Some(b) if contiguous(app, id, &b.1, Some(at)).await? => Some(b), _ => None })
}

/// Khoảng thời gian khôi phục được và dung lượng kho.
pub async fn window(app: &App, id: Uuid) -> sqlx::Result<Option<(DateTime<Utc>, DateTime<Utc>, i64)>> {
    sqlx::query_as(
        "SELECT min(b.at), i.pitr_until, (sum(b.size_bytes) + COALESCE((SELECT sum(size_bytes) FROM pitr_wal w WHERE w.instance_id = i.id), 0))::bigint
         FROM instances i JOIN pitr_bases b ON b.instance_id = i.id WHERE i.id = $1 AND i.pitr_enabled AND i.deleted_at IS NULL GROUP BY i.id HAVING i.pitr_until > min(b.at)").bind(id).fetch_optional(&app.db).await
}

/// Dựng dữ liệu của node chính từ kho của instance nguồn. Chạy lại thì làm lại từ đầu.
pub async fn restore(app: &App, c: &Cluster, p: &Member, op: &Operation) -> Result<()> {
    let (src, target) = (c.inst.pitr_source.context("nguồn")?, c.inst.pitr_time.context("thời điểm")?);
    let (bid, seq) = base_for(app, src, target).await?.context("kho không còn đủ dữ liệu cho thời điểm này")?;
    let wal: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pitr_wal WHERE instance_id = $1 AND (wal_seq IS NULL OR wal_seq >= $2)
         AND covers <= (SELECT min(covers) FROM pitr_wal WHERE instance_id = $1 AND covers >= $3) ORDER BY name").bind(src).bind(seq).bind(target).fetch_all(&app.db).await?;
    if wal.is_empty() { bail!("kho chưa có WAL tới thời điểm này"); }
    let (host, name) = (c.host(p)?, p.container());
    host.destroy(&name).await?;
    c.recreate(p).await?;
    let put = async |object: String, to: String| -> Result<()> {
        let got = app.store.get(&path(app, src, &object)).await?;
        let size = got.meta.size;
        host.upload_stream(&name, &to, c.uid(), size, got.into_stream().map_err(std::io::Error::other).boxed()).await
    };
    ops::step(app, op, "Chép bản nền").await?;
    put(base_object(bid), format!("{SEED}/base.tar.gz")).await?;
    for (i, n) in wal.iter().enumerate() {
        if i % 50 == 0 { ops::step(app, op, &format!("Chép nhật ký giao dịch {}/{}", i + 1, wal.len())).await?; }
        put(wal_object(n), format!("{SEED}/wal/{n}.gz")).await?;
    }
    c.sh(p, &format!("touch {SEED}/ready"), &[]).await?;
    ops::step(app, op, "Phát lại giao dịch").await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12 * 3600);
    while postgres::ready(c, p).await.is_err() {
        // Mỗi lần PostgreSQL khởi động để phát lại, script ghi thêm một dòng.
        let tries = c.sh(p, &format!("cat {SEED}/attempts 2>/dev/null | wc -l"), &[]).await.ok().and_then(|s| s.trim().parse::<i32>().ok()).unwrap_or(0);
        if tries > 3 || tokio::time::Instant::now() > deadline {
            bail!("không phát lại được giao dịch: {}", host.logs(&name, 20).await.unwrap_or_default());
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    reconcile(app, c, p).await?;
    c.sh(p, &format!("rm -rf {SEED}"), &[]).await?;
    Ok(())
}

/// Metadata theo đúng những gì có trong dữ liệu tại thời điểm khôi phục.
async fn reconcile(app: &App, c: &Cluster, p: &Member) -> Result<()> {
    let id = c.inst.id;
    let out = postgres::sql(c, p, "postgres", "SELECT datname FROM pg_database WHERE NOT datistemplate AND datname <> 'postgres' ORDER BY 1").await?;
    let dbs: Vec<&str> = out.lines().filter(|d| vdb_core::names::identifier(d).is_ok()).collect();
    let mut tx = app.db.begin().await?;
    sqlx::query("DELETE FROM db_databases WHERE instance_id = $1").bind(id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO db_databases (instance_id, name) SELECT $1, unnest($2::text[])").bind(id).bind(&dbs).execute(&mut *tx).await?;
    sqlx::query("UPDATE db_users SET databases = CASE WHEN is_primary THEN $2::text[] ELSE ARRAY(SELECT unnest(databases) INTERSECT SELECT unnest($2::text[])) END WHERE instance_id = $1").bind(id).bind(&dbs).execute(&mut *tx).await?;
    tx.commit().await?;
    // User từng tồn tại nhưng nay không quản lý nữa thì không được đăng nhập bằng mật khẩu cũ.
    let keep: HashSet<&str> = c.users.iter().map(|(u, _)| u.name.as_str()).chain(["postgres", "vdb_repl"]).collect();
    let roles = postgres::sql(c, p, "postgres", "SELECT rolname FROM pg_roles WHERE rolcanlogin").await?;
    for r in roles.lines().filter(|r| !keep.contains(r)) {
        postgres::sql(c, p, "postgres", &format!("ALTER ROLE \"{}\" NOLOGIN", r.replace('"', "\"\""))).await?;
    }
    Ok(())
}

async fn clean(app: &App) -> Result<()> {
    // Đã tắt hoặc đã xoá: bỏ cả kho.
    let gone: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM instances i WHERE (NOT pitr_enabled OR deleted_at IS NOT NULL) AND NOT {IN_USE}
         AND (EXISTS (SELECT 1 FROM pitr_bases b WHERE b.instance_id = i.id) OR EXISTS (SELECT 1 FROM pitr_wal w WHERE w.instance_id = i.id))
         AND NOT EXISTS (SELECT 1 FROM operations o WHERE o.instance_id = i.id AND o.status IN ('queued','running'))"))).fetch_all(&app.db).await?;
    // Còn dùng: giữ bản nền mới nhất nằm ngoài hạn giữ làm điểm bắt đầu, bỏ những gì cũ hơn nó.
    let old: Vec<(Uuid, Uuid)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT b.instance_id, b.id FROM pitr_bases b JOIN instances i ON i.id = b.instance_id WHERE i.pitr_enabled AND i.deleted_at IS NULL AND NOT {IN_USE}
         AND b.at < (SELECT max(at) FROM pitr_bases n WHERE n.instance_id = i.id AND n.at < now() - make_interval(days => i.backup_retention_days))"))).fetch_all(&app.db).await?;
    let mut trimmed: HashSet<Uuid> = HashSet::new();
    for (i, b) in old {
        drop_base(app, i, b).await?;
        trimmed.insert(i);
    }
    for i in trimmed {
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM pitr_wal WHERE instance_id = $1 AND wal_seq < (SELECT min(wal_seq) FROM pitr_bases WHERE instance_id = $1)").bind(i).fetch_all(&app.db).await?;
        drop_wal(app, i, names).await?;
    }
    for i in gone {
        for b in sqlx::query_scalar("SELECT id FROM pitr_bases WHERE instance_id = $1").bind(i).fetch_all(&app.db).await? { drop_base(app, i, b).await?; }
        drop_wal(app, i, sqlx::query_scalar("SELECT name FROM pitr_wal WHERE instance_id = $1").bind(i).fetch_all(&app.db).await?).await?;
        sqlx::query("UPDATE instances SET pitr_until = NULL, pitr_error = NULL WHERE id = $1").bind(i).execute(&app.db).await?;
    }
    Ok(())
}
async fn delete_object(app: &App, p: ObjPath) -> Result<()> {
    match app.store.delete(&p).await {
        Err(e) if !matches!(e, object_store::Error::NotFound { .. }) => Err(e.into()),
        _ => Ok(()),
    }
}
async fn drop_base(app: &App, i: Uuid, b: Uuid) -> Result<()> {
    // Xoá dòng trước để không ai chọn bản nền đang bị xoá.
    sqlx::query("DELETE FROM pitr_bases WHERE id = $1").bind(b).execute(&app.db).await?;
    delete_object(app, path(app, i, &base_object(b))).await
}
async fn drop_wal(app: &App, i: Uuid, names: Vec<String>) -> Result<()> {
    futures_util::stream::iter(names.into_iter().map(Ok::<_, anyhow::Error>)).try_for_each_concurrent(16, |n| async move {
        delete_object(app, path(app, i, &wal_object(&n))).await?;
        sqlx::query("DELETE FROM pitr_wal WHERE instance_id = $1 AND name = $2").bind(i).bind(&n).execute(&app.db).await?;
        Ok(())
    }).await
}

#[cfg(test)]
mod tests {
    use super::wal_seq;
    #[test]
    fn wal_names() {
        assert_eq!(wal_seq("00000002000000010000000A").unwrap(), Some("000000010000000A"));
        assert_eq!(wal_seq("00000002000000010000000A.partial").unwrap(), Some("000000010000000A"));
        assert_eq!(wal_seq("00000002000000010000000A.00000028.backup").unwrap(), Some("000000010000000A"));
        assert_eq!(wal_seq("00000002.history").unwrap(), None);
        for bad in ["", "x", "00000002000000010000000A;rm", "00000002000000010000000a", "../../00000002.history", "00000002000000010000000A.x.backup"] {
            assert!(wal_seq(bad).is_err(), "{bad}");
        }
    }
}
