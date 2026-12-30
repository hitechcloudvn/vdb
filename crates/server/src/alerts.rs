//! Đánh giá quy tắc cảnh báo và gửi thông báo qua webhook, Telegram hoặc email.
use crate::{App, error::*};
use anyhow::{Context, Result, bail};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use std::{net::IpAddr, time::Duration};
use uuid::Uuid;

/// Tên hiển thị và đơn vị của từng chỉ số.
fn label(metric: &str) -> (&'static str, &'static str) {
    match metric {
        "cpu" => ("CPU", "%"),
        "memory" => ("RAM", "%"),
        "disk" => ("Đĩa", "%"),
        "lag" => ("Độ trễ sao chép", " giây"),
        "connections" => ("Số kết nối", ""),
        "down" => ("Node không phản hồi", " node"),
        _ => ("Sao lưu thất bại", ""),
    }
}

/// Giá trị xấu nhất giữa các node; CPU, RAM là mức thấp nhất trong cả khoảng nên chỉ báo khi vượt ngưỡng liên tục.
const EVALUATE: &str = "
SELECT r.id AS rule_id, r.project_id, r.metric, r.threshold, i.id AS instance_id, i.name, i.engine, COALESCE(CASE r.metric
  WHEN 'cpu' THEN (SELECT max(v) FROM (SELECT min(x.cpu_percent / m.vcpu) v FROM members m JOIN metrics x ON x.member_id = m.id WHERE m.instance_id = i.id AND x.at > now() - make_interval(mins => r.for_minutes) GROUP BY m.id HAVING count(*) >= GREATEST(r.for_minutes - 1, 1)) q)
  WHEN 'memory' THEN (SELECT max(v) FROM (SELECT min(x.mem_bytes / 10485.76 / m.ram_mb) v FROM members m JOIN metrics x ON x.member_id = m.id WHERE m.instance_id = i.id AND x.at > now() - make_interval(mins => r.for_minutes) GROUP BY m.id HAVING count(*) >= GREATEST(r.for_minutes - 1, 1)) q)
  WHEN 'disk' THEN (SELECT max(d.disk_bytes / 10737418.24 / NULLIF(m.storage_gb, 0)) FROM members m CROSS JOIN LATERAL (SELECT disk_bytes FROM metrics x WHERE x.member_id = m.id AND disk_bytes IS NOT NULL ORDER BY at DESC LIMIT 1) d WHERE m.instance_id = i.id)
  WHEN 'lag' THEN (SELECT max(lag_seconds) FROM members m WHERE m.instance_id = i.id AND m.role = 'replica')
  WHEN 'connections' THEN (SELECT sum(active_connections)::float8 FROM endpoints e WHERE e.instance_id = i.id)
  WHEN 'down' THEN (SELECT count(*)::float8 FROM members m WHERE m.instance_id = i.id AND m.failures >= r.for_minutes * 6)
  WHEN 'backup' THEN (SELECT CASE WHEN state = 'failed' THEN 1.0 ELSE 0.0 END FROM backups b WHERE b.instance_id = i.id AND state <> 'running' ORDER BY created_at DESC LIMIT 1)
  END, 0)::float8 AS value,
  (SELECT a.id FROM alerts a WHERE a.rule_id = r.id AND a.instance_id = i.id AND a.closed_at IS NULL) AS open
FROM alert_rules r JOIN instances i ON i.project_id = r.project_id AND (r.instance_id IS NULL OR r.instance_id = i.id) WHERE i.state = 'running'";

#[derive(sqlx::FromRow)]
struct Eval { rule_id: Uuid, project_id: Uuid, metric: String, threshold: f64, instance_id: Uuid, name: String, engine: String, value: f64, open: Option<Uuid> }

