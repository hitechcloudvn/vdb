//! MySQL và MariaDB: chung mô hình, khác tên lệnh và cú pháp sao chép.
use super::*;

const UID: u64 = 999;
const DATA: &str = "/var/lib/mysql";

pub(super) fn maria(c: &Cluster) -> bool {
    c.engine() == Engine::Mariadb
}
pub(super) fn cli(c: &Cluster) -> &'static str {
    if maria(c) { "mariadb --defaults-extra-file=/vdb/client.cnf" } else { "mysql --defaults-extra-file=/vdb/client.cnf" }
}

pub fn spec(c: &Cluster, m: &Member) -> Result<ContainerSpec> {
    let mut s = c.base_spec(m)?;
    let leaf = c.leaf(m)?;
    let ram = m.ram_mb;
    let mut conf = format!(
        "[mysqld]\nserver_id={}\nlog_bin=binlog\nbinlog_format=ROW\nbinlog_expire_logs_seconds=259200\nsync_binlog=1\n\
         ssl_ca=/vdb/ca.crt\nssl_cert=/vdb/tls.crt\nssl_key=/vdb/tls.key\nrequire_secure_transport=ON\ntls_version=TLSv1.2,TLSv1.3\n\
         log_bin_trust_function_creators=ON\nlocal_infile=OFF\nskip_name_resolve=ON\ncharacter_set_server=utf8mb4\n\
         innodb_buffer_pool_size={}M\nmax_connections={}\nread_only={}\n",
        m.ordinal + 1,
        if ram <= 2048 { ram / 2 } else { ram * 65 / 100 },
        c.param_or("max_connections", (ram / 10).clamp(100, 4000)),
        if m.role == "replica" { "ON" } else { "OFF" },
    );
    conf += if maria(c) {
        "gtid_strict_mode=ON\nlog_slave_updates=ON\nrelay_log=relay\n"
    } else {
        "gtid_mode=ON\nenforce_gtid_consistency=ON\n"
    };
    for k in ["max_allowed_packet", "wait_timeout", "long_query_time", "slow_query_log", "innodb_flush_log_at_trx_commit"] {
        if let Some(v) = c.param(k) {
            conf += &format!("{k}={v}\n");
        }
    }
    let prefix = if maria(c) { "MARIADB" } else { "MYSQL" };
    s.env = vec![format!("{prefix}_ROOT_PASSWORD_FILE=/vdb/sys"), format!("{prefix}_ROOT_HOST=localhost")];
    s.cmd = vec![if maria(c) { "mariadbd" } else { "mysqld" }.into()];
    s.data_path = Some(DATA);
    let mut client = format!("[client]\nuser=root\npassword={}\n", c.sys);
    if maria(c) {
        client += "ssl-verify-server-cert=0\n";
    }
    s.files = vec![
        file("/etc/mysql/conf.d/zz-vdb.cnf", conf, 0o444, 0),
        file("/vdb/sys", c.sys.clone(), 0o400, UID),
        file("/vdb/client.cnf", client, 0o400, 0),
        file("/vdb/repl.cnf", format!("[client]\nuser=vdb_repl\npassword={}\nssl-ca=/vdb/ca.crt\n", c.sys), 0o400, 0),
        file("/vdb/tls.crt", leaf.cert, 0o444, UID),
        file("/vdb/tls.key", leaf.key, 0o400, UID),
        file("/vdb/ca.crt", c.ca.cert_pem.clone(), 0o444, UID),
    ];
    Ok(s)
}

