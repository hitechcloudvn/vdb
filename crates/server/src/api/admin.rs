use super::audit;
use crate::{Shared, auth::{Staff, StaffAdmin}, billing, crypto, docker::Host, error::*, models::*};
use axum::{Json, Router, extract::{Path, State}, http::HeaderMap, routing::{delete, get, post, put}};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vdb_core::{Engine, names};

type Res = ApiResult<Json<Value>>;
type Rows = ApiResult<Json<Vec<Value>>>;
fn ok() -> Res {
    Ok(Json(json!({"ok": true})))
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/overview", get(overview))
        .route("/instances", get(instances))
        .route("/operations", get(operations))
        .route("/nodes", get(nodes).post(create_node))
        .route("/nodes/{id}", put(update_node).delete(delete_node))
        .route("/regions/{id}", put(update_region))
        .route("/regions", get(regions))
        .route("/plans", get(plans))
        .route("/plans/{id}", put(save_plan))
        .route("/versions", get(versions))
        .route("/versions/{engine}/{version}", put(save_version))
        .route("/projects", get(projects))
        .route("/projects/{id}", put(update_project))
        .route("/users", get(users))
        .route("/users/{id}", put(update_user))
        .route("/invoices", get(invoices))
        .route("/invoices/{id}/pay", post(pay))
        .route("/billing/paid", post(billing_webhook))
        .route("/coupons", get(coupons))
        .route("/coupons/{code}", put(save_coupon))
        .route("/announcements", get(super::more::all_announcements).post(super::more::announce))
        .route("/announcements/{id}", delete(super::more::unannounce))
        .route("/audit", get(audit_log))
}

async fn overview(State(app): State<Shared>, _: Staff) -> Res {
    Ok(Json(sqlx::query_scalar(
        "SELECT jsonb_build_object(
          'by_state', (SELECT COALESCE(jsonb_object_agg(state, n), '{}') FROM (SELECT state, count(*) n FROM instances WHERE deleted_at IS NULL GROUP BY 1) x),
          'by_engine', (SELECT COALESCE(jsonb_object_agg(engine, n), '{}') FROM (SELECT engine, count(*) n FROM instances WHERE deleted_at IS NULL GROUP BY 1) x),
          'mrr_vnd', (SELECT COALESCE(sum(price_vnd), 0) FROM instances WHERE state NOT IN ('awaiting_payment','deleted','suspended')),
          'unpaid_vnd', (SELECT COALESCE(sum(total_vnd), 0) FROM invoices WHERE status = 'unpaid'),
          'projects', (SELECT count(*) FROM projects),
          'unhealthy', (SELECT count(DISTINCT instance_id) FROM members m JOIN instances i ON i.id = m.instance_id WHERE i.state = 'running' AND NOT m.healthy),
          'failed_operations', (SELECT count(*) FROM operations WHERE status = 'failed' AND finished_at > now() - interval '24 hours'))").fetch_one(&app.db).await?))
}

async fn instances(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar(
        "SELECT to_jsonb(i) - 'sys_secret' || jsonb_build_object('project_name', p.name,
           'healthy_members', (SELECT count(*) FROM members m WHERE m.instance_id = i.id AND m.healthy),
           'connections', (SELECT COALESCE(sum(active_connections), 0) FROM endpoints e WHERE e.instance_id = i.id))
         FROM instances i JOIN projects p ON p.id = i.project_id WHERE i.deleted_at IS NULL ORDER BY i.created_at DESC LIMIT 2000").fetch_all(&app.db).await?))
}
async fn operations(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar(
        "SELECT to_jsonb(o) - 'payload' - 'worker' || jsonb_build_object('instance_name', i.name, 'engine', i.engine) FROM operations o JOIN instances i ON i.id = o.instance_id ORDER BY o.created_at DESC LIMIT 200").fetch_all(&app.db).await?))
}

