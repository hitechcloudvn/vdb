use anyhow::{Context, Result, bail};
use std::env;

#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub listen: String,
    pub public_url: String,
    pub master_key: [u8; 32],
    pub web_dir: String,
    /// `file:///đường/dẫn` hoặc `s3://bucket/prefix`.
    pub backup_url: String,
    pub node_certs_dir: String,
    /// Số file mở tối đa của mỗi container; 0 dùng mặc định của Docker.
    pub nofile: i64,
    pub gateway_listen: std::net::IpAddr,
    /// Rỗng: phục vụ mọi vùng.
    pub gateway_regions: Vec<String>,
    pub run_api: bool,
    pub run_worker: bool,
    pub run_gateway: bool,
    pub require_payment: bool,
    pub vat_percent: i64,
    pub billing_token: Option<String>,
    pub grace_days: i64,
    pub require_anti_affinity: bool,
    pub auto_failover: bool,
    /// Nguồn (origin) của ứng dụng cài trên máy được gọi API bằng Bearer token.
    pub app_origins: Vec<String>,
    /// Đứng sau reverse proxy: lấy IP khách từ X-Forwarded-For.
    pub trust_proxy: bool,
    /// Cho webhook và chuyển dữ liệu gọi tới địa chỉ nội bộ, webhook dùng http; chỉ để phát triển.
    pub allow_private_targets: bool,
    /// `smtps://user:mật-khẩu@máy-chủ:465`; trống thì không gửi email.
    pub smtp_url: Option<String>,
    pub mail_from: String,
    pub dev_login: bool,
    pub oidc: Option<Oidc>,
}

#[derive(Clone)]
pub struct Oidc {
    pub issuer: String,
    pub client: OidcClient,
    pub staff: OidcClient,
    pub admin_roles: Vec<String>,
    pub viewer_roles: Vec<String>,
}

#[derive(Clone)]
pub struct OidcClient {
    pub id: String,
    pub secret: Option<String>,
}

fn var(k: &str) -> Option<String> {
    env::var(k).ok().filter(|v| !v.trim().is_empty())
}
fn or(k: &str, d: &str) -> String {
    var(k).unwrap_or_else(|| d.into())
}
fn flag(k: &str, d: bool) -> Result<bool> {
    match var(k).as_deref() {
        None => Ok(d),
        Some("true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        Some(v) => bail!("{k} phải là true hoặc false, nhận \"{v}\""),
    }
}
fn list(k: &str, d: &str) -> Vec<String> {
    or(k, d).split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}
fn num(k: &str, d: i64) -> Result<i64> {
    or(k, &d.to_string()).parse().with_context(|| format!("{k} phải là số nguyên"))
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let key = var("VDB_MASTER_KEY").context("thiếu VDB_MASTER_KEY (tạo bằng: openssl rand -hex 32)")?;
        let master_key: [u8; 32] = hex::decode(key.trim())
            .ok()
            .and_then(|v| v.try_into().ok())
            .context("VDB_MASTER_KEY phải là 64 ký tự hex")?;
        let roles = list("VDB_ROLES", "api,worker,gateway");
        if let Some(r) = roles.iter().find(|r| !["api", "worker", "gateway"].contains(&r.as_str())) {
            bail!("VDB_ROLES có vai trò lạ: {r}");
        }
        let has = |r: &str| roles.iter().any(|x| x == r);
        let public_url = or("VDB_PUBLIC_URL", "http://localhost:8080").trim_end_matches('/').to_string();
        let dev_login = flag("VDB_DEV_LOGIN", false)?;
        if dev_login && public_url.starts_with("https://") {
            bail!("VDB_DEV_LOGIN cho đăng nhập không mật khẩu, không được bật cùng VDB_PUBLIC_URL https");
        }
        let oidc = match (var("VDB_OIDC_CLIENT_ID"), var("VDB_OIDC_STAFF_CLIENT_ID")) {
            (Some(c), Some(s)) => Some(Oidc {
                issuer: or("VDB_OIDC_ISSUER", "https://iam.hitechcloud.vn").trim_end_matches('/').to_string(),
                client: OidcClient { id: c, secret: var("VDB_OIDC_CLIENT_SECRET") },
                staff: OidcClient { id: s, secret: var("VDB_OIDC_STAFF_CLIENT_SECRET") },
                admin_roles: list("VDB_STAFF_ADMIN_ROLES", "vdb-admin"),
                viewer_roles: list("VDB_STAFF_VIEWER_ROLES", "vdb-viewer"),
            }),
            (None, None) => None,
            _ => bail!("cần đặt cả VDB_OIDC_CLIENT_ID và VDB_OIDC_STAFF_CLIENT_ID"),
        };
        if has("api") && oidc.is_none() && !dev_login {
            bail!("chưa có cách đăng nhập: cấu hình VDB_OIDC_* hoặc bật VDB_DEV_LOGIN khi phát triển");
        }
        Ok(Self {
            database_url: var("DATABASE_URL").context("thiếu DATABASE_URL")?,
            listen: or("VDB_LISTEN", "127.0.0.1:8080"),
            public_url,
            master_key,
            web_dir: or("VDB_WEB_DIR", "web/dist"),
            backup_url: or("VDB_BACKUP_URL", "file:///var/lib/vdb/backups"),
            node_certs_dir: or("VDB_NODE_CERTS_DIR", "/etc/vdb/nodes"),
            nofile: num("VDB_NOFILE", 65_536)?.max(0),
            gateway_listen: or("VDB_GATEWAY_LISTEN", "0.0.0.0").parse().context("VDB_GATEWAY_LISTEN phải là IP")?,
            gateway_regions: list("VDB_GATEWAY_REGIONS", ""),
            run_api: has("api"),
            run_worker: has("worker"),
            run_gateway: has("gateway"),
            require_payment: flag("VDB_REQUIRE_PAYMENT", true)?,
            vat_percent: num("VDB_VAT_PERCENT", 10)?.clamp(0, 100),
            billing_token: var("VDB_BILLING_TOKEN"),
            grace_days: num("VDB_GRACE_DAYS", 3)?.max(0),
            require_anti_affinity: flag("VDB_REQUIRE_ANTI_AFFINITY", true)?,
            auto_failover: flag("VDB_AUTO_FAILOVER", true)?,
            app_origins: list("VDB_APP_ORIGINS", "tauri://localhost,http://tauri.localhost,https://tauri.localhost,https://vdb-app.localhost"),
            trust_proxy: flag("VDB_TRUST_PROXY", false)?,
            allow_private_targets: flag("VDB_ALLOW_PRIVATE_TARGETS", false)?,
            smtp_url: var("VDB_SMTP_URL"),
            mail_from: or("VDB_MAIL_FROM", "HiTechCloud vDB <no-reply@hitechcloud.vn>"),
            dev_login,
            oidc,
        })
    }
}
