mod admin;
mod advice;
mod features;
mod instances;
mod more;
mod openapi;
mod projects;

use crate::{App, Shared, auth, error::*};
use axum::{Json, Router, extract::{ConnectInfo, State}, http::{HeaderMap, HeaderValue, Method, header}, routing::{delete, get, post, put}};
use serde_json::{Value, json};
use tower_http::{cors::CorsLayer, limit::RequestBodyLimitLayer, services::{ServeDir, ServeFile}, set_header::SetResponseHeaderLayer, trace::TraceLayer};
use std::net::SocketAddr;
use uuid::Uuid;
use vdb_core::{Engine, params};

pub async fn audit(db: impl sqlx::PgExecutor<'_>, actor: &str, action: &str, project: Option<Uuid>, instance: Option<Uuid>, detail: Value) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO audit_log (actor, action, project_id, instance_id, detail) VALUES ($1,$2,$3,$4,$5)")
        .bind(actor).bind(action).bind(project).bind(instance).bind(detail).execute(db).await?;
    Ok(())
}

async fn healthz(State(app): State<Shared>) -> ApiResult<&'static str> {
    sqlx::query("SELECT 1").execute(&app.db).await?;
    Ok("ok")
}

/// Danh mục công khai: engine, phiên bản, gói, vùng.
async fn catalog(State(app): State<Shared>) -> ApiResult<Json<Value>> {
    let versions: Vec<(String, String, bool, String)> = sqlx::query_as("SELECT engine, version, is_default, note FROM engine_versions WHERE enabled ORDER BY engine, is_default DESC, version DESC").fetch_all(&app.db).await?;
    let plans: Vec<crate::models::Plan> = sqlx::query_as("SELECT * FROM plans WHERE enabled ORDER BY engine, price_vnd").fetch_all(&app.db).await?;
    let regions: Vec<Value> = sqlx::query_scalar("SELECT jsonb_build_object('id', id, 'name', name, 'enabled', enabled) FROM regions ORDER BY id").fetch_all(&app.db).await?;
    let engines: Vec<Value> = Engine::ALL.iter().map(|e| {
        let mut v = serde_json::to_value(e.info()).unwrap_or_default();
        v["params"] = json!(params::catalog(*e));
        v["versions"] = versions.iter().filter(|x| x.0 == e.as_str()).map(|x| json!({"version": x.1, "is_default": x.2, "note": x.3})).collect();
        v
    }).collect();
    Ok(Json(json!({"engines": engines, "plans": plans, "regions": regions, "email": app.smtp.is_some(), "vat_percent": app.cfg.vat_percent, "cycles": crate::billing::CYCLES})))
}

/// IP mà gateway sẽ thấy khi khách kết nối từ cùng máy này.
async fn my_ip(State(app): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap) -> Json<Value> {
    let ip = crate::limit::client_ip(app.cfg.trust_proxy, &h, peer);
    Json(json!({"ip": ip.to_string()}))
}

async fn ca(State(app): State<Shared>) -> impl axum::response::IntoResponse {
    ([(header::CONTENT_TYPE, "application/x-pem-file"), (header::CONTENT_DISPOSITION, "attachment; filename=\"hitechcloud-vdb-ca.pem\"")], app.ca.cert_pem.clone())
}

