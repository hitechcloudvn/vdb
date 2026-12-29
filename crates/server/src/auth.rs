//! Đăng nhập qua HiTechCloud ID (OIDC + PKCE), phiên bằng cookie, API token cho CLI và tự động hoá.
use crate::{App, Shared, config::OidcClient, crypto, error::*};
use anyhow::{Context, anyhow};
use axum::{
    Json,
    extract::{FromRequestParts, Query, State},
    http::{HeaderMap, HeaderValue, Method, header, request::Parts},
    response::{IntoResponse, Redirect, Response},
};
use cookie::{Cookie, SameSite};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct User {
    pub id: Uuid,
    pub realm: String,
    pub email: String,
    pub name: String,
    pub staff_role: Option<String>,
    pub disabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Viewer,
    Operator,
    Owner,
}
impl Role {
    fn parse(s: &str) -> Self {
        match s { "owner" => Self::Owner, "operator" => Self::Operator, _ => Self::Viewer }
    }
}

pub struct Auth {
    pub user: User,
    /// API token chỉ có quyền trong đúng một project.
    token: Option<(Uuid, Role)>,
}

impl Auth {
    pub fn actor(&self) -> String {
        match self.token {
            Some(_) => format!("{} (token)", self.user.email),
            None => self.user.email.clone(),
        }
    }
    pub fn is_staff(&self) -> bool {
        self.user.realm == "staff"
    }
    pub fn no_token(&self) -> ApiResult<()> {
        if self.token.is_some() { Err(ApiError::Forbidden("API token không được dùng cho thao tác này".into())) } else { Ok(()) }
    }

    /// Vai trò trong project. Người ngoài nhận 404 để không lộ project tồn tại hay không.
    pub async fn project(&self, app: &App, project: Uuid, need: Role) -> ApiResult<Role> {
        let role = if self.is_staff() {
            if self.user.staff_role.as_deref() == Some("admin") { Role::Owner } else { Role::Viewer }
        } else {
            let r: Option<String> = sqlx::query_scalar("SELECT role FROM project_members WHERE project_id = $1 AND user_id = $2").bind(project).bind(self.user.id).fetch_optional(&app.db).await?;
            let r = Role::parse(&r.ok_or(ApiError::NotFound("project"))?);
            match self.token {
                Some((p, _)) if p != project => return Err(ApiError::NotFound("project")),
                Some((_, t)) => r.min(t),
                None => r,
            }
        };
        if role < need { Err(ApiError::Forbidden("Vai trò của bạn không đủ quyền".into())) } else { Ok(role) }
    }
    pub fn token_project(&self) -> Option<Uuid> {
        self.token.map(|t| t.0)
    }
}

/// Nhân viên; `StaffAdmin` cho thao tác ghi.
pub struct Staff(pub Auth);
pub struct StaffAdmin(pub Auth);

fn cookie_name(staff: bool) -> &'static str {
    if staff { "vdb_staff" } else { "vdb_session" }
}
fn read_cookie(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(Cookie::split_parse).flatten()
        .find(|c| c.name() == name).map(|c| c.value().to_string())
}

