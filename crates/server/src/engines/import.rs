//! Chép một database từ máy chủ ngoài vào instance.
//! Máy chủ nguồn không đáng tin: lệnh chạy bằng uid nobody trong container và nạp bằng user của khách,
//! nên dữ liệu cài mã độc cũng không có quyền quản trị engine hay đọc được /vdb.
use super::*;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Serialize, Deserialize)]
pub struct Source {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: String,
    /// Database đích trong instance.
    pub target: String,
    pub tls: bool,
}

pub async fn run(c: &Cluster, s: &Source, ip: IpAddr) -> Result<()> {
    let p = c.primary()?;
    let (user, pw) = c.users.iter().find(|(u, _)| u.is_primary).map(|(u, pw)| (u.name.as_str(), pw.as_str())).context("instance không có user chính")?;
    let (ip, port) = (ip.to_string(), s.port.to_string());
    // Giá trị đi qua biến môi trường, không ghép vào script.
    let env = [("S_IP", ip.as_str()), ("S_HOST", &s.host), ("S_PORT", &port), ("S_USER", &s.user), ("S_PW", &s.password), ("S_DB", &s.database),
        ("S_TLS", if s.tls { "1" } else { "" }), ("T_USER", user), ("T_PW", pw), ("T_DB", &s.target), ("HOME", "/tmp")];
    let env: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let script = match c.family() {
        Family::Postgres => r#"set -euo pipefail
export PGCONNECT_TIMEOUT=15
PGHOST="$S_HOST" PGHOSTADDR="$S_IP" PGPORT="$S_PORT" PGUSER="$S_USER" PGPASSWORD="$S_PW" PGDATABASE="$S_DB" PGSSLMODE=$([ -n "$S_TLS" ] && echo require || echo disable) \
  pg_dump -Fc --no-owner --no-acl --no-comments --no-publications --no-subscriptions --lock-wait-timeout=60s |
PGHOST=127.0.0.1 PGPORT=5432 PGUSER="$T_USER" PGPASSWORD="$T_PW" PGSSLMODE=require \
  pg_restore --clean --if-exists --no-owner --no-acl --role="${T_DB}__owner" --single-transaction --exit-on-error -d "$T_DB""#.to_string(),
        Family::Mysql if mysql::maria(c) => mysql_script("mariadb-dump", "mariadb --sandbox", "--ssl --skip-ssl-verify-server-cert", "--skip-ssl", "--ssl --skip-ssl-verify-server-cert"),
        Family::Mysql => mysql_script("mysqldump --set-gtid-purged=OFF --column-statistics=0", "mysql", "--ssl-mode=REQUIRED", "--ssl-mode=DISABLED --get-server-public-key", "--ssl-mode=REQUIRED"),
        _ => bail!("engine chưa hỗ trợ chuyển dữ liệu"),
    };
    c.host(p)?.exec(&p.container(), &["gosu".into(), "65534:65534".into(), "bash".into(), "-c".into(), script], &env).await.map(drop)
}

fn mysql_script(dump: &str, client: &str, tls: &str, plain: &str, local: &str) -> String {
    // sed bỏ DEFINER: user định nghĩa ở nguồn không tồn tại ở đích và khách không có quyền đặt thay.
    format!(r#"set -euo pipefail
if [ -n "$S_TLS" ]; then t="{tls}"; else t="{plain}"; fi
MYSQL_PWD="$S_PW" {dump} --no-tablespaces $t --protocol=tcp -h "$S_IP" -P "$S_PORT" -u "$S_USER" --single-transaction --quick --routines --triggers --max-allowed-packet=1G -- "$S_DB" |
  LC_ALL=C sed -E 's/^(\/\*![0-9]+ )(DEFINER=[^ ]+)( SQL SECURITY [A-Z]+)? /\1\3 /; s/^(\/\*![0-9]+ CREATE\*\/ \/\*![0-9]+ )DEFINER=[^ ]+(\*\/)/\1\2/; s/^CREATE DEFINER=[^ ]+ /CREATE /' |
  MYSQL_PWD="$T_PW" {client} {local} --protocol=tcp -h 127.0.0.1 -P 3306 -u "$T_USER" --local-infile=0 "$T_DB""#)
}
