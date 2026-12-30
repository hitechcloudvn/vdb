use super::*;

const UID: u64 = 999;
const DATA: &str = "/var/lib/postgresql/data";

/// WAL chờ gom lên kho và dữ liệu dùng để khôi phục về thời điểm, đều nằm trong volume nhưng ngoài PGDATA.
pub const WAL: &str = "/var/lib/postgresql/data/vdb-wal";
pub const SEED: &str = "/var/lib/postgresql/data/vdb-seed";

// Volume rỗng của replica được nạp bằng pg_basebackup trước khi chạy postgres.
const START: &str = r#"#!/bin/bash
set -eo pipefail
export PGPASSFILE=/vdb/pgpass
VOL=$(dirname "$PGDATA")
if [ "$VDB_ARCHIVE" = 1 ]; then install -d -o postgres -g postgres -m 700 "$VOL/vdb-wal"; else rm -rf "$VOL/vdb-wal"; fi
# Khôi phục về thời điểm: chờ máy điều phối chép đủ bản nền và WAL. Giải nén ra chỗ khác rồi mới đổi tên.
SEED="$VOL/vdb-seed"
if [ -n "$VDB_TARGET" ] && [ ! -s "$PGDATA/PG_VERSION" ]; then
  until [ -e "$SEED/ready" ]; do sleep 1; done
  chown postgres "$VOL"
  rm -rf "$SEED/pgdata" "$PGDATA"
  install -d -o postgres -g postgres -m 700 "$SEED/pgdata"
  gosu postgres tar -xzf "$SEED/base.tar.gz" -C "$SEED/pgdata"
  gosu postgres touch "$SEED/pgdata/recovery.signal"
  mv "$SEED/pgdata" "$PGDATA"
  rm -f "$SEED/base.tar.gz"
fi
REPLAY=()
if [ -e "$PGDATA/recovery.signal" ]; then
  echo x >> "$SEED/attempts"
  REPLAY=(-c "restore_command=gunzip -c $SEED/wal/%f.gz > %p" -c "recovery_target_time=$VDB_TARGET" -c recovery_target_action=promote -c hot_standby=off)
fi
if [ "$VDB_ROLE" = replica ] && [ ! -s "$PGDATA/PG_VERSION" ]; then
  rm -rf "$PGDATA"
  install -d -o postgres -g postgres -m 700 "$PGDATA"
  chown postgres "$(dirname "$PGDATA")"
  gosu postgres pg_basebackup -d "$VDB_PRIMARY" -D "$PGDATA" -R -X stream --checkpoint=fast