pub async fn tick(app: &App) -> Result<()> {
    let rows: Vec<Eval> = sqlx::query_as(EVALUATE).fetch_all(&app.db).await?;
    for e in rows {
        // "down" và "backup" là sự kiện có hay không; các chỉ số khác so với ngưỡng.
        let limit = if matches!(e.metric.as_str(), "down" | "backup") { 0.0 } else { e.threshold };
        let firing = e.value > limit;
        if firing == e.open.is_some() { continue; }
        let mut tx = app.db.begin().await?;
        let changed = if let Some(a) = e.open {
            sqlx::query("UPDATE alerts SET closed_at = now() WHERE id = $1 AND closed_at IS NULL").bind(a).execute(&mut *tx).await?
        } else {
            sqlx::query("INSERT INTO alerts (id, rule_id, instance_id, value) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING").bind(Uuid::now_v7()).bind(e.rule_id).bind(e.instance_id).bind(e.value).execute(&mut *tx).await?
        };
        if changed.rows_affected() == 1 {
            let (what, unit) = label(&e.metric);
            let text = match (firing, e.metric.as_str()) {
                (true, "backup") => format!("{}: bản sao lưu gần nhất thất bại", e.name),
                (true, "down") => format!("{}: {:.0} node không phản hồi", e.name, e.value),
                (true, _) => format!("{}: {what} {:.0}{unit}, vượt ngưỡng {:.0}{unit}", e.name, e.value, e.threshold),
                (false, _) => format!("{}: {what} đã trở lại bình thường", e.name),
            };
            let body = json!({"event": if firing { "alert.opened" } else { "alert.closed" }, "text": text, "metric": e.metric, "value": e.value, "threshold": limit,
                "instance_id": e.instance_id, "instance_name": e.name, "engine": e.engine, "project_id": e.project_id, "at": chrono::Utc::now()});
            sqlx::query("INSERT INTO alert_deliveries (channel_id, body) SELECT id, $2 FROM alert_channels WHERE project_id = $1").bind(e.project_id).bind(&body).execute(&mut *tx).await?;
        }
        tx.commit().await?;
    }
    // Instance bị xoá hay tạm ngưng thì cảnh báo cũ không còn ý nghĩa.
    sqlx::query("UPDATE alerts a SET closed_at = now() FROM instances i WHERE i.id = a.instance_id AND a.closed_at IS NULL AND i.state IN ('stopped','suspended','deleting','deleted')").execute(&app.db).await?;
    sqlx::query("DELETE FROM alerts WHERE closed_at < now() - interval '90 days'").execute(&app.db).await?;
    deliver(app).await
}

async fn deliver(app: &App) -> Result<()> {
    let due: Vec<(i64, Uuid, Value, i32)> = sqlx::query_as("SELECT id, channel_id, body, attempts FROM alert_deliveries WHERE next_at <= now() ORDER BY id LIMIT 50").fetch_all(&app.db).await?;
    futures_util::future::join_all(due.into_iter().map(|(id, ch, body, attempts)| async move {
        let r = async {
            let (kind, target): (String, String) = sqlx::query_as("SELECT kind, target FROM alert_channels WHERE id = $1").bind(ch).fetch_one(&app.db).await?;
            send(app, &kind, &serde_json::from_str(&app.vault.open(&target)?)?, &body).await
        }.await;
        let err = r.err().map(|e| format!("{e:#}").chars().take(300).collect::<String>());
        // Thử lại sau 1, 2, 4, 8, 16 phút rồi bỏ.
        let q = if err.is_none() || attempts >= 5 {
            sqlx::query("DELETE FROM alert_deliveries WHERE id = $1").bind(id)
        } else {
            sqlx::query("UPDATE alert_deliveries SET attempts = attempts + 1, next_at = now() + make_interval(mins => $2) WHERE id = $1").bind(id).bind(1 << attempts)
        };
        let _ = q.execute(&app.db).await;
        let _ = sqlx::query("UPDATE alert_channels SET last_error = $2 WHERE id = $1").bind(ch).bind(err).execute(&app.db).await;
    })).await;
    Ok(())
}

fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            let [x, y, z, _] = a.octets();
            !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_unspecified() || a.is_multicast() || a.is_broadcast() || a.is_documentation()
                || x == 0 || x >= 240 || (x == 100 && (64..128).contains(&y)) || (x == 198 && (y == 18 || y == 19)) || (x == 192 && y == 0 && z == 0))
        }
        // Chỉ nhận dải unicast toàn cầu 2000::/3, trừ 6to4 và Teredo vì chúng bọc được địa chỉ IPv4 nội bộ.
        IpAddr::V6(a) => { let s = a.segments(); (s[0] & 0xe000) == 0x2000 && s[0] != 0x2002 && !(s[0] == 0x2001 && s[1] == 0) }
    }
}