impl FromRequestParts<Shared> for Auth {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, app: &Shared) -> ApiResult<Self> {
        if let Some(h) = p.headers.get(header::AUTHORIZATION) {
            let t = h.to_str().ok().and_then(|h| h.strip_prefix("Bearer ")).ok_or(ApiError::Unauthorized)?;
            if !t.starts_with("vdb_") {
                // Phiên của ứng dụng cài trên máy; chỉ có cho khách, không bao giờ cho nhân viên.
                return Ok(Self { user: session_user(app, t, "client").await?, token: None });
            }
            let row: Option<(Uuid, Uuid, String)> = sqlx::query_as(
                "UPDATE api_tokens SET last_used_at = now() WHERE token_hash = $1 AND (expires_at IS NULL OR expires_at > now()) RETURNING user_id, project_id, role")
                .bind(crypto::hash(t)).fetch_optional(&app.db).await?;
            let (uid, project, role) = row.ok_or(ApiError::Unauthorized)?;
            let user: User = sqlx::query_as("SELECT * FROM users WHERE id = $1 AND NOT disabled").bind(uid).fetch_optional(&app.db).await?.ok_or(ApiError::Unauthorized)?;
            return Ok(Self { user, token: Some((project, Role::parse(&role))) });
        }
        // Header tuỳ biến buộc trình duyệt gửi preflight, nên trang khác không giả được yêu cầu ghi.
        let realm = p.headers.get("x-vdb-realm").and_then(|v| v.to_str().ok());
        if realm.is_none() && !matches!(p.method, Method::GET | Method::HEAD) {
            return Err(ApiError::Forbidden("Thiếu header X-VDB-Realm".into()));
        }
        let staff = realm == Some("staff");
        let token = read_cookie(&p.headers, cookie_name(staff)).ok_or(ApiError::Unauthorized)?;
        Ok(Self { user: session_user(app, &token, if staff { "staff" } else { "client" }).await?, token: None })
    }
}

async fn session_user(app: &App, token: &str, realm: &str) -> ApiResult<User> {
    sqlx::query_as("SELECT u.* FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = $1 AND s.expires_at > now() AND NOT u.disabled AND u.realm = $2")
        .bind(crypto::hash(token)).bind(realm).fetch_optional(&app.db).await?.ok_or(ApiError::Unauthorized)
}

async fn new_session(db: impl sqlx::PgExecutor<'_>, user: Uuid, hours: i32) -> sqlx::Result<String> {
    let token = crypto::token();
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1,$2,now() + make_interval(hours => $3))").bind(crypto::hash(&token)).bind(user).bind(hours).execute(db).await?;
    Ok(token)
}
impl FromRequestParts<Shared> for Staff {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, app: &Shared) -> ApiResult<Self> {
        let a = Auth::from_request_parts(p, app).await?;
        if a.is_staff() && a.user.staff_role.is_some() { Ok(Self(a)) } else { Err(ApiError::Forbidden("Chỉ dành cho nhân viên".into())) }
    }
}
impl FromRequestParts<Shared> for StaffAdmin {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, app: &Shared) -> ApiResult<Self> {
        let Staff(a) = Staff::from_request_parts(p, app).await?;
        if a.user.staff_role.as_deref() == Some("admin") { Ok(Self(a)) } else { Err(ApiError::Forbidden("Tài khoản chỉ có quyền xem".into())) }
    }
}

fn set_cookie(app: &App, name: &str, value: String, minutes: i64) -> HeaderValue {
    Cookie::build((name.to_string(), value)).path("/").http_only(true).same_site(SameSite::Lax)
        .secure(app.cfg.public_url.starts_with("https://")).max_age(cookie::time::Duration::minutes(minutes))
        .build().to_string().parse().expect("cookie chỉ gồm ký tự ASCII")
}

struct Identity<'a> {
    subject: &'a str,
    email: &'a str,
    email_verified: bool,
    name: &'a str,
    staff_role: Option<&'a str>,
}

