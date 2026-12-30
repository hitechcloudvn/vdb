//! Mỗi họ engine biết cách dựng container, khởi tạo, sao chép, quản lý user và sao lưu.
pub mod import;
mod insights;
mod keyvalue;
mod kafka;
mod memcached;
mod mysql;
mod opensearch;
pub mod postgres;

use crate::{
    crypto::Leaf,
    docker::{ContainerSpec, FileSpec, Host, sh},
    models::*,
};
use anyhow::{Context, Result, bail};
use std::{collections::HashMap, time::Duration};
use uuid::Uuid;
use vdb_core::{Engine, Family, params};

pub use kafka::Topic;

/// Ảnh chụp đầy đủ của một instance để thao tác trên engine.
pub struct Cluster {
    pub inst: Instance,
    pub image: String,
    pub members: Vec<Member>,
    pub hosts: HashMap<Uuid, Host>,
    /// Cổng trên node theo (member, tên cổng).
    pub ports: HashMap<(Uuid, String), u16>,
    pub endpoints: Vec<Endpoint>,
    pub public_host: String,
    /// User kèm mật khẩu đã giải mã.
    pub users: Vec<(DbUser, String)>,
    pub databases: Vec<String>,
    /// Mật khẩu tài khoản hệ thống, khách không thấy.
    pub sys: String,
    pub ca: crate::crypto::Ca,
}

/// Cổng cần mở trên node cho mỗi member: (tên, cổng trong container).
pub fn member_ports(engine: Engine) -> Vec<(&'static str, u16)> {
    let client = ("client", engine.info().port);
    match engine.family() {
        Family::Streaming => vec![client, ("controller", 9093), ("broker", 9094)],
        Family::Search => vec![client, ("transport", 9300)],
        _ => vec![client],
    }
}

/// Endpoint công khai cần có: (kind, ordinal).
pub fn endpoint_kinds(engine: Engine, nodes: i32) -> Vec<(&'static str, i32)> {
    match engine.family() {
        // Client Kafka phải tới được từng broker.
        Family::Streaming => (0..nodes).map(|i| ("node", i)).collect(),
        Family::Search => vec![("any", 0)],
        _ if engine.info().replication && nodes > 1 => vec![("rw", 0), ("ro", 0)],
        _ => vec![("rw", 0)],
    }
}

fn file(path: &str, content: impl Into<String>, mode: u32, uid: u64) -> FileSpec {
    FileSpec { path: path.into(), content: content.into(), mode, uid }
}

impl Cluster {
    pub fn engine(&self) -> Engine {
        *self.inst.engine
    }
    fn family(&self) -> Family {
        self.engine().family()
    }
    pub fn host(&self, m: &Member) -> Result<&Host> {
        self.hosts.get(&m.node_id).context("không kết nối được node của member")
    }
    pub fn port(&self, m: &Member, name: &str) -> Result<u16> {
        self.ports.get(&(m.id, name.to_string())).copied().context("member chưa được cấp cổng")
    }
    pub fn primary(&self) -> Result<&Member> {
        self.members.iter().find(|m| m.role == "primary").context("instance không có primary")
    }
    fn param(&self, name: &str) -> Option<String> {
        params::effective(self.engine(), &self.inst.params.0, name)
    }
    fn param_or(&self, name: &str, auto: impl ToString) -> String {
        self.param(name).unwrap_or_else(|| auto.to_string())
    }
    fn public_port(&self, kind: &str, ordinal: i32) -> Result<i32> {
        self.endpoints.iter().find(|e| e.kind == kind && e.ordinal == ordinal).map(|e| e.public_port).context("thiếu endpoint")
    }
    /// CN là id của instance, nên chứng thư của khách này không có quyền trên cụm khách khác.
    fn leaf(&self, m: &Member) -> Result<Leaf> {
        let sans = [self.public_host.clone(), self.host(m)?.address.clone(), "127.0.0.1".into(), "localhost".into()];
        self.ca.issue(&self.inst.id.to_string(), &sans)
    }

    pub async fn sh(&self, m: &Member, script: &str, env: &[(&str, &str)]) -> Result<String> {
        let env: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        self.host(m)?.exec(&m.container(), &sh(script), &env).await
    }

    fn base_spec(&self, m: &Member) -> Result<ContainerSpec> {
        Ok(ContainerSpec {
            image: self.image.clone(),
            entrypoint: None,
            cmd: vec![],
            env: vec![],
            files: vec![],
            data_path: None,
            ports: member_ports(self.engine()).into_iter()
                .map(|(n, c)| Ok((c, self.port(m, n)?))).collect::<Result<_>>()?,
            vcpu: m.vcpu,
            ram_mb: m.ram_mb,
            storage_gb: m.storage_gb,
        })
    }