pub(super) async fn sql(c: &Cluster, m: &Member, sql: &str) -> Result<String> {
    c.sh(m, &format!(r#"printf '%s' "$VDB_SQL" | {} -N"#, cli(c)), &[("VDB_SQL", sql)]).await
}

pub async fn ready(c: &Cluster, m: &Member) -> Result<()> {
    // Server tạm lúc khởi tạo chạy với --skip-networking, nên @@port = 0 nghĩa là chưa xong.
    let out = sql(c, m, "SELECT @@port").await?;
    if out.trim() != "3306" {
        bail!("đang khởi tạo");
    }
    Ok(())
}

pub async fn bootstrap(c: &Cluster, m: &Member) -> Result<()> {
    // Quyền đọc dùng khi replica mới lấy bản chụp đầu tiên từ primary.
    let extra = if maria(c) { "REPLICATION SLAVE, BINLOG MONITOR, SHOW CREATE ROUTINE" } else { "REPLICATION SLAVE, REPLICATION CLIENT" };
    let mut q = format!(
        "CREATE USER IF NOT EXISTS 'vdb_repl'@'%' IDENTIFIED BY '{pw}' REQUIRE SSL;\nALTER USER 'vdb_repl'@'%' IDENTIFIED BY '{pw}' REQUIRE SSL;\n\
         GRANT SELECT, RELOAD, PROCESS, LOCK TABLES, SHOW VIEW, TRIGGER, EVENT, {extra} ON *.* TO 'vdb_repl'@'%';\n", pw = c.sys);
    if !maria(c) {
        q += "GRANT SHOW_ROUTINE ON *.* TO 'vdb_repl'@'%';\n";
    }
    sql(c, m, &q).await?;
    Ok(())
}

pub async fn join(c: &Cluster, m: &Member) -> Result<()> {
    if !sql(c, m, "SHOW REPLICA STATUS").await?.trim().is_empty() {
        return Ok(());
    }
    let p = c.primary()?;
    let (host, port) = (&c.host(p)?.address, c.port(p, "client")?);
    let from = format!("-h {host} -P {port} --all-databases --single-transaction --routines --events --triggers --flush-privileges");
    if maria(c) {
        // Dữ liệu nạp ban đầu không được vào binlog của replica, nếu không GTID sẽ lệch thứ tự.
        sql(c, m, "RESET MASTER").await?;
        c.sh(m, &format!(
            "mariadb-dump --defaults-extra-file=/vdb/repl.cnf {from} --gtid --master-data=1 > /var/lib/mysql/vdb.seed && \
             {} --init-command='SET sql_log_bin=0' < /var/lib/mysql/vdb.seed; r=$?; rm -f /var/lib/mysql/vdb.seed; exit $r", cli(c)), &[]).await?;
        sql(c, m, &format!(
            "CHANGE MASTER TO MASTER_HOST='{host}', MASTER_PORT={port}, MASTER_USER='vdb_repl', MASTER_PASSWORD='{}', \
             MASTER_SSL=1, MASTER_SSL_CA='/vdb/ca.crt', MASTER_USE_GTID=slave_pos, MASTER_CONNECT_RETRY=5;\nSTART REPLICA;", c.sys)).await?;
    } else {
        sql(c, m, "RESET BINARY LOGS AND GTIDS").await?;
        c.sh(m, &format!(
            "mysqldump --defaults-extra-file=/vdb/repl.cnf {from} --set-gtid-purged=ON > /var/lib/mysql/vdb.seed && \
             {} < /var/lib/mysql/vdb.seed; r=$?; rm -f /var/lib/mysql/vdb.seed; exit $r", cli(c)), &[]).await?;
        sql(c, m, &format!(
            "CHANGE REPLICATION SOURCE TO SOURCE_HOST='{host}', SOURCE_PORT={port}, SOURCE_USER='vdb_repl', SOURCE_PASSWORD='{}', \
             SOURCE_SSL=1, SOURCE_SSL_CA='/vdb/ca.crt', SOURCE_AUTO_POSITION=1, SOURCE_CONNECT_RETRY=5, SOURCE_RETRY_COUNT=0;\nSTART REPLICA;", c.sys)).await?;
    }
    Ok(())
}

pub async fn lag(c: &Cluster, m: &Member) -> Result<f64> {
    let out = c.sh(m, &format!("{} -e 'SHOW REPLICA STATUS\\G'", cli(c)), &[]).await?;
    let get = |a: &str, b: &str| out.lines().filter_map(|l| l.trim().split_once(": ")).find(|(k, _)| *k == a || *k == b).map(|(_, v)| v.trim().to_string());
    let sql_err = get("Last_SQL_Error", "Last_Error").unwrap_or_default();
    get("Seconds_Behind_Source", "Seconds_Behind_Master").and_then(|v| v.parse().ok())
        .with_context(|| format!("replica ngừng sao chép {sql_err}"))
}

pub async fn promote(c: &Cluster, m: &Member) -> Result<()> {
    sql(c, m, "STOP REPLICA;\nRESET REPLICA ALL;\nSET GLOBAL read_only=0;").await?;
    Ok(())
}

pub async fn create_database(c: &Cluster, db: &str) -> Result<()> {
    sql(c, c.primary()?, &format!("CREATE DATABASE IF NOT EXISTS `{db}`")).await.map(drop)
}
pub async fn drop_database(c: &Cluster, db: &str) -> Result<()> {
    sql(c, c.primary()?, &format!("DROP DATABASE IF EXISTS `{db}`")).await.map(drop)
}

pub async fn apply_user(c: &Cluster, u: &DbUser, pw: &str) -> Result<()> {
    let n = &u.name;
    let privs = match u.access.as_str() {
        "admin" => "ALL PRIVILEGES",
        "readwrite" => "SELECT, INSERT, UPDATE, DELETE, EXECUTE, SHOW VIEW, CREATE TEMPORARY TABLES, LOCK TABLES",
        _ => "SELECT, SHOW VIEW",
    };
    let mut q = format!("CREATE USER IF NOT EXISTS '{n}'@'%' IDENTIFIED BY '{pw}' REQUIRE SSL;\nALTER USER '{n}'@'%' IDENTIFIED BY '{pw}' REQUIRE SSL;\n");
    for db in &u.databases {
        // Trong GRANT, dấu _ là ký tự đại diện nên phải escape.
        q += &format!("GRANT {privs} ON `{}`.* TO '{n}'@'%';\n", db.replace('_', "\\_"));
    }
    sql(c, c.primary()?, &q).await.map(drop)
}
pub async fn drop_user(c: &Cluster, n: &str) -> Result<()> {
    sql(c, c.primary()?, &format!("DROP USER IF EXISTS '{n}'@'%'")).await.map(drop)
}

pub fn backup(c: &Cluster) -> Vec<(String, Vec<String>)> {
    if c.databases.is_empty() {
        return vec![];
    }
    let (bin, extra) = if maria(c) { ("mariadb-dump", "") } else { ("mysqldump", "--set-gtid-purged=OFF --no-tablespaces") };
    vec![("all.sql.gz".into(), vec!["bash".into(), "-c".into(), format!(
        "set -o pipefail; {bin} --defaults-extra-file=/vdb/client.cnf {extra} --single-transaction --quick --routines --events --triggers --databases {} | gzip -1",
        c.databases.join(" "))])]
}
pub async fn restore(c: &Cluster, m: &Member) -> Result<()> {
    c.host(m)?.exec(&m.container(), &["bash".into(), "-c".into(), format!("set -o pipefail; gunzip -c {} | {}", restore_path(c.engine()), cli(c))], &[]).await.map(drop)
}
