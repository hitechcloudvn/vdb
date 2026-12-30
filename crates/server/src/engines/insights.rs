//! Những gì đang diễn ra trong engine: phiên, truy vấn chậm, consumer group, index.
use super::*;
use serde_json::{Value, json};

fn rows(out: &str) -> Vec<Value> {
    out.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

pub async fn read(c: &Cluster) -> Result<Value> {
    match c.family() {
        Family::Postgres => {
            let p = c.primary()?;
            let sessions = postgres::sql(c, p, "postgres",
                "SELECT json_build_object('id', pid::text, 'user', usename, 'database', datname, 'state', state, 'seconds', EXTRACT(EPOCH FROM now() - COALESCE(query_start, backend_start))::int, 'waiting', wait_event_type = 'Lock', 'query', left(query, 2000)) \
                 FROM pg_stat_activity WHERE backend_type = 'client backend' AND usename NOT IN ('postgres','vdb_repl') ORDER BY state = 'active' DESC, query_start LIMIT 200").await?;
            let slow = postgres::sql(c, p, "postgres",
                "SELECT json_build_object('query', left(s.query, 2000), 'database', d.datname, 'calls', s.calls, 'mean_ms', round(s.mean_exec_time::numeric, 2), 'total_ms', round(s.total_exec_time::numeric), 'rows', s.rows) \
                 FROM pg_stat_statements s JOIN pg_database d ON d.oid = s.dbid JOIN pg_roles r ON r.oid = s.userid WHERE d.datname <> 'postgres' AND r.rolname NOT IN ('postgres','vdb_repl') ORDER BY s.total_exec_time DESC LIMIT 50").await?;
            Ok(json!({"sessions": rows(&sessions), "queries": rows(&slow)}))
        }
        Family::Mysql => {
            let p = c.primary()?;
            // --raw giữ nguyên ký tự thoát của JSON.
            let q = |s: &'static str| c.sh_sql_raw(p, s);
            let sessions = q("SELECT JSON_OBJECT('id', CAST(ID AS CHAR), 'user', USER, 'database', DB, 'state', LOWER(COMMAND), 'seconds', TIME, 'waiting', STATE LIKE '%lock%', 'query', LEFT(INFO, 2000)) \
                FROM information_schema.PROCESSLIST WHERE USER NOT IN ('vdb','vdb_repl','root','system user','event_scheduler') ORDER BY COMMAND = 'Sleep', TIME DESC LIMIT 200").await?;
            let slow = q("SELECT JSON_OBJECT('query', LEFT(DIGEST_TEXT, 2000), 'database', SCHEMA_NAME, 'calls', COUNT_STAR, 'mean_ms', ROUND(AVG_TIMER_WAIT / 1e9, 2), 'total_ms', ROUND(SUM_TIMER_WAIT / 1e9), 'rows', SUM_ROWS_SENT) \
                FROM performance_schema.events_statements_summary_by_digest WHERE SCHEMA_NAME IS NOT NULL AND SCHEMA_NAME NOT IN ('mysql','sys','performance_schema','information_schema') ORDER BY SUM_TIMER_WAIT DESC LIMIT 50").await?;
            Ok(json!({"sessions": rows(&sessions), "queries": rows(&slow)}))
        }
        Family::Keyvalue => {
            let p = c.primary()?;
            let list = keyvalue::cmd(c, p, "CLIENT LIST TYPE normal").await?;
            let sessions: Vec<Value> = list.lines().filter_map(|l| {
                let f = |k: &str| l.split_whitespace().find_map(|x| x.strip_prefix(k)?.strip_prefix('=')).unwrap_or("").to_string();
                (f("user") != "vdbsys" && !f("id").is_empty()).then(|| json!({"id": f("id"), "user": f("user"), "database": f("db"), "state": "", "seconds": f("idle").parse::<i64>().unwrap_or(0), "query": f("cmd")}))
            }).take(200).collect();
            let slow: Value = serde_json::from_str(keyvalue::cmd(c, p, "--json SLOWLOG GET 50").await?.trim()).unwrap_or_default();
            // Mỗi mục: [id, unix time, micro giây, [tham số...], địa chỉ, tên client]
            let queries: Vec<Value> = slow.as_array().into_iter().flatten().map(|e| {
                let ms = e[2].as_f64().unwrap_or(0.0) / 1000.0;
                let q: Vec<&str> = e[3].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                json!({"query": q.join(" "), "at": e[1], "calls": 1, "mean_ms": ms, "total_ms": ms})
            }).collect();
            Ok(json!({"sessions": sessions, "queries": queries}))
        }
        Family::Streaming => Ok(json!({"groups": kafka::groups(c).await?})),
        Family::Search => {
            let m = c.members.iter().find(|m| m.healthy).or(c.members.first()).context("cụm không có node")?;
            let v: Value = serde_json::from_str(&opensearch::api(c, m, "GET", "_cat/indices?format=json&bytes=b&expand_wildcards=open&s=index", "").await?)?;
            Ok(json!({"indices": v.as_array().into_iter().flatten().filter(|i| !i["index"].as_str().unwrap_or(".").starts_with('.')).collect::<Vec<_>>()}))
        }
        Family::Memcached => bail!("vCAS không có thông tin phiên"),
    }
}

/// `id` đã được kiểm là số nguyên. Chỉ ngắt được phiên của khách, không ngắt phiên hệ thống.
pub async fn kill(c: &Cluster, id: u64) -> Result<bool> {
    let p = c.primary()?;
    let current = read(c).await?;
    let id = id.to_string();
    if !current["sessions"].as_array().into_iter().flatten().any(|s| s["id"] == id.as_str()) { return Ok(false); }
    match c.family() {
        Family::Postgres => postgres::sql(c, p, "postgres", &format!("SELECT pg_terminate_backend({id})")).await?,
        Family::Mysql => mysql::sql(c, p, &format!("KILL {id}")).await?,
        Family::Keyvalue => keyvalue::cmd(c, p, &format!("CLIENT KILL ID {id}")).await?,
        _ => bail!("engine không hỗ trợ ngắt phiên"),
    };
    Ok(true)
}

/// Gợi ý từ thống kê của engine: (cần xử lý, tiêu đề, cách làm).
pub async fn advice(c: &Cluster) -> Result<Vec<(bool, String, &'static str)>> {
    let mut v = vec![];
    match c.family() {
        Family::Postgres => {
            let p = c.primary()?;
            for db in &c.databases {
                let q = "SELECT 'scan', relname, seq_scan::text FROM pg_stat_user_tables WHERE seq_scan > 1000 AND n_live_tup > 100000 AND seq_scan > COALESCE(idx_scan, 0) \
                    UNION ALL SELECT 'dead', relname, (100 * n_dead_tup / n_live_tup)::text FROM pg_stat_user_tables WHERE n_live_tup > 10000 AND n_dead_tup > n_live_tup * 0.3 \
                    UNION ALL SELECT 'index', s.indexrelname, pg_size_pretty(pg_relation_size(s.indexrelid)) FROM pg_stat_user_indexes s JOIN pg_index i USING (indexrelid) \
                      WHERE s.idx_scan = 0 AND NOT i.indisunique AND pg_relation_size(s.indexrelid) > 10485760 LIMIT 30";
                for l in postgres::sql(c, p, db, q).await?.lines() {
                    let f: Vec<&str> = l.split('|').collect();
                    if let [k, name, n] = f[..] {
                        v.push(match k {
                            "scan" => (true, format!("Bảng {db}.{name} hay bị quét toàn bộ ({n} lần)"), "Thêm index cho cột dùng trong WHERE hoặc JOIN."),
                            "dead" => (false, format!("Bảng {db}.{name} có {n}% dòng chết"), "Chạy VACUUM (ANALYZE) cho bảng, hoặc hạ autovacuum_vacuum_scale_factor của bảng."),
                            _ => (false, format!("Index {db}.{name} chưa từng được dùng ({n})"), "Cân nhắc xoá để ghi nhanh hơn. Kiểm tra cả truy vấn trên replica trước khi xoá."),
                        });
                    }
                }
            }
            let idle = postgres::sql(c, p, "postgres", "SELECT count(*) FROM pg_stat_activity WHERE state = 'idle in transaction' AND state_change < now() - interval '10 minutes'").await?;
            if idle.trim() != "0" { v.push((true, format!("{} phiên giữ giao dịch mở quá 10 phút", idle.trim()), "Các phiên này giữ khoá và cản VACUUM. Xem ở tab Phiên và truy vấn.")); }
        }
        Family::Mysql => {
            let q = "SELECT CONCAT(TABLE_SCHEMA, '.', TABLE_NAME) FROM information_schema.TABLES t WHERE TABLE_TYPE = 'BASE TABLE' AND TABLE_SCHEMA NOT IN ('mysql','sys','performance_schema','information_schema') \
                AND NOT EXISTS (SELECT 1 FROM information_schema.STATISTICS s WHERE s.TABLE_SCHEMA = t.TABLE_SCHEMA AND s.TABLE_NAME = t.TABLE_NAME AND s.INDEX_NAME = 'PRIMARY') LIMIT 20";
            for t in mysql::sql(c, c.primary()?, q).await?.lines() {
                v.push((false, format!("Bảng {t} không có khoá chính"), "Thêm khoá chính để sao chép và tìm kiếm nhanh hơn."));
            }
        }
        Family::Keyvalue => {
            let info = keyvalue::cmd(c, c.primary()?, "INFO stats").await?;
            let get = |k: &str| info.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix(':')?.parse::<f64>().ok()).unwrap_or(0.0);
            let (hit, miss) = (get("keyspace_hits"), get("keyspace_misses"));
            if hit + miss > 10000.0 && hit / (hit + miss) < 0.5 { v.push((false, format!("Chỉ {:.0}% lượt đọc tìm thấy key", 100.0 * hit / (hit + miss)), "Xem lại thời hạn key và cách ghi cache.")); }
            if get("evicted_keys") > 0.0 { v.push((true, format!("{:.0} key đã bị đẩy ra vì hết RAM", get("evicted_keys")), "Đổi sang gói nhiều RAM hơn hoặc đặt thời hạn cho key.")); }
        }
        _ => {}
    }
    Ok(v)
}
