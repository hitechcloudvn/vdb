use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Vcas,
    Mariadb,
    Postgresql,
    Mysql,
    Opensearch,
    Kafka,
    Redis,
    Valkey,
}

/// Các engine cùng họ dùng chung cách cấu hình và vận hành.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Memcached,
    Postgres,
    Mysql,
    Keyvalue,
    Search,
    Streaming,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineInfo {
    pub id: Engine,
    pub name: &'static str,
    pub family: Family,
    pub description: &'static str,
    pub port: u16,
    /// Số node hợp lệ khi khởi tạo.
    pub node_counts: &'static [i32],
    /// Có một primary và nhiều read replica (thêm bớt, promote được).
    pub replication: bool,
    pub databases: bool,
    pub users: bool,
    pub topics: bool,
    /// Bản mới đọc được thẳng thư mục dữ liệu của bản cũ.
    pub upgrade_in_place: bool,
    pub backups: bool,
    /// Các mức quyền gán được cho user; mức đầu là toàn quyền trên dữ liệu.
    pub access: &'static [&'static str],
    /// User tạo sẵn cùng instance.
    pub default_user: &'static str,
    /// Tên cơ sở dữ liệu tạo sẵn.
    pub default_database: Option<&'static str>,
}

impl Engine {
    pub const ALL: [Engine; 8] = [
        Engine::Vcas,
        Engine::Mariadb,
        Engine::Postgresql,
        Engine::Mysql,
        Engine::Opensearch,
        Engine::Kafka,
        Engine::Redis,
        Engine::Valkey,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Vcas => "vcas",
            Engine::Mariadb => "mariadb",
            Engine::Postgresql => "postgresql",
            Engine::Mysql => "mysql",
            Engine::Opensearch => "opensearch",
            Engine::Kafka => "kafka",
            Engine::Redis => "redis",
            Engine::Valkey => "valkey",
        }
    }

    pub fn family(self) -> Family {
        match self {
            Engine::Vcas => Family::Memcached,
            Engine::Postgresql => Family::Postgres,
            Engine::Mariadb | Engine::Mysql => Family::Mysql,
            Engine::Redis | Engine::Valkey => Family::Keyvalue,
            Engine::Opensearch => Family::Search,
            Engine::Kafka => Family::Streaming,
        }
    }

    pub fn info(self) -> EngineInfo {
        let family = self.family();
        let sql = matches!(family, Family::Postgres | Family::Mysql);
        let kv = family == Family::Keyvalue;
        EngineInfo {
            id: self,
            name: match self {
                Engine::Vcas => "HiTechCloud Caching Service (vCAS)",
                Engine::Mariadb => "HiTechCloud vDB MariaDB",
                Engine::Postgresql => "HiTechCloud vDB PostgreSQL",
                Engine::Mysql => "HiTechCloud vDB MySQL",
                Engine::Opensearch => "HiTechCloud vDB OpenSearch",
                Engine::Kafka => "HiTechCloud vDB Kafka",
                Engine::Redis => "HiTechCloud vDB Redis",
                Engine::Valkey => "HiTechCloud vDB Valkey",
            },
            family,
            description: match self {
                Engine::Vcas => "Bộ nhớ đệm Memcached cho website, API và session",
                Engine::Mariadb => "Cơ sở dữ liệu quan hệ cho web, CMS và thương mại điện tử",
                Engine::Postgresql => "Cơ sở dữ liệu quan hệ, có sẵn pgvector cho AI",
                Engine::Mysql => "Cơ sở dữ liệu quan hệ phổ biến cho ứng dụng web",
                Engine::Opensearch => "Tìm kiếm toàn văn, phân tích log và vector",
                Engine::Kafka => "Truyền dữ liệu sự kiện theo thời gian thực",
                Engine::Redis => "Kho dữ liệu trong bộ nhớ cho cache, session, hàng đợi",
                Engine::Valkey => "Kho dữ liệu trong bộ nhớ, tương thích Redis, giấy phép BSD",
            },
            port: match self {
                Engine::Vcas => 11211,
                Engine::Postgresql => 5432,
                Engine::Mariadb | Engine::Mysql => 3306,
                Engine::Redis | Engine::Valkey => 6379,
                Engine::Opensearch => 9200,
                Engine::Kafka => 9092,
            },
            node_counts: match family {
                Family::Memcached => &[1],
                Family::Postgres | Family::Mysql | Family::Keyvalue => &[1, 2, 3, 4, 5, 6],
                Family::Search => &[1, 3, 5, 7, 9],
                Family::Streaming => &[1, 3, 5],
            },
            replication: sql || kv,
            databases: sql,
            users: family != Family::Memcached,
            topics: family == Family::Streaming,
            upgrade_in_place: !matches!(family, Family::Postgres | Family::Mysql),
            backups: sql || kv,
            access: match family {
                Family::Memcached => &["admin"],
                Family::Streaming => &["admin", "readwrite", "writeonly", "readonly"],
                _ => &["admin", "readwrite", "readonly"],
            },
            // Client Redis chỉ gửi mật khẩu sẽ đăng nhập bằng user "default".
            default_user: if kv { "default" } else { "vdbadmin" },
            default_database: sql.then_some("defaultdb"),
        }
    }
}

impl fmt::Display for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Engine {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Engine::ALL
            .into_iter()
            .find(|e| e.as_str() == s)
            .ok_or_else(|| format!("engine không hợp lệ: {s}"))
    }
}