/// Địa chỉ của tên miền do khách nhập. Bên gọi phải kết nối đúng các địa chỉ này, không phân giải lại.
pub async fn resolve(app: &App, host: &str, port: u16) -> Result<Vec<std::net::SocketAddr>> {
    let addrs: Vec<_> = tokio::net::lookup_host((host, port)).await.context("không phân giải được tên miền")?.collect();
    if addrs.is_empty() { bail!("tên miền không có địa chỉ"); }
    if !app.cfg.allow_private_targets && !addrs.iter().all(|a| public(a.ip())) {
        bail!("tên miền trỏ về địa chỉ nội bộ");
    }
    Ok(addrs)
}

/// URL do khách nhập: chỉ https tới địa chỉ công cộng, để không dò được mạng nội bộ từ máy chủ này.
pub fn check_url(app: &App, url: &str) -> ApiResult<url::Url> {
    let u = url::Url::parse(url).map_err(|_| bad("URL không hợp lệ"))?;
    if app.cfg.allow_private_targets { return Ok(u); }
    if u.scheme() != "https" || u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() {
        return Err(bad("Webhook phải là địa chỉ https"));
    }
    Ok(u)
}

pub async fn send(app: &App, kind: &str, t: &Value, body: &Value) -> Result<()> {
    let s = |k: &str| t[k].as_str().unwrap_or_default();
    if kind == "email" {
        let text = body["text"].as_str().unwrap_or_default();
        let link = body["instance_id"].as_str().map(|i| format!("{}/i/{i}\n\n", app.cfg.public_url)).unwrap_or_default();
        crate::mail::queue(app, &app.db, s("email"), &format!("[vDB] {text}"), &format!("{text}\n\n{link}HiTechCloud vDB")).await?;
        return Ok(());
    }
    if kind == "telegram" {
        let r = app.http.post(format!("https://api.telegram.org/bot{}/sendMessage", s("token"))).json(&json!({"chat_id": s("chat_id"), "text": format!("HiTechCloud vDB\n{}", body["text"].as_str().unwrap_or_default())}))
            .send().await.map_err(|e| e.without_url()).context("không gọi được Telegram")?;
        let ok = r.status().is_success();
        let v: Value = r.json().await.unwrap_or_default();
        if !ok { bail!("Telegram từ chối: {}", v["description"].as_str().unwrap_or("không rõ lý do")); }
        return Ok(());
    }
    let u = check_url(app, s("url")).map_err(|e| anyhow::anyhow!("{e}"))?;
    let host = u.host_str().context("thiếu tên miền")?.trim_matches(['[', ']']).to_string();
    let addrs = resolve(app, &host, u.port_or_known_default().unwrap_or(443)).await?;
    // Ghim đúng địa chỉ vừa kiểm và không theo chuyển hướng, nếu không việc kiểm ở trên vô nghĩa.
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).redirect(reqwest::redirect::Policy::none()).no_proxy().resolve_to_addrs(&host, &addrs).build()?;
    let raw = body.to_string();
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(s("secret").as_bytes())?;
    mac.update(raw.as_bytes());
    let r = http.post(u).header("content-type", "application/json").header("x-vdb-signature", format!("sha256={}", hex::encode(mac.finalize().into_bytes()))).body(raw)
        .send().await.map_err(|e| e.without_url()).context("không gọi được webhook")?;
    if !r.status().is_success() { bail!("webhook trả mã {}", r.status().as_u16()); }
    Ok(())
}

