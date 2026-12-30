use super::audit;
use crate::{Shared, auth::{self, Auth, Role}, crypto, error::*, models::*};
use axum::{Json, extract::{Path, State}};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vdb_core::names;

#[derive(Deserialize)]
pub struct Name { name: String }

pub async fn create(State(app): State<Shared>, a: Auth, Json(b): Json<Name>) -> ApiResult<Json<Value>> {
    a.no_token()?;
    if a.is_staff() {
        return Err(ApiError::Forbidden("Nhân viên không tạo project từ đây".into()));
    }
    names::label(&b.name).map_err(bad)?;
    let mut tx = app.db.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM project_members WHERE user_id = $1 AND role = 'owner'").bind(a.user.id).fetch_one(&mut *tx).await?;
    if n >= 20 {
        return Err(ApiError::Conflict("Mỗi tài khoản sở hữu tối đa 20 project".into()));
    }
    let id = auth::create_project(&mut tx, a.user.id, &b.name).await?;
    audit(&mut *tx, &a.actor(), "project.create", Some(id), None, json!({"name": b.name})).await?;
    tx.commit().await?;
    Ok(Json(json!({"id": id})))
}

pub async fn rename(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>, Json(b): Json<Name>) -> ApiResult<Json<Value>> {
    a.project(&app, pid, Role::Owner).await?;
    names::label(&b.name).map_err(bad)?;
    sqlx::query("UPDATE projects SET name = $2 WHERE id = $1").bind(pid).bind(&b.name).execute(&app.db).await?;
    audit(&app.db, &a.actor(), "project.rename", Some(pid), None, json!({"name": b.name})).await?;
    Ok(Json(json!({"ok": true})))
}