/// Ghi nhận người dùng, nhận lời mời, tạo project đầu tiên.
async fn sign_in(app: &App, staff: bool, who: Identity<'_>) -> ApiResult<Uuid> {
    let mut tx = app.db.begin().await?;
    let user: User = sqlx::query_as(
        "INSERT INTO users (id, realm, subject, email, name, staff_role, last_login_at) VALUES ($1,$2,$3,$4,$5,$6,now())
         ON CONFLICT (realm, subject) DO UPDATE SET email = $4, name = $5, staff_role = $6, last_login_at = now() RETURNING *")
        .bind(Uuid::now_v7()).bind(if staff { "staff" } else { "client" }).bind(who.subject).bind(who.email.to_lowercase()).bind(who.name).bind(who.staff_role)
        .fetch_one(&mut *tx).await?;
    if user.disabled {
        return Err(ApiError::Forbidden("Tài khoản đã bị khoá".into()));
    }
    if !staff {
        // Chỉ email đã xác minh mới nhận được lời mời, tránh chiếm quyền bằng email khai khống.
        if who.email_verified {
            sqlx::query("WITH inv AS (DELETE FROM project_invites WHERE email = $1 RETURNING project_id, role)
                         INSERT INTO project_members (project_id, user_id, role) SELECT project_id, $2, role FROM inv ON CONFLICT DO NOTHING")
                .bind(&user.email).bind(user.id).execute(&mut *tx).await?;
        }
        let any: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM project_members WHERE user_id = $1)").bind(user.id).fetch_one(&mut *tx).await?;
        if !any {
            create_project(&mut tx, user.id, "Mặc định").await?;
        }
    }
    tx.commit().await?;
    Ok(user.id)
}
async fn session_cookie(app: &App, staff: bool, user: Uuid) -> ApiResult<HeaderValue> {
    Ok(set_cookie(app, cookie_name(staff), new_session(&app.db, user, 12).await?, 12 * 60))
}

const APP_SCHEME: &str = "vn.hitechcloud.vdb";
const APP_SESSION_HOURS: i32 = 7 * 24;

#[derive(Deserialize)]
pub struct AppToken { code: String, verifier: String }
/// Ứng dụng đổi mã một lần lấy phiên. Mã đi qua deep link nên ứng dụng khác có thể nghe trộm;
/// `verifier` bảo đảm chỉ ứng dụng đã bắt đầu đăng nhập mới đổi được.
pub async fn app_token(State(app): State<Shared>, Json(b): Json<AppToken>) -> ApiResult<Json<Value>> {
    let row: Option<(Uuid, String)> = sqlx::query_as("DELETE FROM app_codes WHERE code_hash = $1 AND expires_at > now() RETURNING user_id, challenge").bind(crypto::hash(&b.code)).fetch_optional(&app.db).await?;
    let (user, _) = row.filter(|(_, c)| *c == crypto::pkce_challenge(&b.verifier)).ok_or_else(|| bad("Mã đăng nhập đã hết hạn, hãy đăng nhập lại"))?;
    Ok(Json(json!({"token": new_session(&app.db, user, APP_SESSION_HOURS).await?})))
}

pub async fn create_project(tx: &mut sqlx::PgConnection, owner: Uuid, name: &str) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO projects (id, name) VALUES ($1,$2)").bind(id).bind(name).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO project_members (project_id, user_id, role) VALUES ($1,$2,'owner')").bind(id).bind(owner).execute(tx).await?;
    Ok(id)
}

pub async fn methods(State(app): State<Shared>) -> Json<Value> {
    Json(json!({"oidc": app.cfg.oidc.is_some(), "dev": app.cfg.dev_login}))
}