fi
# Khách không phải superuser nên pgvector cần được đánh dấu tin cậy mới tự bật được.
for f in /usr/share/postgresql/*/extension/vector.control; do
  [ ! -f "$f" ] || grep -q '^trusted' "$f" || printf '\ntrusted = true\n' >> "$f"
done
exec docker-entrypoint.sh postgres -c config_file=/vdb/postgresql.conf -c hba_file=/vdb/pg_hba.conf "${REPLAY[@]}"
"#;

pub fn spec(c: &Cluster, m: &Member) -> Result<ContainerSpec> {
    let mut s = c.base_spec(m)?;
    let leaf = c.leaf(m)?;
    let ram = m.ram_mb;
    let mut conf = format!(
        "listen_addresses = '*'\nport = 5432\nssl = on\nssl_cert_file = '/vdb/tls.crt'\nssl_key_file = '/vdb/tls.key'\n\
         ssl_min_protocol_version = 'TLSv1.2'\npassword_encryption = 'scram-sha-256'\n\
         shared_buffers = {}MB\neffective_cache_size = {}MB\nmax_connections = {}\n\
         wal_level = replica\nhot_standby = on\nmax_wal_senders = 10\nwal_keep_size = 1024MB\nwal_log_hints = on\n\
         max_wal_size = 2GB\ncheckpoint_completion_target = 0.9\nrandom_page_cost = 1.1\nlog_connections = off\ntimezone = 'UTC'\n\
         shared_preload_libraries = 'pg_stat_statements'\npg_stat_statements.track_utility = off\n",
        ram / 4, ram * 3 / 4, max_connections(c, m),
    );
    if c.inst.pitr_enabled {
        conf += &format!("archive_mode = always\narchive_command = 'cp %p {WAL}/%f.tmp && sync {WAL}/%f.tmp && mv {WAL}/%f.tmp {WAL}/%f'\n");
    }
    for k in ["work_mem", "maintenance_work_mem", "statement_timeout", "idle_in_transaction_session_timeout", "log_min_duration_statement", "autovacuum"] {
        if let Some(v) = c.param(k) {
            conf += &format!("{k} = {v}\n");
        }
    }
    s.cmd = vec!["bash".into(), "/vdb/start.sh".into()];
    s.entrypoint = Some(vec![]);
    s.env = vec![
        format!("PGDATA={DATA}/pgdata"),
        "POSTGRES_PASSWORD_FILE=/vdb/sys".into(),
        "POSTGRES_INITDB_ARGS=--data-checksums --locale-provider=icu --icu-locale=und --encoding=UTF8".into(),
        format!("VDB_ROLE={}", m.role),
    ];
    if c.inst.pitr_enabled {
        s.env.push("VDB_ARCHIVE=1".into());
    }
    if let Some(t) = c.inst.pitr_time.filter(|_| m.role == "primary" && m.state == "pending") {
        s.env.push(format!("VDB_TARGET={}", t.to_rfc3339()));
    }
    if m.role == "replica" {
        let p = c.primary()?;
        s.env.push(format!(
            "VDB_PRIMARY=host={} port={} user=vdb_repl sslmode=verify-ca sslrootcert=/vdb/ca.crt",
            c.host(p)?.address, c.port(p, "client")?
        ));
    }
    s.data_path = Some(DATA);
    s.files = vec![
        file("/vdb/start.sh", START, 0o555, 0),
        file("/vdb/postgresql.conf", conf, 0o444, UID),
        file("/vdb/pg_hba.conf", "local all postgres peer\nhost all postgres all reject\n\
              hostssl replication vdb_repl all scram-sha-256\nhost all vdb_repl all reject\nhostssl all all all scram-sha-256\n", 0o444, UID),
        file("/vdb/sys", c.sys.clone(), 0o400, UID),
        file("/vdb/pgpass", format!("*:*:*:vdb_repl:{}\n", c.sys), 0o600, UID),
        file("/vdb/tls.crt", leaf.cert, 0o444, UID),
        file("/vdb/tls.key", leaf.key, 0o400, UID),
        file("/vdb/ca.crt", c.ca.cert_pem.clone(), 0o444, UID),
    ];
    Ok(s)
}

/// Bản nền dạng tar.gz in ra stdout, đi qua kết nối sao chép nên không cần quyền đọc file.
pub fn base_backup() -> Vec<String> {
    sh("export PGPASSFILE=/vdb/pgpass; exec gosu postgres pg_basebackup -d 'host=127.0.0.1 user=vdb_repl sslmode=require' -D - -Ft -Z1 -X none --checkpoint=fast")
}

pub async fn sql(c: &Cluster, m: &Member, db: &str, sql: &str) -> Result<String> {
    c.sh(m, r#"printf '%s' "$VDB_SQL" | gosu postgres psql -X -q -At -v ON_ERROR_STOP=1 -d "$VDB_DB""#, &[("VDB_SQL", sql), ("VDB_DB", db)]).await
}

pub async fn ready(c: &Cluster, m: &Member) -> Result<()> {
    // Lúc initdb, server tạm chỉ nghe unix socket, nên phải hỏi qua TCP để không nhầm là đã xong.
    c.sh(m, "pg_isready -q -h 127.0.0.1 -p 5432", &[]).await.map(drop)
}

pub async fn bootstrap(c: &Cluster, m: &Member) -> Result<()> {
    let pw = &c.sys;
    sql(c, m, "postgres", &format!(
        "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'vdb_repl') THEN CREATE ROLE vdb_repl REPLICATION LOGIN; END IF; END $$;\n\
         ALTER ROLE vdb_repl PASSWORD '{pw}';\nREVOKE CONNECT ON DATABASE postgres FROM PUBLIC;\nREVOKE CONNECT ON DATABASE template1 FROM PUBLIC;\nCREATE EXTENSION IF NOT EXISTS pg_stat_statements;"
    )).await?;
    Ok(())
}

/// Replica từ chối chạy khi max_connections thấp hơn primary, nên lúc giảm phải đổi primary trước.
pub async fn primary_first(c: &Cluster) -> Result<bool> {
    let p = c.primary()?;
    let now: i32 = sql(c, p, "postgres", "SHOW max_connections").await?.trim().parse()?;
    Ok(now > max_connections(c, p).parse()?)
}
/// Replica còn phải phát lại bản ghi đổi tham số của primary rồi mới được khởi động lại với giá trị thấp hơn.
pub async fn catch_up(c: &Cluster, m: &Member) -> Result<()> {
    let lsn = sql(c, c.primary()?, "postgres", "SELECT pg_current_wal_lsn()").await?;
    for _ in 0..30 {
        if sql(c, m, "postgres", &format!("SELECT pg_last_wal_replay_lsn() >= '{}'", lsn.trim())).await?.trim() == "t" {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    bail!("quá 60 giây")
}
fn max_connections(c: &Cluster, m: &Member) -> String {
    c.param_or("max_connections", (m.ram_mb / 10).clamp(50, 2000))
}

pub async fn lag(c: &Cluster, m: &Member) -> Result<f64> {
    let out = sql(c, m, "postgres",
        "SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM pg_stat_wal_receiver) THEN -1 \
         WHEN pg_last_wal_receive_lsn() = pg_last_wal_replay_lsn() THEN 0 \
         ELSE COALESCE(EXTRACT(EPOCH FROM now() - pg_last_xact_replay_timestamp()), 0) END").await?;
    let lag: f64 = out.trim().parse()?;
    if lag < 0.0 {
        bail!("replica mất kết nối với primary");
    }
    Ok(lag)
}

pub async fn promote(c: &Cluster, m: &Member) -> Result<()> {
    let out = sql(c, m, "postgres", "SELECT CASE WHEN pg_is_in_recovery() THEN pg_promote(true, 60) ELSE true END").await?;
    if out.trim() != "t" {
        bail!("PostgreSQL không promote được trong 60 giây");
    }
    Ok(())
}

/// Đối tượng trong mỗi database thuộc role chung `<db>__owner`, nên nhiều user admin làm việc
/// trên cùng bảng và xoá user không vướng quyền sở hữu.
pub async fn create_database(c: &Cluster, db: &str) -> Result<()> {
    let p = c.primary()?;
    for r in ["owner", "rw", "ro"] {
        sql(c, p, "postgres", &format!(
            "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{db}__{r}') THEN CREATE ROLE \"{db}__{r}\" NOLOGIN; END IF; END $$"
        )).await?;
    }
    if sql(c, p, "postgres", &format!("SELECT 1 FROM pg_database WHERE datname = '{db}'")).await?.trim() != "1" {
        sql(c, p, "postgres", &format!("CREATE DATABASE \"{db}\" OWNER \"{db}__owner\" TEMPLATE template0")).await?;
    }
    sql(c, p, db, &format!(
        "REVOKE ALL ON DATABASE \"{db}\" FROM PUBLIC;\n\
         GRANT CONNECT, TEMPORARY ON DATABASE \"{db}\" TO \"{db}__owner\", \"{db}__rw\", \"{db}__ro\";\n\
         GRANT USAGE ON SCHEMA public TO \"{db}__rw\", \"{db}__ro\";\n\
         ALTER DEFAULT PRIVILEGES FOR ROLE \"{db}__owner\" GRANT USAGE ON SCHEMAS TO \"{db}__rw\", \"{db}__ro\";\n\
         ALTER DEFAULT PRIVILEGES FOR ROLE \"{db}__owner\" GRANT SELECT ON TABLES TO \"{db}__ro\";\n\
         ALTER DEFAULT PRIVILEGES FOR ROLE \"{db}__owner\" GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO \"{db}__rw\";\n\
         ALTER DEFAULT PRIVILEGES FOR ROLE \"{db}__owner\" GRANT USAGE, SELECT ON SEQUENCES TO \"{db}__rw\";"
    )).await?;
    Ok(())
}

pub async fn drop_database(c: &Cluster, db: &str) -> Result<()> {
    let p = c.primary()?;
    sql(c, p, "postgres", &format!("DROP DATABASE IF EXISTS \"{db}\" WITH (FORCE)")).await?;
    sql(c, p, "postgres", &format!("DROP ROLE IF EXISTS \"{db}__owner\", \"{db}__rw\", \"{db}__ro\"")).await?;
    Ok(())
}

pub async fn apply_user(c: &Cluster, u: &DbUser, pw: &str) -> Result<()> {
    let n = &u.name;
    let mut q = format!(
        "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{n}') THEN CREATE ROLE \"{n}\" LOGIN; END IF; END $$;\n\
         ALTER ROLE \"{n}\" LOGIN NOSUPERUSER NOCREATEROLE NOCREATEDB NOREPLICATION PASSWORD '{pw}';\n"
    );
    let role = match u.access.as_str() { "admin" => "owner", "readwrite" => "rw", _ => "ro" };
    for db in &u.databases {
        q += &format!("GRANT \"{db}__{role}\" TO \"{n}\";\n");
        if role == "owner" {
            q += &format!("ALTER ROLE \"{n}\" IN DATABASE \"{db}\" SET role = '{db}__owner';\n");
        }
    }
    sql(c, c.primary()?, "postgres", &q).await?;
    Ok(())
}

pub async fn drop_user(c: &Cluster, n: &str) -> Result<()> {
    let p = c.primary()?;
    for db in &c.databases {
        sql(c, p, db, &format!(
            "DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{n}') THEN \
             REASSIGN OWNED BY \"{n}\" TO \"{db}__owner\"; DROP OWNED BY \"{n}\"; END IF; END $$"
        )).await?;
    }
    sql(c, p, "postgres", &format!(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = '{n}';\nDROP ROLE IF EXISTS \"{n}\";"
    )).await?;
    Ok(())
}

pub fn backup(c: &Cluster) -> Vec<(String, Vec<String>)> {
    c.databases.iter().map(|db| (format!("{db}.dump"), sh(format!("exec gosu postgres pg_dump -Fc --no-acl -d '{db}'")))).collect()
}

pub async fn restore(c: &Cluster, m: &Member, object: &str) -> Result<()> {
    let db = object.strip_suffix(".dump").context("tên object lạ")?;
    vdb_core::names::identifier(db).map_err(anyhow::Error::msg)?;
    let path = restore_path(c.engine());
    // --clean để chạy lại được khi lần trước đứt giữa chừng.
    c.sh(m, &format!("gosu postgres pg_restore --clean --if-exists --no-owner --no-acl --role='{db}__owner' --exit-on-error -d '{db}' {path}"), &[]).await?;
    Ok(())
}
