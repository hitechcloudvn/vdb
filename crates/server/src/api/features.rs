//! Cảnh báo, số liệu Prometheus, phiên đang chạy, bảng lệnh, tải bản sao lưu.
use super::{A, audit, instances::{find, must_run}};
use crate::{Shared, alerts, auth::{Auth, Role}, console, crypto, error::*, models::*, ops, placement};
use axum::{Json, body::Body, extract::{Path, State}, http::header, response::{IntoResponse, Response}};
use object_store::ObjectStoreExt;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vdb_core::{Family, names};

type Res = ApiResult<Json<Value>>;
fn ok() -> Res { Ok(Json(json!({"ok": true}))) }

pub async fn alerts(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> Res {
    a.project(&app, pid, Role::Viewer).await?;
    Ok(Json(sqlx::query_scalar("SELECT jsonb_build_object(
        'channels', (SELECT COALESCE(jsonb_agg(to_jsonb(c) - 'target' ORDER BY c.created_at), '[]') FROM alert_channels c WHERE project_id = $1),
        'rules', (SELECT COALESCE(jsonb_agg(to_jsonb(r) || jsonb_build_object('instance_name', i.name) ORDER BY r.created_at), '[]') FROM alert_rules r LEFT JOIN instances i ON i.id = r.instance_id WHERE r.project_id = $1 AND i.deleted_at IS NULL),
        'alerts', (SELECT COALESCE(jsonb_agg(x ORDER BY opened_at DESC), '[]') FROM (SELECT a.*, r.metric, r.threshold, i.name AS instance_name FROM alerts a JOIN alert_rules r ON r.id = a.rule_id JOIN instances i ON i.id = a.instance_id WHERE r.project_id = $1 ORDER BY a.opened_at DESC LIMIT 100) x))")
        .bind(pid).fetch_one(&app.db).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewChannel { name: String, kind: String, url: Option<String>, token: Option<String>, chat_id: Option<String>, email: Option<String> }
pub async fn create_channel(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>, Json(b): Json<NewChannel>) -> Res {
    a.project(&app, pid, Role::Operator).await?;
    names::label(&b.name).map_err(bad)?;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM alert_channels WHERE project_id = $1").bind(pid).fetch_one(&app.db).await?;
    if n >= 20 { return Err(ApiError::Conflict("Tối đa 20 kênh nhận mỗi project".into())); }
    let secret = crypto::token();
    let target = match b.kind.as_str() {
        "webhook" => {
            let u = alerts::check_url(&app, b.url.as_deref().unwrap_or("").trim())?;
            json!({"url": u.as_str(), "secret": secret})
        }
        "telegram" => {
            let (t, c) = (b.token.unwrap_or_default(), b.chat_id.unwrap_or_default());
            // Token nằm trong đường dẫn khi gọi Telegram nên chỉ nhận đúng dạng của nó.
            if t.len() > 100 || !t.contains(':') || !t.bytes().all(|c| c.is_ascii_alphanumeric() || b":_-".contains(&c)) || c.is_empty() || c.len() > 64 {
                return Err(bad("Token bot hoặc chat ID không hợp lệ"));
            }
            json!({"token": t, "chat_id": c})
        }
        "email" => {
            if app.smtp.is_none() { return Err(bad("Hệ thống chưa bật gửi email")); }
            // Chỉ gửi cho thành viên, để không dùng cảnh báo làm công cụ gửi thư rác.
            let email = b.email.unwrap_or_default().trim().to_lowercase();
            let member: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM project_members m JOIN users u ON u.id = m.user_id WHERE m.project_id = $1 AND lower(u.email) = $2)").bind(pid).bind(&email).fetch_one(&app.db).await?;
            if !member { return Err(bad("Chỉ gửi được tới email của thành viên trong project")); }
            json!({"email": email})
        }
        _ => return Err(bad("Loại kênh phải là webhook, telegram hoặc email")),
    };
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO alert_channels (id, project_id, kind, name, target) VALUES ($1,$2,$3,$4,$5)").bind(id).bind(pid).bind(&b.kind).bind(&b.name).bind(app.vault.seal(&target.to_string())).execute(&app.db).await?;
    audit(&app.db, &a.actor(), "alert_channel.create", Some(pid), None, json!({"name": b.name, "kind": b.kind})).await?;
    Ok(Json(json!({"id": id, "secret": (b.kind == "webhook").then_some(secret)})))
}
pub async fn delete_channel(State(app): State<Shared>, a: Auth, Path((pid, id)): Path<(Uuid, Uuid)>) -> Res {
    a.project(&app, pid, Role::Operator).await?;
    let r = sqlx::query("DELETE FROM alert_channels WHERE id = $1 AND project_id = $2").bind(id).bind(pid).execute(&app.db).await?;
    if r.rows_affected() == 0 { return Err(ApiError::NotFound("kênh nhận")); }
    audit(&app.db, &a.actor(), "alert_channel.delete", Some(pid), None, json!({"id": id})).await?;
    ok()
}
pub async fn test_channel(State(app): State<Shared>, a: Auth, Path((pid, id)): Path<(Uuid, Uuid)>) -> Res {
    a.project(&app, pid, Role::Operator).await?;
    let (kind, target): (String, String) = sqlx::query_as("SELECT kind, target FROM alert_channels WHERE id = $1 AND project_id = $2").bind(id).bind(pid).fetch_optional(&app.db).await?.ok_or(ApiError::NotFound("kênh nhận"))?;
    let t: Value = serde_json::from_str(&app.vault.open(&target)?).map_err(anyhow::Error::from)?;
    alerts::send(&app, &kind, &t, &json!({"event": "test", "text": "Tin thử, kênh nhận cảnh báo đã hoạt động", "project_id": pid, "at": chrono::Utc::now()})).await.map_err(|e| bad(format!("Gửi thử thất bại: {e:#}")))?;
    ok()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRule { instance_id: Option<Uuid>, metric: String, #[serde(default)] threshold: f64, #[serde(default = "five")] for_minutes: i32 }
fn five() -> i32 { 5 }
pub async fn create_rule(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>, Json(b): Json<NewRule>) -> Res {
    a.project(&app, pid, Role::Operator).await?;
    if let Some(i) = b.instance_id {
        let mine: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM instances WHERE id = $1 AND project_id = $2 AND deleted_at IS NULL)").bind(i).bind(pid).fetch_one(&app.db).await?;
        if !mine { return Err(ApiError::NotFound("instance")); }
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM alert_rules WHERE project_id = $1").bind(pid).fetch_one(&app.db).await?;
    if n >= 100 { return Err(ApiError::Conflict("Tối đa 100 quy tắc mỗi project".into())); }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO alert_rules (id, project_id, instance_id, metric, threshold, for_minutes) VALUES ($1,$2,$3,$4,$5,$6)").bind(id).bind(pid).bind(b.instance_id).bind(&b.metric).bind(b.threshold).bind(b.for_minutes).execute(&app.db).await?;
    audit(&app.db, &a.actor(), "alert_rule.create", Some(pid), b.instance_id, json!({"metric": b.metric, "threshold": b.threshold})).await?;
    Ok(Json(json!({"id": id})))
}
pub async fn delete_rule(State(app): State<Shared>, a: Auth, Path((pid, id)): Path<(Uuid, Uuid)>) -> Res {
    a.project(&app, pid, Role::Operator).await?;
    let r = sqlx::query("DELETE FROM alert_rules WHERE id = $1 AND project_id = $2").bind(id).bind(pid).execute(&app.db).await?;
    if r.rows_affected() == 0 { return Err(ApiError::NotFound("quy tắc")); }
    audit(&app.db, &a.actor(), "alert_rule.delete", Some(pid), None, json!({"id": id})).await?;
    ok()
}

pub async fn prometheus(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Response> {
    a.project(&app, pid, Role::Viewer).await?;
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], alerts::prometheus(&app, pid).await?).into_response())
}

/// Nội dung truy vấn có thể chứa dữ liệu của khách nên cần quyền thao tác, và nhân viên không xem được.
async fn data_access(app: &A, a: &Auth, id: Uuid) -> ApiResult<Instance> {
    if a.is_staff() { return Err(ApiError::Forbidden("Nhân viên không xem được dữ liệu của khách".into())); }
    let i = find(app, a, id, Role::Operator).await?;
    must_run(&i)?;
    Ok(i)
}
pub async fn insights(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>) -> Res {
    let i = data_access(&app, &a, id).await?;
    if i.engine.family() == Family::Memcached { return Err(bad("vCAS không có thông tin phiên")); }
    Ok(Json(placement::load(&app, id).await?.insights().await?))
}
pub async fn kill_session(State(app): State<Shared>, a: Auth, Path((id, sid)): Path<(Uuid, u64)>) -> Res {
    let i = data_access(&app, &a, id).await?;
    if !placement::load(&app, id).await?.kill_session(sid).await? { return Err(ApiError::NotFound("phiên")); }
    audit(&app.db, &a.actor(), "session.kill", Some(i.project_id), Some(id), json!({"session": sid})).await?;
    ok()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query { query: String, user: Option<String>, database: Option<String> }
pub async fn query(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<Query>) -> Res {
    let i = data_access(&app, &a, id).await?;
    if b.query.trim().is_empty() || b.query.len() > 100_000 { return Err(bad("Câu lệnh dài từ 1 đến 100.000 byte")); }
    let c = placement::load(&app, id).await?;
    let user = match b.user { Some(u) => u, None => c.users.iter().find(|(u, _)| u.is_primary).map(|(u, _)| u.name.clone()).ok_or(ApiError::NotFound("user"))? };
    let db = b.database.or_else(|| c.databases.first().cloned()).unwrap_or_default();
    if i.engine.info().databases && !c.databases.contains(&db) { return Err(ApiError::NotFound("database")); }
    // Ghi trước khi chạy và không ghi nội dung: câu lệnh có thể chứa dữ liệu cá nhân.
    audit(&app.db, &a.actor(), "console.query", Some(i.project_id), Some(id), json!({"user": user, "database": db, "bytes": b.query.len()})).await?;
    let t = std::time::Instant::now();
    let mut v = console::run(&c, &user, &db, &b.query).await?;
    v["ms"] = json!(t.elapsed().as_millis() as u64);
    Ok(Json(v))
}

pub async fn download(State(app): State<Shared>, a: Auth, Path((id, object)): Path<(Uuid, String)>) -> ApiResult<Response> {
    let b: Backup = sqlx::query_as("SELECT * FROM backups WHERE id = $1 AND state = 'completed'").bind(id).fetch_optional(&app.db).await?.ok_or(ApiError::NotFound("bản sao lưu"))?;
    if a.is_staff() { return Err(ApiError::Forbidden("Nhân viên không tải được dữ liệu của khách".into())); }
    a.project(&app, b.project_id, Role::Operator).await?;
    if !b.objects.contains(&object) { return Err(ApiError::NotFound("file")); }
    let got = app.store.get(&ops::backup_path(&app, b.id, &object)).await.map_err(anyhow::Error::from)?;
    audit(&app.db, &a.actor(), "backup.download", Some(b.project_id), Some(b.instance_id), json!({"backup": id, "file": object})).await?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream".to_string()), (header::CONTENT_LENGTH, got.meta.size.to_string()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}-{}-{object}\"", b.engine, b.created_at.format("%Y%m%d-%H%M")))], Body::from_stream(got.into_stream())).into_response())
}
