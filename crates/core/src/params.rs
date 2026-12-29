//! Tham số khách được chỉnh. Chỉ những tham số trong danh mục này mới tới được file cấu hình.
use crate::{Engine, Family};
use serde::Serialize;
use std::collections::BTreeMap;

pub type Params = BTreeMap<String, String>;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Kind {
    Int { min: i64, max: i64 },
    Enum { values: &'static [&'static str] },
}

#[derive(Debug, Clone, Serialize)]
pub struct Param {
    pub name: &'static str,
    #[serde(flatten)]
    pub kind: Kind,
    /// Rỗng nghĩa là hệ thống tự tính theo gói.
    pub default: &'static str,
    pub description: &'static str,
}

const fn int(name: &'static str, min: i64, max: i64, default: &'static str, description: &'static str) -> Param {
    Param { name, kind: Kind::Int { min, max }, default, description }
}
const fn one(name: &'static str, values: &'static [&'static str], default: &'static str, description: &'static str) -> Param {
    Param { name, kind: Kind::Enum { values }, default, description }
}

const ONOFF: &[&str] = &["on", "off"];
const EVICTION: &[&str] = &[
    "noeviction", "allkeys-lru", "allkeys-lfu", "allkeys-random", "volatile-lru", "volatile-lfu",
    "volatile-random", "volatile-ttl",
];

pub fn catalog(engine: Engine) -> Vec<Param> {
    match engine.family() {
        Family::Postgres => vec![
            int("max_connections", 20, 5000, "", "Số kết nối tối đa"),
            int("work_mem", 64, 2_097_152, "4096", "Bộ nhớ mỗi thao tác sắp xếp, KB"),
            int("maintenance_work_mem", 1024, 8_388_608, "65536", "Bộ nhớ cho VACUUM và tạo index, KB"),
            int("statement_timeout", 0, 86_400_000, "0", "Huỷ câu lệnh chạy quá lâu, ms; 0 là tắt"),
            int("idle_in_transaction_session_timeout", 0, 86_400_000, "0", "Ngắt giao dịch bỏ quên, ms; 0 là tắt"),
            int("log_min_duration_statement", -1, 3_600_000, "1000", "Ghi log câu lệnh chậm hơn ngưỡng, ms"),
            one("autovacuum", ONOFF, "on", "Tự động dọn bản ghi chết"),
        ],
        Family::Mysql => vec![
            int("max_connections", 20, 10_000, "", "Số kết nối tối đa"),
            int("max_allowed_packet", 1_048_576, 1_073_741_824, "67108864", "Kích thước gói tối đa, byte"),
            int("wait_timeout", 30, 86_400, "28800", "Ngắt kết nối nhàn rỗi, giây"),
            int("long_query_time", 0, 3600, "2", "Ngưỡng truy vấn chậm, giây"),
            one("slow_query_log", ONOFF, "on", "Ghi log truy vấn chậm"),
            one("innodb_flush_log_at_trx_commit", &["0", "1", "2"], "1", "1 là an toàn nhất khi mất điện"),
        ],
        Family::Keyvalue => vec![
            one("maxmemory-policy", EVICTION, "noeviction", "Cách xử lý khi đầy bộ nhớ"),
            one("appendonly", &["yes", "no"], "yes", "Ghi AOF để giữ dữ liệu khi khởi động lại"),
            int("timeout", 0, 86_400, "0", "Ngắt kết nối nhàn rỗi, giây; 0 là tắt"),
            int("maxclients", 100, 60_000, "10000", "Số kết nối tối đa"),
        ],
        Family::Memcached => vec![
            int("max_connections", 64, 60_000, "4096", "Số kết nối tối đa"),
            int("max_item_size_mb", 1, 128, "1", "Kích thước một mục tối đa, MB"),
        ],
        Family::Search => vec![
            int("search_max_buckets", 1000, 1_000_000, "65535", "Số bucket tối đa của một aggregation"),
            int("indices_memory_percent", 5, 40, "10", "Phần heap dành cho ghi index, %"),
        ],
        Family::Streaming => vec![
            int("log_retention_hours", 1, 2160, "168", "Thời gian giữ dữ liệu mặc định, giờ"),
            int("num_partitions", 1, 2048, "3", "Số partition mặc định của topic mới"),
            int("message_max_bytes", 1024, 104_857_600, "1048588", "Kích thước bản ghi tối đa, byte"),
            one("auto_create_topics_enable", &["true", "false"], "false", "Tự tạo topic khi producer gửi tới"),
        ],
    }
}

pub fn validate(engine: Engine, params: &Params) -> Result<(), String> {
    let defs = catalog(engine);
    for (k, v) in params {
        let def = defs
            .iter()
            .find(|p| p.name == k)
            .ok_or_else(|| format!("Tham số \"{k}\" không được hỗ trợ cho {engine}"))?;
        match &def.kind {
            // Chỉ nhận dạng chuẩn ("5", không phải "+5" hay "05") vì chuỗi được ghi nguyên vào cấu hình.
            Kind::Int { min, max } => match v.parse::<i64>() {
                Ok(n) if n.to_string() == *v && (*min..=*max).contains(&n) => {}
                _ => return Err(format!("{k} phải là số nguyên từ {min} đến {max}")),
            },
            Kind::Enum { values } if !values.contains(&v.as_str()) => {
                return Err(format!("{k} phải là một trong: {}", values.join(", ")));
            }
            Kind::Enum { .. } => {}
        }
    }
    Ok(())
}

/// Giá trị hiệu lực; `None` khi hệ thống phải tự tính.
pub fn effective(engine: Engine, params: &Params, name: &str) -> Option<String> {
    if let Some(v) = params.get(name) {
        return Some(v.clone());
    }
    catalog(engine).iter().find(|p| p.name == name && !p.default.is_empty()).map(|p| p.default.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates() {
        let p = |k: &str, v: &str| Params::from([(k.to_string(), v.to_string())]);
        assert!(validate(Engine::Postgresql, &p("work_mem", "8192")).is_ok());
        for v in ["1", "+8192", "8192\nssl=off", "abc"] {
            assert!(validate(Engine::Postgresql, &p("work_mem", v)).is_err(), "{v}");
        }
        assert!(validate(Engine::Postgresql, &p("archive_command", "id")).is_err());
        assert!(validate(Engine::Redis, &p("maxmemory-policy", "allkeys-lru")).is_ok());
        assert!(validate(Engine::Redis, &p("maxmemory-policy", "x")).is_err());
    }
    #[test]
    fn defaults_are_valid() {
        for e in Engine::ALL {
            let all: Params = catalog(e).iter().filter(|p| !p.default.is_empty())
                .map(|p| (p.name.into(), p.default.into())).collect();
            validate(e, &all).unwrap();
        }
    }
}
