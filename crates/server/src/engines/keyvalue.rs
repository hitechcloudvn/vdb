//! Redis và Valkey.
use super::*;
use sha2::{Digest, Sha256};

const UID: u64 = 999;

fn bin(c: &Cluster) -> &'static str {
    if c.engine() == Engine::Valkey { "valkey" } else { "redis" }
}
fn cli(c: &Cluster) -> String {
    format!("REDISCLI_AUTH=\"$(cat /vdb/sys)\" {}-cli --no-auth-warning --tls --cacert /vdb/ca.crt -h 127.0.0.1 --user vdbsys -e", bin(c))
}

fn acl(c: &Cluster) -> String {
    let sha = |s: &str| hex::encode(Sha256::digest(s.as_bytes()));
    let mut out = format!("user vdbsys on #{} ~* &* +@all\n", sha(&c.sys));
    for (u, pw) in &c.users {
        let rules = match u.access.as_str() {
            "admin" => "+@all -@admin -@dangerous +info +keys +sort +flushdb +flushall",
            "readwrite" => "+@all -@admin -@dangerous +info +keys +sort",
            _ => "-@all +@read +@connection +@pubsub -@admin -@dangerous -publish -spublish +info +keys",
        };
        out += &format!("user {} on #{} ~* &* {rules}\n", u.name, sha(pw));
    }
    out
}

pub fn spec(c: &Cluster, m: &Member, restoring: bool) -> Result<ContainerSpec> {
    let mut s = c.base_spec(m)?;
    let leaf = c.leaf(m)?;
    let aof = if restoring { "no".to_string() } else { c.param_or("appendonly", "yes") };
    let mut conf = format!(
        "port 0\ntls-port 6379\ntls-cert-file /vdb/tls.crt\ntls-key-file /vdb/tls.key\ntls-ca-cert-file /vdb/ca.crt\n\
         tls-auth-clients no\ntls-replication yes\naclfile /vdb/users.acl\ndir /data\ndaemonize no\n\
         maxmemory {}mb\nappendonly {aof}\nmasteruser vdbsys\nmasterauth {}\nreplica-read-only yes\n",
        i64::from(m.ram_mb) * 70 / 100, c.sys,
    );
    for k in ["maxmemory-policy", "timeout", "maxclients"] {
        if let Some(v) = c.param(k) {
            conf += &format!("{k} {v}\n");
        }
    }
    if m.role == "replica" {
        let p = c.primary()?;
        conf += &format!("replicaof {} {}\n", c.host(p)?.address, c.port(p, "client")?);
    }
    s.cmd = vec![format!("{}-server", bin(c)), "/vdb/server.conf".into()];
    s.data_path = Some("/data");
    s.files = vec![
        file("/vdb/server.conf", conf, 0o400, UID),
        file("/vdb/users.acl", acl(c), 0o400, UID),
        file("/vdb/sys", c.sys.clone(), 0o400, UID),
        file("/vdb/tls.crt", leaf.cert, 0o444, UID),
        file("/vdb/tls.key", leaf.key, 0o400, UID),
        file("/vdb/ca.crt", c.ca.cert_pem.clone(), 0o444, UID),
    ];
    Ok(s)
}

pub(super) async fn cmd(c: &Cluster, m: &Member, args: &str) -> Result<String> {
    c.sh(m, &format!("{} {args}", cli(c)), &[]).await
}

pub async fn ready(c: &Cluster, m: &Member) -> Result<()> {
    // PING trả lời cả khi đang nạp dữ liệu; INFO cho biết đã nạp xong chưa.
    let info = cmd(c, m, "INFO persistence").await?;
    if !info.lines().any(|l| l.trim() == "loading:0") {
        bail!("đang nạp dữ liệu");
    }
    Ok(())
}

pub async fn lag(c: &Cluster, m: &Member) -> Result<f64> {
    let info = cmd(c, m, "INFO replication").await?;
    let get = |k: &str| info.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix(':').map(str::to_string));
    if get("master_link_status").as_deref() != Some("up") {
        bail!("replica mất kết nối với primary");
    }
    Ok(get("master_last_io_seconds_ago").and_then(|v| v.parse().ok()).unwrap_or(0.0))
}

pub async fn promote(c: &Cluster, m: &Member) -> Result<()> {
    cmd(c, m, "REPLICAOF NO ONE").await.map(drop)
}

/// ACL không được sao chép giữa các node nên phải nạp lên từng node.
pub async fn reload_acl(c: &Cluster) -> Result<()> {
    for m in c.members.iter().filter(|m| m.state == "ready") {
        c.host(m)?.upload(&m.container(), &[file("/vdb/users.acl", acl(c), 0o400, UID)]).await?;
        cmd(c, m, "ACL LOAD").await?;
    }
    Ok(())
}

pub fn backup(c: &Cluster) -> Vec<(String, Vec<String>)> {
    vec![("dump.rdb".into(), sh(format!("{} --rdb /data/vdb-dump.$$ >&2 && cat /data/vdb-dump.$$; r=$?; rm -f /data/vdb-dump.$$; exit $r", cli(c))))]
}

/// RDB chỉ được đọc khi AOF tắt: chạy một lượt không AOF, bật AOF để ghi lại toàn bộ dữ liệu,
/// rồi về cấu hình thường.
pub async fn restore(c: &Cluster, m: &Member) -> Result<()> {
    let path = restore_path(c.engine());
    // SHUTDOWN NOSAVE không dùng được vì Docker tự khởi động lại; tắt lưu RDB trước khi thay file.
    c.sh(m, &format!("{} CONFIG SET save '' >/dev/null && {} CONFIG SET appendonly no >/dev/null && rm -rf /data/appendonlydir && mv {path} /data/dump.rdb", cli(c), cli(c)), &[]).await?;
    let host = c.host(m)?;
    host.recreate(&m.container(), &spec(c, m, true)?).await?;
    c.wait_ready(m).await?;
    if c.param("appendonly").as_deref() != Some("no") {
        cmd(c, m, "CONFIG SET appendonly yes").await?;
        for _ in 0..600 {
            let info = cmd(c, m, "INFO persistence").await?;
            let has = |s: &str| info.lines().any(|l| l.trim() == s);
            if has("aof_rewrite_in_progress:0") && has("aof_rewrite_scheduled:0") {
                if !has("aof_last_bgrewrite_status:ok") {
                    bail!("ghi AOF sau khôi phục thất bại");
                }
                host.recreate(&m.container(), &spec(c, m, false)?).await?;
                return c.wait_ready(m).await;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        bail!("ghi AOF sau khôi phục quá lâu");
    }
    Ok(())
}