pub fn router(app: Shared) -> Router {
    let api = Router::new()
        .route("/auth/methods", get(auth::methods))
        .route("/auth/login", get(auth::login))
        .route("/auth/callback", get(auth::callback))
        .route("/auth/app/token", post(auth::app_token))
        .route("/ip", get(my_ip))
        .route("/auth/dev", post(auth::dev_login))
        .route("/auth/logout", post(auth::logout))
        .route("/me", get(auth::me))
        .route("/catalog", get(catalog))
        .route("/ca.pem", get(ca))
        .route("/projects", post(projects::create))
        .route("/projects/{pid}", put(projects::rename))
        .route("/projects/{pid}/members", get(projects::members).post(projects::invite))
        .route("/projects/{pid}/members/{email}", delete(projects::remove_member))
        .route("/projects/{pid}/tokens", get(projects::tokens).post(projects::create_token))
        .route("/projects/{pid}/tokens/{id}", delete(projects::delete_token))
        .route("/projects/{pid}/invoices", get(projects::invoices))
        .route("/projects/{pid}/backups", get(projects::backups))
        .route("/projects/{pid}/audit", get(projects::audit_log))
        .route("/projects/{pid}/instances", get(instances::list).post(instances::create))
        .route("/instances/{id}", get(instances::get).patch(instances::update).delete(instances::remove))
        .route("/instances/{id}/actions/{action}", post(instances::action))
        .route("/instances/{id}/plan", put(instances::change_plan))
        .route("/instances/{id}/nodes", put(instances::scale))
        .route("/instances/{id}/params", put(instances::set_params))
        .route("/instances/{id}/metrics", get(instances::metrics))
        .route("/instances/{id}/logs", get(instances::logs))
        .route("/instances/{id}/operations", get(instances::operations))
        .route("/instances/{id}/databases", post(instances::create_database))
        .route("/instances/{id}/databases/{name}", delete(instances::drop_database))
        .route("/instances/{id}/users", post(instances::create_user))
        .route("/instances/{id}/users/{name}", delete(instances::drop_user))
        .route("/instances/{id}/users/{name}/password", get(instances::reveal_password).post(instances::reset_password))
        .route("/instances/{id}/topics", get(instances::topics).post(instances::create_topic))
        .route("/instances/{id}/topics/{name}", delete(instances::delete_topic))
        .route("/instances/{id}/backups", post(instances::backup))
        .route("/backups/{id}", delete(instances::delete_backup))
        .route("/backups/{id}/files/{file}", get(features::download))
        .route("/instances/{id}/insights", get(features::insights))
        .route("/instances/{id}/sessions/{sid}", delete(features::kill_session))
        .route("/instances/{id}/query", post(features::query))
        .route("/projects/{pid}/quote", post(instances::quote))
        .route("/projects/{pid}/metrics", get(features::prometheus))
        .route("/projects/{pid}/alerts", get(features::alerts))
        .route("/projects/{pid}/alerts/channels", post(features::create_channel))
        .route("/projects/{pid}/alerts/channels/{id}", delete(features::delete_channel))
        .route("/projects/{pid}/alerts/channels/{id}/test", post(features::test_channel))
        .route("/projects/{pid}/alerts/rules", post(features::create_rule))
        .route("/projects/{pid}/alerts/rules/{id}", delete(features::delete_rule))
        .route("/instances/{id}/version", put(instances::change_version))
        .route("/instances/{id}/import", post(instances::import))
        .route("/instances/{id}/advice", get(advice::get))
        .route("/instances/{id}/pitr", put(more::set_pitr))
        .route("/projects/{pid}/costs", get(more::costs))
        .route("/projects/{pid}/invoices.csv", get(more::invoices_csv))
        .route("/projects/{pid}/audit.csv", get(more::audit_csv))
        .route("/announcements", get(more::announcements))
        .route("/openapi.json", get(openapi::spec))
        .nest("/admin", admin::router())
        .fallback(|| async { ApiError::NotFound("đường dẫn") })
        .layer(SetResponseHeaderLayer::overriding(header::CACHE_CONTROL, HeaderValue::from_static("no-store")))
        .layer(RequestBodyLimitLayer::new(256 * 1024))
        .layer(axum::middleware::from_fn_with_state(app.clone(), crate::limit::layer))
        // Không cho phép credentials: ứng dụng dùng Bearer, cookie của trình duyệt không đi kèm.
        .layer(CorsLayer::new()
            .allow_origin(app.cfg.app_origins.iter().filter_map(|o| o.parse().ok()).collect::<Vec<HeaderValue>>())
            .allow_methods([Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]));
    let dir = |name: &str| {
        let d = format!("{}/{name}", app.cfg.web_dir);
        ServeDir::new(&d).fallback(ServeFile::new(format!("{d}/index.html")))
    };
    let h = |n: &'static str, v: &'static str| SetResponseHeaderLayer::overriding(header::HeaderName::from_static(n), HeaderValue::from_static(v));
    Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", api)
        .nest_service("/admin", dir("admin"))
        .fallback_service(dir("portal"))
        .layer(h("x-content-type-options", "nosniff"))
        .layer(h("x-frame-options", "DENY"))
        .layer(h("referrer-policy", "same-origin"))
        .layer(h("content-security-policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; frame-ancestors 'none'; base-uri 'none'"))
        .layer(TraceLayer::new_for_http())
        .with_state(app)
}

/// Danh sách IP: nhận IP đơn hoặc CIDR, chuẩn hoá về CIDR.
fn cidrs(list: &[String]) -> ApiResult<Vec<String>> {
    if list.len() > 100 {
        return Err(bad("Tối đa 100 dải IP"));
    }
    let mut out = list.iter().map(|s| {
        let s = s.trim();
        s.parse::<ipnet::IpNet>().map(|n| n.trunc()).or_else(|_| s.parse::<std::net::IpAddr>().map(ipnet::IpNet::from))
            .map(|n| n.to_string()).map_err(|_| bad(format!("Dải IP không hợp lệ: {s}")))
    }).collect::<ApiResult<Vec<_>>>()?;
    out.sort();
    out.dedup();
    Ok(out)
}

type A = App;