#[derive(Deserialize)]
pub struct DevLogin { email: String, realm: String, #[serde(default)] app: bool }
pub async fn dev_login(State(app): State<Shared>, Json(b): Json<DevLogin>) -> ApiResult<Response> {
    if !app.cfg.dev_login {
        return Err(ApiError::NotFound("đường dẫn"));
    }
    let email = b.email.trim();
    if !email.contains('@') {
        return Err(bad("Email không hợp lệ"));
    }
    let staff = b.realm == "staff";
    let user = sign_in(&app, staff, Identity { subject: &format!("dev:{}", email.to_lowercase()), email, email_verified: true, name: email.split('@').next().unwrap_or(""), staff_role: staff.then_some("admin") }).await?;
    if b.app && !staff {
        return Ok(Json(json!({"token": new_session(&app.db, user, APP_SESSION_HOURS).await?})).into_response());
    }
    Ok(([(header::SET_COOKIE, session_cookie(&app, staff, user).await?)], Json(json!({"ok": true}))).into_response())
}

#[derive(Serialize, Deserialize)]
struct Flow { state: String, verifier: String, staff: bool, exp: i64, app_challenge: Option<String> }

#[derive(Deserialize)]
struct Discovery { authorization_endpoint: String, token_endpoint: String, userinfo_endpoint: String }

async fn discover(app: &App) -> ApiResult<(Discovery, &crate::config::Oidc)> {
    let o = app.cfg.oidc.as_ref().ok_or(ApiError::NotFound("cấu hình đăng nhập"))?;
    let d = app.http.get(format!("{}/.well-known/openid-configuration", o.issuer)).send().await.and_then(|r| r.error_for_status()).context("đọc cấu hình OIDC")?
        .json().await.context("cấu hình OIDC không đúng dạng")?;
    Ok((d, o))
}
fn redirect_uri(app: &App) -> String {
    format!("{}/api/v1/auth/callback", app.cfg.public_url)
}

#[derive(Deserialize)]
pub struct LoginQuery { realm: Option<String>, app_challenge: Option<String> }
pub async fn login(State(app): State<Shared>, Query(q): Query<LoginQuery>) -> ApiResult<Response> {
    let (d, o) = discover(&app).await?;
    let staff = q.realm.as_deref() == Some("staff");
    let f = Flow { state: crypto::token(), verifier: crypto::token(), staff, exp: chrono::Utc::now().timestamp() + 600, app_challenge: q.app_challenge.filter(|c| !staff && c.len() == 43) };
    let client = if staff { &o.staff } else { &o.client };
    let mut u = url::Url::parse(&d.authorization_endpoint).context("authorization_endpoint")?;
    u.query_pairs_mut().extend_pairs([
        ("response_type", "code"), ("client_id", &client.id), ("redirect_uri", &redirect_uri(&app)), ("scope", "openid profile email roles"),
        ("state", &f.state), ("code_challenge", &crypto::pkce_challenge(&f.verifier)), ("code_challenge_method", "S256"),
    ]);
    let sealed = app.vault.seal(&serde_json::to_string(&f).map_err(anyhow::Error::from)?);
    Ok(([(header::SET_COOKIE, set_cookie(&app, "vdb_login", sealed, 10))], Redirect::to(u.as_str())).into_response())
}

#[derive(Deserialize)]
pub struct Callback { code: Option<String>, state: Option<String>, error: Option<String> }
/// Trình duyệt mở thẳng đường dẫn này nên lỗi được đưa về trang đăng nhập thay vì trả JSON.
pub async fn callback(State(app): State<Shared>, headers: HeaderMap, Query(q): Query<Callback>) -> Response {
    let staff = open_flow(&app, &headers).is_some_and(|f| f.staff);
    finish_login(app, headers, q).await.unwrap_or_else(|e| {
        let msg = match &e {
            ApiError::Internal(e) => { tracing::error!("đăng nhập OIDC: {e:#}"); "Không đăng nhập được, thử lại sau".into() }
            e => e.to_string(),
        };
        let q = url::form_urlencoded::Serializer::new(String::new()).append_pair("login_error", &msg).finish();
        Redirect::to(&format!("{}?{q}", if staff { "/admin/" } else { "/" })).into_response()
    })
}
fn open_flow(app: &App, headers: &HeaderMap) -> Option<Flow> {
    read_cookie(headers, "vdb_login").and_then(|c| app.vault.open(&c).ok()).and_then(|s| serde_json::from_str(&s).ok())
}
async fn finish_login(app: Shared, headers: HeaderMap, q: Callback) -> ApiResult<Response> {
    if let Some(e) = q.error {
        return Err(bad(format!("Nhà cung cấp đăng nhập từ chối: {}", e.chars().take(80).collect::<String>())));
    }
    let expired = || bad("Phiên đăng nhập đã hết hạn, hãy đăng nhập lại");
    let f: Flow = open_flow(&app, &headers).ok_or_else(expired)?;
    if q.state.as_deref() != Some(&f.state) || f.exp < chrono::Utc::now().timestamp() {
        return Err(expired());
    }
    let (d, o) = discover(&app).await?;
    let client = if f.staff { &o.staff } else { &o.client };
    let info = exchange(&app, &d, client, &q.code.ok_or_else(expired)?, &f.verifier).await?;
    let s = |k: &str| info[k].as_str().unwrap_or("");
    if s("sub").is_empty() || s("email").is_empty() {
        return Err(bad("Tài khoản thiếu email, không thể đăng nhập"));
    }
    let staff_role = if f.staff {
        let has = |want: &[String]| info["roles"].as_array().is_some_and(|r| r.iter().filter_map(Value::as_str).any(|r| want.iter().any(|w| w == r)));
        Some(if has(&o.admin_roles) { "admin" } else if has(&o.viewer_roles) { "viewer" } else {
            return Err(ApiError::Forbidden("Tài khoản chưa được cấp quyền quản trị vDB".into()));
        })
    } else { None };
    let user = sign_in(&app, f.staff, Identity { subject: s("sub"), email: s("email"), email_verified: info["email_verified"].as_bool() == Some(true), name: s("name"), staff_role }).await?;
    let mut res = if let Some(ch) = f.app_challenge {
        let code = crypto::token();
        sqlx::query("INSERT INTO app_codes (code_hash, challenge, user_id, expires_at) VALUES ($1,$2,$3,now() + interval '2 minutes')").bind(crypto::hash(&code)).bind(ch).bind(user).execute(&app.db).await?;
        Redirect::to(&format!("{APP_SCHEME}://auth?code={code}")).into_response()
    } else {
        let mut res = Redirect::to(if f.staff { "/admin/" } else { "/" }).into_response();
        res.headers_mut().append(header::SET_COOKIE, session_cookie(&app, f.staff, user).await?);
        res
    };
    res.headers_mut().append(header::SET_COOKIE, set_cookie(&app, "vdb_login", String::new(), 0));
    Ok(res)
}

/// Đổi code lấy access token rồi đọc userinfo. Cả hai đi thẳng tới nhà cung cấp qua TLS nên không cần tin id_token.
async fn exchange(app: &App, d: &Discovery, c: &OidcClient, code: &str, verifier: &str) -> ApiResult<Value> {
    let redirect = redirect_uri(app);
    let mut form = vec![("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &redirect), ("client_id", &c.id), ("code_verifier", verifier)];
    if let Some(s) = &c.secret {
        form.push(("client_secret", s));
    }
    let r = app.http.post(&d.token_endpoint).form(&form).send().await.context("đổi mã đăng nhập")?;
    if !r.status().is_success() {
        return Err(anyhow!("token endpoint trả {}", r.status()).into());
    }
    let t: Value = r.json().await.context("token không đúng dạng")?;
    let at = t["access_token"].as_str().context("thiếu access_token")?;
    Ok(app.http.get(&d.userinfo_endpoint).bearer_auth(at).send().await.and_then(|r| r.error_for_status()).context("đọc userinfo")?.json().await.context("userinfo không đúng dạng")?)
}

pub async fn logout(State(app): State<Shared>, headers: HeaderMap, a: Auth) -> ApiResult<Response> {
    a.no_token()?;
    let name = cookie_name(a.is_staff());
    let bearer = headers.get(header::AUTHORIZATION).and_then(|h| h.to_str().ok()).and_then(|h| h.strip_prefix("Bearer ")).map(str::to_string);
    if let Some(t) = bearer.or_else(|| read_cookie(&headers, name)) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1").bind(crypto::hash(&t)).execute(&app.db).await?;
    }
    Ok(([(header::SET_COOKIE, set_cookie(&app, name, String::new(), 0))], Json(json!({"ok": true}))).into_response())
}

pub async fn me(State(app): State<Shared>, a: Auth) -> ApiResult<Json<Value>> {
    let projects: Vec<Value> = if a.is_staff() { vec![] } else {
        sqlx::query_scalar("SELECT jsonb_build_object('id', p.id, 'name', p.name, 'role', m.role, 'quota_instances', p.quota_instances)
                            FROM projects p JOIN project_members m ON m.project_id = p.id WHERE m.user_id = $1 AND ($2::uuid IS NULL OR p.id = $2) ORDER BY p.created_at")
            .bind(a.user.id).bind(a.token_project()).fetch_all(&app.db).await?
    };
    Ok(Json(json!({"user": a.user, "projects": projects})))
}
