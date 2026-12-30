use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, types::Json};
use uuid::Uuid;
use vdb_core::{Engine, params::Params};

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Node {
    pub id: Uuid,
    pub name: String,
    pub region_id: String,
    pub endpoint: String,
    pub address: String,
    pub vcpu: i32,
    pub ram_mb: i32,
    pub disk_gb: i32,
    pub port_min: i32,
    pub port_max: i32,
    pub volume_quota: bool,
    pub state: String,
    pub healthy: bool,
    pub last_error: Option<String>,
    pub last_seen_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Instance {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    #[sqlx(try_from = "String")]
    pub engine: EngineCol,
    pub version: String,
    pub plan_id: String,
    pub region_id: String,
    pub node_count: i32,
    pub state: String,
    pub state_reason: Option<String>,
    pub params: Json<Params>,
    pub allowed_cidrs: Vec<String>,
    #[serde(skip)]
    pub sys_secret: String,
    pub deletion_protection: bool,
    pub backup_enabled: bool,
    pub backup_hour: i32,
    pub backup_retention_days: i32,
    pub price_vnd: i64,
    pub cycle_months: i32,
    pub period_end: Option<DateTime<Utc>>,
    pub restore_backup_id: Option<Uuid>,
    pub tags: Vec<String>,
    pub pitr_enabled: bool,
    pub pitr_error: Option<String>,
    pub pitr_source: Option<Uuid>,
    pub pitr_time: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(transparent)]
pub struct EngineCol(pub Engine);
impl TryFrom<String> for EngineCol {
    type Error = std::io::Error;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse().map(EngineCol).map_err(std::io::Error::other)
    }
}
impl std::ops::Deref for EngineCol {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        &self.0
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Member {
    pub id: Uuid,
    pub instance_id: Uuid,
    pub ordinal: i32,
    pub role: String,
    pub node_id: Uuid,
    pub state: String,
    pub vcpu: i32,
    pub ram_mb: i32,
    pub storage_gb: i32,
    pub healthy: bool,
    pub failures: i32,
    pub lag_seconds: Option<f64>,
}
impl Member {
    pub fn container(&self) -> String {
        format!("vdb-{}", self.id)
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Endpoint {
    pub id: Uuid,
    pub instance_id: Uuid,
    pub region_id: String,
    pub kind: String,
    pub ordinal: i32,
    pub public_port: i32,
    pub active_connections: i32,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct DbUser {
    pub name: String,
    #[serde(skip)]
    pub secret: String,
    pub is_primary: bool,
    pub access: String,
    pub databases: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Plan {
    pub id: String,
    #[sqlx(try_from = "String")]
    pub engine: EngineCol,
    pub name: String,
    pub flavor: String,
    pub description: String,
    pub vcpu: i32,
    pub ram_mb: i32,
    pub storage_gb: i32,
    pub backup_gb: i32,
    pub price_vnd: i64,
    pub recommended: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Backup {
    pub id: Uuid,
    pub instance_id: Uuid,
    pub project_id: Uuid,
    pub engine: String,
    pub version: String,
    pub kind: String,
    pub state: String,
    #[serde(skip)]
    pub objects: Vec<String>,
    pub databases: Vec<String>,
    pub size_bytes: i64,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Operation {
    pub id: Uuid,
    pub instance_id: Uuid,
    pub kind: String,
    #[serde(skip)]
    pub payload: serde_json::Value,
    pub status: String,
    pub step: String,
    pub error: Option<String>,
    pub attempts: i32,
    pub actor: String,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Invoice {
    pub id: Uuid,
    pub number: i64,
    pub project_id: Uuid,
    pub instance_id: Uuid,
    pub kind: String,
    pub description: String,
    pub subtotal_vnd: i64,
    pub vat_vnd: i64,
    pub total_vnd: i64,
    pub discount_vnd: i64,
    pub status: String,
    pub period_start: DateTime<Utc>,
    pub period_end: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
    pub paid_at: Option<DateTime<Utc>>,
    pub payment_ref: Option<String>,
    pub created_at: DateTime<Utc>,
}