    pub fn spec(&self, m: &Member) -> Result<ContainerSpec> {
        match self.family() {
            Family::Postgres => postgres::spec(self, m),
            Family::Mysql => mysql::spec(self, m),
            Family::Keyvalue => keyvalue::spec(self, m, false),
            Family::Memcached => memcached::spec(self, m),
            Family::Search => opensearch::spec(self, m),
            Family::Streaming => kafka::spec(self, m),
        }
    }

    pub async fn recreate(&self, m: &Member) -> Result<()> {
        self.host(m)?.recreate(&m.container(), &self.spec(m)?).await
    }
    /// Ghi lại cấu hình trong container để lần tự khởi động sau vẫn đúng vai trò.
    pub async fn refresh_files(&self, m: &Member) -> Result<()> {
        self.host(m)?.upload(&m.container(), &self.spec(m)?.files).await
    }

    pub async fn primary_first(&self) -> bool {
        self.family() == Family::Postgres && postgres::primary_first(self).await.unwrap_or(false)
    }

    pub async fn catch_up(&self, m: &Member) {
        if self.family() == Family::Postgres && m.role == "replica"
            && let Err(e) = postgres::catch_up(self, m).await {
                tracing::warn!(instance = %self.inst.id, node = m.ordinal, "replica chưa theo kịp primary: {e:#}");
            }
    }

