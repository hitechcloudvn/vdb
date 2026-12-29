//! Cổng TCP phía khách: địa chỉ cố định, lọc IP, định tuyến theo vai trò. TLS đi xuyên, gateway không giải mã.
use crate::{App, Shared};
use anyhow::Result;
use ipnet::IpNet;
use sqlx::FromRow;
use std::{collections::HashMap, net::{IpAddr, SocketAddr}, sync::{Arc, atomic::{AtomicI32, AtomicUsize, Ordering}}, time::Duration};
use tokio::{net::{TcpListener, TcpStream}, sync::watch, task::JoinHandle};
use uuid::Uuid;

const MAX_CONNECTIONS: i32 = 20_000;

#[derive(Clone, PartialEq, Default)]
struct Route {
    allow: Vec<IpNet>,
    targets: Vec<(String, u16)>,
}

struct Listener {
    port: i32,
    route: watch::Sender<Route>,
    active: Arc<AtomicI32>,
    task: JoinHandle<()>,
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    public_port: i32,
    allowed_cidrs: Vec<String>,
    targets: Vec<String>,
}

// Replica hỏng thì ro quay về primary để đọc không gián đoạn.
const ROUTES: &str = "
SELECT e.id, e.public_port, i.allowed_cidrs,
  COALESCE((SELECT array_agg(n.address || ' ' || p.port ORDER BY m.ordinal)
    FROM members m JOIN nodes n ON n.id = m.node_id JOIN member_ports p ON p.member_id = m.id AND p.name = 'client'
    WHERE m.instance_id = i.id AND m.state = 'ready' AND CASE e.kind
      WHEN 'rw' THEN m.role = 'primary'
      WHEN 'node' THEN m.ordinal = e.ordinal
      WHEN 'any' THEN m.healthy
      WHEN 'ro' THEN CASE WHEN EXISTS (SELECT 1 FROM members r WHERE r.instance_id = i.id AND r.role = 'replica' AND r.state = 'ready' AND r.healthy)
        THEN m.role = 'replica' AND m.healthy ELSE m.role = 'primary' END
    END), '{}') AS targets
FROM endpoints e JOIN instances i ON i.id = e.instance_id
WHERE cardinality($1::text[]) = 0 OR e.region_id = ANY($1)";

pub async fn run(app: Shared) -> Result<()> {
    let mut listeners: HashMap<Uuid, Listener> = HashMap::new();
    let mut n = 0u64;
    loop {
        // Metadata DB lỗi thì giữ nguyên tuyến hiện có, khách vẫn kết nối được.
        match sqlx::query_as::<_, Row>(ROUTES).bind(&app.cfg.gateway_regions).fetch_all(&app.db).await {
            Ok(rows) => sync(&app, &mut listeners, rows).await,
            Err(e) => tracing::error!("gateway đọc tuyến: {e}"),
        }
        if n.is_multiple_of(5) {
            for (id, l) in &listeners {
                let _ = sqlx::query("UPDATE endpoints SET active_connections = $2 WHERE id = $1 AND active_connections <> $2").bind(id).bind(l.active.load(Ordering::Relaxed)).execute(&app.db).await;
            }
        }
        n += 1;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn sync(app: &App, listeners: &mut HashMap<Uuid, Listener>, rows: Vec<Row>) {
    listeners.retain(|id, l| !l.task.is_finished() && rows.iter().any(|r| r.id == *id && r.public_port == l.port));
    for r in rows {
        let route = Route {
            allow: r.allowed_cidrs.iter().filter_map(|c| c.parse().ok()).collect(),
            targets: r.targets.iter().filter_map(|t| t.split_once(' ').and_then(|(h, p)| Some((h.to_string(), p.parse().ok()?)))).collect(),
        };
        if let Some(l) = listeners.get(&r.id) {
            l.route.send_if_modified(|cur| { let changed = *cur != route; *cur = route; changed });
            continue;
        }
        match TcpListener::bind(SocketAddr::new(app.cfg.gateway_listen, r.public_port as u16)).await {
            Ok(sock) => {
                let (tx, rx) = watch::channel(route);
                let active = Arc::new(AtomicI32::new(0));
                let task = tokio::spawn(accept(sock, rx, active.clone()));
                listeners.insert(r.id, Listener { port: r.public_port, route: tx, active, task });
            }
            Err(e) => tracing::error!(port = r.public_port, "gateway không mở được cổng: {e}"),
        }
    }
}

fn allowed(route: &Route, ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    route.allow.iter().any(|n| n.contains(&ip))
}

struct Guard(Arc<AtomicI32>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn accept(sock: TcpListener, route: watch::Receiver<Route>, active: Arc<AtomicI32>) {
    let turn = Arc::new(AtomicUsize::new(0));
    loop {
        let (client, peer) = match sock.accept().await {
            Ok(c) => c,
            Err(_) => { tokio::time::sleep(Duration::from_millis(100)).await; continue }
        };
        if !allowed(&route.borrow(), peer.ip()) || active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            continue;
        }
        active.fetch_add(1, Ordering::Relaxed);
        let (guard, route, turn) = (Guard(active.clone()), route.clone(), turn.clone());
        tokio::spawn(async move {
            let _guard = guard;
            let _ = proxy(client, peer.ip(), route, &turn).await;
        });
    }
}

async fn proxy(mut client: TcpStream, peer: IpAddr, mut route: watch::Receiver<Route>, turn: &AtomicUsize) -> std::io::Result<()> {
    let targets = route.borrow_and_update().targets.clone();
    let start = turn.fetch_add(1, Ordering::Relaxed);
    let mut upstream = None;
    for i in 0..targets.len() {
        let t = &targets[(start + i) % targets.len()];
        if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect((t.0.as_str(), t.1))).await {
            upstream = Some((s, t.clone()));
            break;
        }
    }
    let Some((mut up, target)) = upstream else { return Ok(()) };
    client.set_nodelay(true)?;
    up.set_nodelay(true)?;
    let revoked = async {
        // Ngắt khi IP bị gỡ khỏi danh sách hoặc đích không còn đúng vai trò (sau chuyển đổi dự phòng).
        while route.changed().await.is_ok() {
            let r = route.borrow_and_update();
            if !allowed(&r, peer) || !r.targets.contains(&target) {
                return;
            }
        }
    };
    tokio::select! {
        r = tokio::io::copy_bidirectional(&mut client, &mut up) => r.map(drop),
        () = revoked => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_list_denies_everyone() {
        let mut r = Route::default();
        let v4: IpAddr = "10.0.0.5".parse().unwrap();
        assert!(!allowed(&r, v4));
        r.allow = vec!["10.0.0.0/24".parse().unwrap()];
        assert!(allowed(&r, v4) && allowed(&r, "::ffff:10.0.0.5".parse().unwrap()));
        assert!(!allowed(&r, "10.0.1.5".parse().unwrap()));
    }
}