pub async fn members(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Json<Vec<Value>>> {
    a.project(&app, pid, Role::Viewer).await?;
    Ok(Json(sqlx::query_scalar(
        "SELECT jsonb_build_object('email', u.email, 'name', u.name, 'role', m.role, 'pending', false) FROM project_members m JOIN users u ON u.id = m.user_id WHERE m.project_id = $1
         UNION ALL SELECT jsonb_build_object('email', email, 'name', '', 'role', role, 'pending', true) FROM project_invites WHERE project_id = $1").bind(pid).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct Invite { email: String, role: String }
pub async fn invite(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>, Json(b): Json<Invite>) -> ApiResult<Json<Value>> {
    a.no_token()?;
    a.project(&app, pid, Role::Owner).await?;
    let email = b.email.trim().to_lowercase();
    if !email.contains('@') || email.len() > 254 || email.chars().any(char::is_whitespace) {
        return Err(bad("Email không hợp lệ"));
    }
    // Luôn tạo lời mời, không báo email đã có tài khoản hay chưa; lời mời có hiệu lực ở lần đăng nhập kế tiếp.
    let member: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM project_members m JOIN users u ON u.id = m.user_id WHERE m.project_id = $1 AND u.email = $2)").bind(pid).bind(&email).fetch_one(&app.db).await?;
    if member {
        return Err(ApiError::Conflict("Người này đã ở trong project".into()));
    }
    let today: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE actor = $1 AND action = 'member.invite' AND at > now() - interval '1 day'").bind(a.actor()).fetch_one(&app.db).await?;
    if today >= 50 {
        return Err(ApiError::Conflict("Mỗi tài khoản mời tối đa 50 lần một ngày".into()));
    }
    let (name, known): (String, bool) = sqlx::query_as("SELECT name, EXISTS (SELECT 1 FROM project_invites WHERE project_id = $1 AND email = $2) FROM projects WHERE id = $1").bind(pid).bind(&email).fetch_one(&app.db).await?;
    sqlx::query("INSERT INTO project_invites (project_id, email, role) VALUES ($1,$2,$3) ON CONFLICT (project_id, email) DO UPDATE SET role = $3").bind(pid).bind(&email).bind(&b.role).execute(&app.db).await?;
    // Đổi quyền của lời mời đang chờ thì không gửi lại thư.
    if !known {
        crate::mail::queue(&app, &app.db, &email, &format!("Lời mời vào project {name}"), &format!(
            "{} mời bạn tham gia project {name} trên HiTechCloud vDB.\n\nĐăng nhập bằng đúng email này để vào project: {}\n\nNếu không quen người mời, bạn có thể bỏ qua thư này.", a.user.email, app.cfg.public_url)).await?;
    }
    audit(&app.db, &a.actor(), "member.invite", Some(pid), None, json!({"email": email, "role": b.role})).await?;
    Ok(Json(json!({"ok": true})))
}

pub async fn remove_member(State(app): State<Shared>, a: Auth, Path((pid, email)): Path<(Uuid, String)>) -> ApiResult<Json<Value>> {
    a.no_token()?;
    a.project(&app, pid, Role::Owner).await?;
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT 1 FROM projects WHERE id = $1 FOR UPDATE").bind(pid).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM project_invites WHERE project_id = $1 AND email = $2").bind(pid).bind(&email).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM api_tokens t USING users u WHERE u.id = t.user_id AND t.project_id = $1 AND u.email = $2").bind(pid).bind(&email).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM project_members m USING users u WHERE u.id = m.user_id AND m.project_id = $1 AND u.email = $2").bind(pid).bind(&email).execute(&mut *tx).await?;
    let owners: i64 = sqlx::query_scalar("SELECT count(*) FROM project_members WHERE project_id = $1 AND role = 'owner'").bind(pid).fetch_one(&mut *tx).await?;
    if owners == 0 {
        return Err(ApiError::Conflict("Project phải còn ít nhất một chủ sở hữu".into()));
    }
    audit(&mut *tx, &a.actor(), "member.remove", Some(pid), None, json!({"email": email})).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}

pub async fn tokens(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Json<Vec<Value>>> {
    a.project(&app, pid, Role::Operator).await?;
    Ok(Json(sqlx::query_scalar(
        "SELECT jsonb_build_object('id', t.id, 'name', t.name, 'role', t.role, 'prefix', t.prefix, 'owner', u.email, 'created_at', t.created_at, 'expires_at', t.expires_at, 'last_used_at', t.last_used_at)
         FROM api_tokens t JOIN users u ON u.id = t.user_id WHERE t.project_id = $1 ORDER BY t.created_at DESC").bind(pid).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct NewToken { name: String, role: String, days: Option<i32> }
pub async fn create_token(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>, Json(b): Json<NewToken>) -> ApiResult<Json<Value>> {
    a.no_token()?;
    if a.is_staff() {
        return Err(ApiError::Forbidden("Nhân viên không tạo token thay khách".into()));
    }
    a.project(&app, pid, Role::Operator).await?;
    names::label(&b.name).map_err(bad)?;
    if b.days.is_some_and(|d| !(1..=3650).contains(&d)) {
        return Err(bad("Thời hạn từ 1 đến 3650 ngày"));
    }
    let token = format!("vdb_{}", crypto::token());
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO api_tokens (id, project_id, user_id, name, role, prefix, token_hash, expires_at) VALUES ($1,$2,$3,$4,$5,$6,$7, now() + make_interval(days => $8))")
        .bind(id).bind(pid).bind(a.user.id).bind(&b.name).bind(&b.role).bind(&token[..10]).bind(crypto::hash(&token)).bind(b.days).execute(&app.db).await?;
    audit(&app.db, &a.actor(), "token.create", Some(pid), None, json!({"name": b.name, "role": b.role})).await?;
    Ok(Json(json!({"id": id, "token": token})))
}

pub async fn delete_token(State(app): State<Shared>, a: Auth, Path((pid, id)): Path<(Uuid, Uuid)>) -> ApiResult<Json<Value>> {
    a.no_token()?;
    a.project(&app, pid, Role::Operator).await?;
    let r = sqlx::query("DELETE FROM api_tokens WHERE id = $1 AND project_id = $2").bind(id).bind(pid).execute(&app.db).await?;
    if r.rows_affected() == 0 {
        return Err(ApiError::NotFound("token"));
    }
    audit(&app.db, &a.actor(), "token.delete", Some(pid), None, json!({"id": id})).await?;
    Ok(Json(json!({"ok": true})))
}

pub async fn invoices(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Json<Vec<Invoice>>> {
    a.project(&app, pid, Role::Viewer).await?;
    Ok(Json(sqlx::query_as("SELECT * FROM invoices WHERE project_id = $1 ORDER BY number DESC LIMIT 500").bind(pid).fetch_all(&app.db).await?))
}

pub async fn backups(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Json<Vec<Value>>> {
    a.project(&app, pid, Role::Viewer).await?;
    Ok(Json(sqlx::query_scalar(
        "SELECT to_jsonb(b) || jsonb_build_object('instance_name', i.name, 'instance_deleted', i.deleted_at IS NOT NULL)
         FROM backups b JOIN instances i ON i.id = b.instance_id WHERE b.project_id = $1 ORDER BY b.created_at DESC LIMIT 500").bind(pid).fetch_all(&app.db).await?))
}

pub async fn audit_log(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Json<Vec<Value>>> {
    a.project(&app, pid, Role::Viewer).await?;
    Ok(Json(sqlx::query_scalar("SELECT to_jsonb(l) FROM audit_log l WHERE project_id = $1 ORDER BY id DESC LIMIT 200").bind(pid).fetch_all(&app.db).await?))
}