/// Số liệu mới nhất theo định dạng văn bản của Prometheus.
pub async fn prometheus(app: &App, project: Uuid) -> Result<String> {
    #[derive(sqlx::FromRow)]
    struct Row { name: String, engine: String, ordinal: i32, role: String, healthy: bool, lag_seconds: Option<f64>, vcpu: i32, ram_mb: i32, storage_gb: i32, cpu: Option<f32>, mem: Option<i64>, rx: Option<i64>, tx: Option<i64>, disk: Option<i64> }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.name, i.engine, m.ordinal, m.role, m.healthy, m.lag_seconds, m.vcpu, m.ram_mb, m.storage_gb, x.cpu_percent cpu, x.mem_bytes mem, x.net_rx rx, x.net_tx tx,
           (SELECT disk_bytes FROM metrics d WHERE d.member_id = m.id AND disk_bytes IS NOT NULL ORDER BY at DESC LIMIT 1) disk
         FROM instances i JOIN members m ON m.instance_id = i.id LEFT JOIN LATERAL (SELECT * FROM metrics x WHERE x.member_id = m.id AND at > now() - interval '5 minutes' ORDER BY at DESC LIMIT 1) x ON true
         WHERE i.project_id = $1 AND i.deleted_at IS NULL ORDER BY i.name, m.ordinal").bind(project).fetch_all(&app.db).await?;
    let conns: Vec<(String, String, i64)> = sqlx::query_as("SELECT i.name, e.kind, sum(e.active_connections)::bigint FROM instances i JOIN endpoints e ON e.instance_id = i.id WHERE i.project_id = $1 AND i.deleted_at IS NULL GROUP BY 1, 2 ORDER BY 1, 2").bind(project).fetch_all(&app.db).await?;
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let mut out = String::new();
    type Get = fn(&Row) -> Option<f64>;
    let gauges: [(&str, &str, &str, Get); 10] = [
        ("vdb_up", "gauge", "1 nếu node khoẻ", |r| Some(f64::from(u8::from(r.healthy)))),
        ("vdb_cpu_cores_used", "gauge", "Số vCPU đang dùng", |r| r.cpu.map(|v| f64::from(v) / 100.0)),
        ("vdb_cpu_cores_limit", "gauge", "Số vCPU của gói", |r| Some(r.vcpu.into())),
        ("vdb_memory_bytes", "gauge", "RAM đang dùng", |r| r.mem.map(|v| v as f64)),
        ("vdb_memory_limit_bytes", "gauge", "RAM của gói", |r| Some(f64::from(r.ram_mb) * 1048576.0)),
        ("vdb_disk_bytes", "gauge", "Dung lượng dữ liệu", |r| r.disk.map(|v| v as f64)),
        ("vdb_disk_limit_bytes", "gauge", "Đĩa của gói", |r| Some(f64::from(r.storage_gb) * 1073741824.0)),
        ("vdb_replication_lag_seconds", "gauge", "Độ trễ sao chép", |r| r.lag_seconds.filter(|_| r.role == "replica")),
        ("vdb_network_receive_bytes_total", "counter", "Byte nhận vào", |r| r.rx.map(|v| v as f64)),
        ("vdb_network_transmit_bytes_total", "counter", "Byte gửi ra", |r| r.tx.map(|v| v as f64)),
    ];
    for (name, ty, help, get) in gauges {
        out += &format!("# HELP {name} {help}\n# TYPE {name} {ty}\n");
        for r in &rows {
            if let Some(v) = get(r) {
                out += &format!("{name}{{instance_name=\"{}\",engine=\"{}\",node=\"{}\",role=\"{}\"}} {v}\n", esc(&r.name), r.engine, r.ordinal, r.role);
            }
        }
    }
    out += "# HELP vdb_connections Kết nối đang mở qua gateway\n# TYPE vdb_connections gauge\n";
    for (n, k, v) in conns { out += &format!("vdb_connections{{instance_name=\"{}\",endpoint=\"{k}\"}} {v}\n", esc(&n)); }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::public;
    #[test]
    fn blocks_internal_addresses() {
        for ip in ["10.0.0.1", "127.0.0.1", "169.254.169.254", "100.64.1.1", "192.168.1.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1", "2002:a00:1::", "64:ff9b::a00:1"] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "2606:4700::1111"] { assert!(public(ip.parse().unwrap()), "{ip}"); }
    }
}