    async fn ready(&self, m: &Member) -> Result<()> {
        match self.family() {
            Family::Postgres => postgres::ready(self, m).await,
            Family::Mysql => mysql::ready(self, m).await,
            Family::Keyvalue => keyvalue::ready(self, m).await,
            Family::Search => opensearch::ready(self, m).await,
            Family::Streaming => kafka::ready(self, m).await,
            Family::Memcached => self.tcp(m).await,
        }
    }
    async fn tcp(&self, m: &Member) -> Result<()> {
        let addr = (self.host(m)?.address.clone(), self.port(m, "client")?);
        tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr)).await.context("quá thời gian kết nối")??;
        Ok(())
    }

    /// Đợi engine nhận lệnh. Báo sớm khi container chết hẳn.
    pub async fn wait_ready(&self, m: &Member) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
        loop {
            let err = match tokio::time::timeout(Duration::from_secs(30), self.ready(m)).await {
                Ok(Ok(())) => return Ok(()),
                Ok(Err(e)) => format!("{e:#}"),
                Err(_) => "quá thời gian".into(),
            };
            if tokio::time::Instant::now() > deadline {
                let logs = self.host(m)?.logs(&m.container(), 15).await.unwrap_or_default();
                bail!("node {} không sẵn sàng sau 5 phút: {err}\n{logs}", m.ordinal);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Kiểm tra rẻ, chạy đều đặn: container chạy và engine trả lời.
    pub async fn health(&self, m: &Member) -> Result<()> {
        match self.host(m)?.running(&m.container()).await {
            Ok(true) => {}
            Ok(false) => bail!("container không chạy"),
            // Docker API của node lỗi không có nghĩa là engine chết: hỏi thẳng cổng dịch vụ.
            Err(_) => return self.tcp(m).await,
        }
        match self.family() {
            // Công cụ Kafka khởi động JVM mỗi lần gọi, quá đắt để chạy liên tục.
            Family::Streaming => self.tcp(m).await,
            _ => self.ready(m).await,
        }
    }

    /// Độ trễ sao chép tính bằng giây. Lỗi khi replica mất liên kết với primary.
    pub async fn lag(&self, m: &Member) -> Result<f64> {
        match self.family() {
            Family::Postgres => postgres::lag(self, m).await,
            Family::Mysql => mysql::lag(self, m).await,
            Family::Keyvalue => keyvalue::lag(self, m).await,
            _ => Ok(0.0),
        }
    }

    pub async fn disk_bytes(&self, m: &Member) -> Result<i64> {
        let Some(path) = self.spec(m)?.data_path else { return Ok(0) };
        let out = self.sh(m, &format!("du -sk {path} 2>/dev/null | cut -f1"), &[]).await?;
        Ok(out.trim().parse::<i64>()? * 1024)
    }

    /// Chạy một lần sau khi node chính lên: tài khoản hệ thống, database, user.
    pub async fn bootstrap_primary(&self, m: &Member) -> Result<()> {
        match self.family() {
            Family::Postgres => postgres::bootstrap(self, m).await?,
            Family::Mysql => mysql::bootstrap(self, m).await?,
            // User nằm sẵn trong file cấu hình lúc khởi động.
            Family::Keyvalue | Family::Memcached => return Ok(()),
            _ => {}
        }
        for db in &self.databases {
            self.create_database(db).await?;
        }
        for (u, pw) in &self.users {
            self.apply_user(u, pw).await?;
        }
        Ok(())
    }

    pub async fn bootstrap_replica(&self, m: &Member) -> Result<()> {
        match self.family() {
            Family::Mysql => mysql::join(self, m).await,
            // PostgreSQL sao chép trong script khởi động, Redis/Valkey theo cấu hình.
            _ => Ok(()),
        }
    }

    pub async fn promote(&self, m: &Member) -> Result<()> {
        match self.family() {
            Family::Postgres => postgres::promote(self, m).await,
            Family::Mysql => mysql::promote(self, m).await,
            Family::Keyvalue => keyvalue::promote(self, m).await,
            _ => bail!("engine không có vai trò primary"),
        }
    }

    pub async fn create_database(&self, db: &str) -> Result<()> {
        match self.family() {
            Family::Postgres => postgres::create_database(self, db).await,
            Family::Mysql => mysql::create_database(self, db).await,
            _ => bail!("engine không có database"),
        }
    }
    pub async fn drop_database(&self, db: &str) -> Result<()> {
        match self.family() {
            Family::Postgres => postgres::drop_database(self, db).await,
            Family::Mysql => mysql::drop_database(self, db).await,
            _ => bail!("engine không có database"),
        }
    }

    /// Tạo hoặc cập nhật user cho khớp mật khẩu và quyền. Gọi lại nhiều lần vẫn an toàn.
    pub async fn apply_user(&self, u: &DbUser, password: &str) -> Result<()> {
        match self.family() {
            Family::Postgres => postgres::apply_user(self, u, password).await,
            Family::Mysql => mysql::apply_user(self, u, password).await,
            Family::Keyvalue => keyvalue::reload_acl(self).await,
            Family::Search => opensearch::apply_user(self, u, password).await,
            Family::Streaming => kafka::apply_user(self, u, password).await,
            Family::Memcached => Ok(()),
        }
    }
    /// Với Redis/Valkey, `self.users` phải là danh sách sau khi đã bỏ user này.
    pub async fn drop_user(&self, name: &str) -> Result<()> {
        match self.family() {
            Family::Postgres => postgres::drop_user(self, name).await,
            Family::Mysql => mysql::drop_user(self, name).await,
            Family::Keyvalue => keyvalue::reload_acl(self).await,
            Family::Search => opensearch::drop_user(self, name).await,
            Family::Streaming => kafka::drop_user(self, name).await,
            Family::Memcached => bail!("vCAS chỉ có một user"),
        }
    }

    /// Các luồng cần lưu cho một bản sao lưu: (tên object, lệnh in dữ liệu ra stdout).
    pub fn backup_streams(&self) -> Result<Vec<(String, Vec<String>)>> {
        match self.family() {
            Family::Postgres => Ok(postgres::backup(self)),
            Family::Mysql => Ok(mysql::backup(self)),
            Family::Keyvalue => Ok(keyvalue::backup(self)),
            _ => bail!("engine chưa hỗ trợ sao lưu"),
        }
    }
    /// Nạp một object đã được đưa vào `RESTORE_PATH` của container.
    pub async fn restore_object(&self, m: &Member, object: &str) -> Result<()> {
        match self.family() {
            Family::Postgres => postgres::restore(self, m, object).await,
            Family::Mysql => mysql::restore(self, m).await,
            Family::Keyvalue => keyvalue::restore(self, m).await,
            _ => bail!("engine chưa hỗ trợ khôi phục"),
        }
    }
    pub fn uid(&self) -> u64 {
        match self.family() {
            Family::Memcached => 11211,
            Family::Search | Family::Streaming => 1000,
            _ => 999,
        }
    }

    pub async fn insights(&self) -> Result<serde_json::Value> { insights::read(self).await }
    pub async fn advice(&self) -> Result<Vec<(bool, String, &'static str)>> { insights::advice(self).await }
    pub async fn kill_session(&self, id: u64) -> Result<bool> { insights::kill(self, id).await }
    async fn sh_sql_raw(&self, m: &Member, sql: &str) -> Result<String> {
        self.sh(m, &format!(r#"printf '%s' "$VDB_SQL" | {} -N --raw"#, mysql::cli(self)), &[("VDB_SQL", sql)]).await
    }

    pub async fn topics(&self) -> Result<Vec<Topic>> { kafka::topics(self).await }
    pub async fn create_topic(&self, name: &str, partitions: i32, retention_hours: i64) -> Result<()> {
        kafka::create_topic(self, name, partitions, retention_hours).await
    }
    pub async fn delete_topic(&self, name: &str) -> Result<()> { kafka::delete_topic(self, name).await }
}

/// Đặt trong volume dữ liệu vì lớp ghi của container không đủ chỗ cho bản sao lưu lớn.
pub fn restore_path(engine: Engine) -> &'static str {
    match engine.family() {
        Family::Postgres => "/var/lib/postgresql/data/vdb-restore",
        Family::Keyvalue => "/data/vdb-restore",
        // Thư mục bắt đầu bằng '#' hoặc có dấu chấm không bị coi là database.
        _ => "/var/lib/mysql/vdb.restore",
    }
}
