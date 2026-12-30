//! Giới hạn tần suất theo token, phiên hoặc IP. Đếm trong từng tiến trình API.
use crate::{Shared, crypto};
use axum::{Json, extract::{ConnectInfo, Request, State}, http::{HeaderMap, StatusCode, header}, middleware::Next, response::{IntoResponse, Response}};
use serde_json::json;
use std::{collections::HashMap, net::{IpAddr, SocketAddr}, sync::Mutex, time::Instant};

const PER_MINUTE: u32 = 1200;
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<Vec<u8>, (Instant, u32)>>);
impl Limiter {
    /// Số giây phải chờ, nếu đã vượt.
    fn hit(&self, key: Vec<u8>, now: Instant) -> Option<u64> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 50_000 { m.retain(|_, (t, _)| now.duration_since(*t).as_secs() < 60); }
        let e = m.entry(key).or_insert((now, 0));
        if now.duration_since(e.0).as_secs() >= 60 { *e = (now, 0); }
        e.1 += 1;
        (e.1 > PER_MINUTE).then(|| 60 - now.duration_since(e.0).as_secs().min(59))
    }
}

/// IP thật của người gọi. Chỉ tin mục cuối của X-Forwarded-For: do proxy của ta thêm, các mục trước client tự đặt được.
pub fn client_ip(trust_proxy: bool, h: &HeaderMap, peer: SocketAddr) -> IpAddr {
    let fwd = h.get("x-forwarded-for").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit(',').next()).and_then(|v| v.trim().parse::<IpAddr>().ok());
    fwd.filter(|_| trust_proxy).unwrap_or(peer.ip()).to_canonical()
}

pub async fn layer(State(app): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    let h = req.headers();
    // Token sai cũng tính theo IP, nếu không đổi token liên tục là né được giới hạn.
    let ip = client_ip(app.cfg.trust_proxy, h, peer);
    let who = h.get(header::AUTHORIZATION).map(|v| crypto::hash(&String::from_utf8_lossy(v.as_bytes())));
    let now = Instant::now();
    let wait = app.limiter.hit(format!("ip:{ip}").into_bytes(), now).or_else(|| app.limiter.hit(who?, now));
    match wait {
        Some(s) => (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, s.to_string())], Json(json!({"error": "rate_limited", "message": format!("Quá nhiều yêu cầu, thử lại sau {s} giây")}))).into_response(),
        None => next.run(req).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn window() {
        let (l, t) = (Limiter::default(), Instant::now());
        assert!((0..PER_MINUTE).all(|_| l.hit(b"a".to_vec(), t).is_none()));
        assert!(l.hit(b"a".to_vec(), t).is_some() && l.hit(b"b".to_vec(), t).is_none());
        assert!(l.hit(b"a".to_vec(), t + std::time::Duration::from_secs(60)).is_none());
    }
}
