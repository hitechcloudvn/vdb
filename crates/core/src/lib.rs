//! Miền nghiệp vụ dùng chung giữa server và CLI: engine, tham số, trạng thái, kiểm tra đầu vào.
pub mod engine;
pub mod names;
pub mod params;

pub use engine::{Engine, Family};

/// Vòng đời của một instance.
pub mod state {
    pub const AWAITING_PAYMENT: &str = "awaiting_payment";
    pub const PROVISIONING: &str = "provisioning";
    pub const RUNNING: &str = "running";
    pub const UPDATING: &str = "updating";
    pub const STOPPED: &str = "stopped";
    pub const SUSPENDED: &str = "suspended";
    pub const DELETING: &str = "deleting";
    pub const DELETED: &str = "deleted";
    pub const ERROR: &str = "error";
}
