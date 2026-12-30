mod alerts;
mod api;
mod auth;
mod billing;
mod config;
mod console;
mod crypto;
mod docker;
mod engines;
mod error;
mod gateway;
mod limit;
mod models;
mod mail;
mod monitor;
mod ops;
mod pitr;
mod placement;

use anyhow::{Context, Result};
use object_store::{ObjectStore, path::Path as ObjPath};
use std::sync::Arc;

pub struct App {
    pub db: sqlx::PgPool,
    pub cfg: config::Config,
    pub vault: crypto::Vault,
    pub ca: crypto::Ca,
    pub store: Arc<dyn ObjectStore>,
    pub store_prefix: ObjPath,
    pub http: reqwest::Client,
    pub limiter: limit::Limiter,
    pub smtp: Option<mail::Smtp>,
}
pub type Shared = Arc<App>;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into()))
        .init();
    // Các thư viện bật cả hai bộ mã hoá của rustls nên phải chọn rõ một bộ.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let cfg = config::Config::from_env()?;
    let db = sqlx::postgres::PgPoolOptions::new().max_connections(20).connect(&cfg.database_url).await.context("kết nối metadata DB")?;
    sqlx::migrate!().run(&db).await?;
    let vault = crypto::Vault::new(&cfg.master_key);
    let ca = crypto::Ca::load_or_create(&db, &vault).await?;
    let url = url::Url::parse(&cfg.backup_url).context("VDB_BACKUP_URL")?;
    if url.scheme() == "file" {
        std::fs::create_dir_all(url.path()).with_context(|| format!("tạo thư mục sao lưu {}", url.path()))?;
    }
    let (store, store_prefix) = object_store::parse_url_opts(&url, std::env::vars().filter(|(k, _)| k.starts_with("AWS_")).map(|(k, v)| (k.to_lowercase(), v)))?;
    let app = Arc::new(App {
        db, vault, ca, store: Arc::from(store), store_prefix,
        http: reqwest::Client::builder().timeout(std::time::Duration::from_secs(15)).build()?,
        limiter: Default::default(),
        smtp: mail::connect(&cfg)?,
        cfg,
    });

    let mut tasks = tokio::task::JoinSet::new();
    if app.cfg.run_worker {
        for _ in 0..4 {
            tasks.spawn(ops::run(app.clone()));
        }
        tasks.spawn(monitor::run(app.clone()));
        tasks.spawn(pitr::run(app.clone()));
        tasks.spawn(mail::run(app.clone()));
    }
    if app.cfg.run_gateway {
        tasks.spawn(gateway::run(app.clone()));
    }
    if app.cfg.run_api {
        let listener = tokio::net::TcpListener::bind(&app.cfg.listen).await.with_context(|| format!("nghe tại {}", app.cfg.listen))?;
        tracing::info!("API nghe tại {}", app.cfg.listen);
        let router = api::router(app.clone());
        tasks.spawn(async move { Ok(axum::serve(listener, router.into_make_service_with_connect_info::<std::net::SocketAddr>()).await?) });
    }
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
        // Một vai trò chết thì cả tiến trình thoát để trình quản lý dịch vụ khởi động lại.
        Some(r) = tasks.join_next() => return r?,
    }
    Ok(())
}