async fn nodes(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar(
        "SELECT to_jsonb(n) || jsonb_build_object('members', count(m.id), 'used_vcpu', COALESCE(sum(m.vcpu), 0), 'used_ram_mb', COALESCE(sum(m.ram_mb), 0), 'used_disk_gb', COALESCE(sum(m.storage_gb), 0))
         FROM nodes n LEFT JOIN members m ON m.node_id = n.id GROUP BY n.id ORDER BY n.region_id, n.name").fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
struct NodeBody { name: String, region_id: String, endpoint: String, address: String, vcpu: i32, ram_mb: i32, disk_gb: i32, #[serde(default)] volume_quota: bool, #[serde(default)] state: Option<String> }
impl NodeBody {
    async fn check(&self, app: &crate::App) -> ApiResult<()> {
        // Tên node cũng là tên thư mục chứng thư nên chỉ nhận ký tự an toàn.
        if self.name.is_empty() || self.name.len() > 63 || !self.name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err(bad("Tên node gồm a-z, 0-9 và dấu -"));
        }
        if self.address.parse::<std::net::IpAddr>().is_err() {
            return Err(bad("Địa chỉ phải là IP nội bộ của node"));
        }
        if self.vcpu < 1 || self.ram_mb < 512 || self.disk_gb < 1 {
            return Err(bad("Tài nguyên node không hợp lệ"));
        }
        let n = Node { id: Uuid::nil(), name: self.name.clone(), region_id: self.region_id.clone(), endpoint: self.endpoint.clone(), address: self.address.clone(), vcpu: 0, ram_mb: 0, disk_gb: 0,
            port_min: 0, port_max: 0, volume_quota: false, state: String::new(), healthy: false, last_error: None, last_seen_at: None };
        async { Host::connect(&n, &app.cfg)?.ping().await }.await.map_err(|e| bad(format!("Không kết nối được Docker trên node: {e:#}")))
    }
}
async fn create_node(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Json(b): Json<NodeBody>) -> Res {
    b.check(&app).await?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO nodes (id, name, region_id, endpoint, address, vcpu, ram_mb, disk_gb, volume_quota, healthy, last_seen_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,true,now())")
        .bind(id).bind(&b.name).bind(&b.region_id).bind(&b.endpoint).bind(&b.address).bind(b.vcpu).bind(b.ram_mb).bind(b.disk_gb).bind(b.volume_quota).execute(&app.db).await?;
    audit(&app.db, &a.actor(), "node.create", None, None, json!({"name": b.name})).await?;
    Ok(Json(json!({"id": id})))
}
async fn update_node(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(id): Path<Uuid>, Json(b): Json<NodeBody>) -> Res {
    // Địa chỉ và endpoint gắn với container đang chạy nên không đổi ở đây.
    let r = sqlx::query("UPDATE nodes SET vcpu = $2, ram_mb = $3, disk_gb = $4, volume_quota = $5, state = COALESCE($6, state) WHERE id = $1")
        .bind(id).bind(b.vcpu).bind(b.ram_mb).bind(b.disk_gb).bind(b.volume_quota).bind(&b.state).execute(&app.db).await?;
    if r.rows_affected() == 0 { return Err(ApiError::NotFound("node")); }
    audit(&app.db, &a.actor(), "node.update", None, None, json!({"name": b.name, "state": b.state})).await?;
    ok()
}
async fn delete_node(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(id): Path<Uuid>) -> Res {
    let name: Option<String> = sqlx::query_scalar("DELETE FROM nodes WHERE id = $1 RETURNING name").bind(id).fetch_optional(&app.db).await?;
    audit(&app.db, &a.actor(), "node.delete", None, None, json!({"name": name.ok_or(ApiError::NotFound("node"))?})).await?;
    ok()
}

async fn regions(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar("SELECT to_jsonb(r) FROM regions r ORDER BY id").fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
struct RegionBody { public_host: String, enabled: bool }
async fn update_region(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(id): Path<String>, Json(b): Json<RegionBody>) -> Res {
    // Địa chỉ này đi vào chứng thư TLS và cấu hình Kafka.
    let host = b.public_host.trim();
    if host.is_empty() || host.len() > 253 || !host.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')) {
        return Err(bad("Địa chỉ công khai không hợp lệ"));
    }
    if b.enabled && host.ends_with(".invalid") {
        return Err(bad("Đặt địa chỉ công khai thật trước khi mở vùng"));
    }
    let r = sqlx::query("UPDATE regions SET public_host = $2, enabled = $3 WHERE id = $1").bind(&id).bind(host).bind(b.enabled).execute(&app.db).await?;
    if r.rows_affected() == 0 { return Err(ApiError::NotFound("vùng")); }
    audit(&app.db, &a.actor(), "region.update", None, None, json!({"id": id, "public_host": host, "enabled": b.enabled})).await?;
    ok()
}

async fn plans(State(app): State<Shared>, _: Staff) -> ApiResult<Json<Vec<Plan>>> {
    Ok(Json(sqlx::query_as("SELECT * FROM plans ORDER BY engine, price_vnd").fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
struct PlanBody { engine: Engine, name: String, #[serde(default)] flavor: String, #[serde(default)] description: String, vcpu: i32, ram_mb: i32, storage_gb: i32, backup_gb: i32, price_vnd: i64, #[serde(default)] recommended: bool, enabled: bool }
/// Giá mới chỉ áp dụng cho instance tạo hoặc đổi gói sau này; instance đang chạy giữ giá đã chốt.
async fn save_plan(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(id): Path<String>, Json(b): Json<PlanBody>) -> Res {
    if id.len() > 63 || !id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
        return Err(bad("Mã gói gồm a-z, 0-9 và dấu -"));
    }
    names::label(&b.name).map_err(bad)?;
    let r = sqlx::query("INSERT INTO plans (id, engine, name, flavor, description, vcpu, ram_mb, storage_gb, backup_gb, price_vnd, recommended, enabled) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
                 ON CONFLICT (id) DO UPDATE SET name=$3, flavor=$4, description=$5, vcpu=$6, ram_mb=$7, storage_gb=$8, backup_gb=$9, price_vnd=$10, recommended=$11, enabled=$12 WHERE plans.engine = $2")
        .bind(&id).bind(b.engine.as_str()).bind(&b.name).bind(&b.flavor).bind(&b.description).bind(b.vcpu).bind(b.ram_mb).bind(b.storage_gb).bind(b.backup_gb).bind(b.price_vnd).bind(b.recommended).bind(b.enabled).execute(&app.db).await?;
    if r.rows_affected() == 0 { return Err(bad("Không đổi được engine của gói")); }
    audit(&app.db, &a.actor(), "plan.save", None, None, json!({"id": id, "price_vnd": b.price_vnd, "enabled": b.enabled})).await?;
    ok()
}

async fn versions(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar("SELECT to_jsonb(v) FROM engine_versions v ORDER BY engine, version DESC").fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
struct VersionBody { image: String, enabled: bool, is_default: bool, #[serde(default)] note: String }
async fn save_version(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path((engine, version)): Path<(Engine, String)>, Json(b): Json<VersionBody>) -> Res {
    let image_ok = !b.image.is_empty() && b.image.bytes().all(|c| c.is_ascii_alphanumeric() || b"./:_-@".contains(&c));
    if !image_ok || version.is_empty() || version.len() > 20 || !version.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')) {
        return Err(bad("Image hoặc phiên bản không hợp lệ"));
    }
    if b.is_default && !b.enabled {
        return Err(bad("Phiên bản mặc định phải được bật"));
    }
    let mut tx = app.db.begin().await?;
    if b.is_default {
        sqlx::query("UPDATE engine_versions SET is_default = false WHERE engine = $1").bind(engine.as_str()).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO engine_versions (engine, version, image, enabled, is_default, note) VALUES ($1,$2,$3,$4,$5,$6)
                 ON CONFLICT (engine, version) DO UPDATE SET image=$3, enabled=$4, is_default=$5, note=$6")
        .bind(engine.as_str()).bind(&version).bind(&b.image).bind(b.enabled).bind(b.is_default).bind(&b.note).execute(&mut *tx).await?;
    audit(&mut *tx, &a.actor(), "version.save", None, None, json!({"engine": engine, "version": version, "image": b.image, "enabled": b.enabled})).await?;
    tx.commit().await?;
    ok()
}

async fn projects(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar(
        "SELECT to_jsonb(p) || jsonb_build_object('owners', (SELECT COALESCE(jsonb_agg(u.email), '[]') FROM project_members m JOIN users u ON u.id = m.user_id WHERE m.project_id = p.id AND m.role = 'owner'),
           'instances', (SELECT count(*) FROM instances i WHERE i.project_id = p.id AND i.deleted_at IS NULL),
           'mrr_vnd', (SELECT COALESCE(sum(price_vnd), 0) FROM instances i WHERE i.project_id = p.id AND state NOT IN ('awaiting_payment','deleted','suspended')))
         FROM projects p ORDER BY p.created_at DESC LIMIT 2000").fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
struct ProjectBody { quota_instances: i32, billing_ref: Option<String> }
async fn update_project(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(id): Path<Uuid>, Json(b): Json<ProjectBody>) -> Res {
    if !(0..=1000).contains(&b.quota_instances) { return Err(bad("Hạn mức từ 0 đến 1000")); }
    let r = sqlx::query("UPDATE projects SET quota_instances = $2, billing_ref = $3 WHERE id = $1").bind(id).bind(b.quota_instances).bind(&b.billing_ref).execute(&app.db).await?;
    if r.rows_affected() == 0 { return Err(ApiError::NotFound("project")); }
    audit(&app.db, &a.actor(), "project.update", Some(id), None, json!({"quota_instances": b.quota_instances, "billing_ref": b.billing_ref})).await?;
    ok()
}

async fn users(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar("SELECT to_jsonb(u) - 'subject' FROM users u ORDER BY created_at DESC LIMIT 2000").fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
struct UserBody { disabled: bool }
async fn update_user(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(id): Path<Uuid>, Json(b): Json<UserBody>) -> Res {
    if id == a.user.id { return Err(bad("Không tự khoá tài khoản của mình")); }
    let email: String = sqlx::query_scalar("UPDATE users SET disabled = $2 WHERE id = $1 RETURNING email").bind(id).bind(b.disabled).fetch_optional(&app.db).await?.ok_or(ApiError::NotFound("người dùng"))?;
    audit(&app.db, &a.actor(), if b.disabled { "account.disable" } else { "account.enable" }, None, None, json!({"email": email})).await?;
    ok()
}

async fn invoices(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar("SELECT to_jsonb(v) || jsonb_build_object('project_name', p.name, 'billing_ref', p.billing_ref) FROM invoices v JOIN projects p ON p.id = v.project_id ORDER BY number DESC LIMIT 1000").fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
struct PayBody { reference: String }
async fn pay(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(id): Path<Uuid>, Json(b): Json<PayBody>) -> Res {
    paid(&app, id, &b.reference, &a.actor()).await
}
async fn paid(app: &crate::App, id: Uuid, reference: &str, actor: &str) -> Res {
    if reference.trim().is_empty() || reference.len() > 200 { return Err(bad("Cần mã giao dịch")); }
    let inv = billing::mark_paid(app, id, reference.trim(), actor).await?.ok_or(ApiError::NotFound("hoá đơn"))?;
    if inv.status == "void" { return Err(ApiError::Conflict("Hoá đơn đã huỷ".into())); }
    audit(&app.db, actor, "invoice.pay", Some(inv.project_id), Some(inv.instance_id), json!({"number": inv.number, "reference": reference})).await?;
    ok()
}
#[derive(Deserialize)]
struct WebhookBody { invoice_id: Uuid, reference: String }
/// Hệ thống thu tiền (HostBill, cổng thanh toán) báo đã thu. Xác thực bằng VDB_BILLING_TOKEN.
async fn billing_webhook(State(app): State<Shared>, h: HeaderMap, Json(b): Json<WebhookBody>) -> Res {
    let sent = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).ok_or(ApiError::Unauthorized)?;
    let want = app.cfg.billing_token.as_deref().ok_or(ApiError::Unauthorized)?;
    // So hàm băm để thời gian so sánh không lộ phần khớp của token.
    if crypto::hash(sent) != crypto::hash(want) { return Err(ApiError::Unauthorized); }
    paid(&app, b.invoice_id, &b.reference, "billing").await
}

async fn coupons(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar("SELECT to_jsonb(c) FROM coupons c ORDER BY created_at DESC").fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
struct CouponBody { percent: i32, max_uses: Option<i32>, engine: Option<Engine>, expires_at: Option<chrono::DateTime<chrono::Utc>>, enabled: bool }
async fn save_coupon(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(code): Path<String>, Json(b): Json<CouponBody>) -> Res {
    let code = code.to_uppercase();
    sqlx::query("INSERT INTO coupons (code, percent, max_uses, engine, expires_at, enabled) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (code) DO UPDATE SET percent = $2, max_uses = $3, engine = $4, expires_at = $5, enabled = $6")
        .bind(&code).bind(b.percent).bind(b.max_uses).bind(b.engine.map(Engine::as_str)).bind(b.expires_at).bind(b.enabled).execute(&app.db).await?;
    audit(&app.db, &a.actor(), "coupon.save", None, None, json!({"code": code, "percent": b.percent, "enabled": b.enabled})).await?;
    ok()
}

async fn audit_log(State(app): State<Shared>, _: Staff) -> Rows {
    Ok(Json(sqlx::query_scalar("SELECT to_jsonb(l) || jsonb_build_object('project_name', p.name) FROM audit_log l LEFT JOIN projects p ON p.id = l.project_id ORDER BY l.id DESC LIMIT 500").fetch_all(&app.db).await?))
}
