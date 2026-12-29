//! Chọn node và cấp cổng cho member; nạp ảnh chụp cụm từ DB.
use crate::{App, docker::Host, engines::{self, Cluster}, models::*};
use anyhow::{Context, Result, bail};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use uuid::Uuid;

/// Khoá toàn cục để hai thao tác song song không cùng lấy một phần tài nguyên.
async fn lock(tx: &mut PgConnection) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(7301)").execute(tx).await?;
    Ok(())
}

pub async fn instance(db: &PgPool, id: Uuid) -> sqlx::Result<Option<Instance>> {
    sqlx::query_as("SELECT * FROM instances WHERE id = $1").bind(id).fetch_optional(db).await
}

pub async fn load(app: &App, id: Uuid) -> Result<Cluster> {
    let db = &app.db;
    let inst = instance(db, id).await?.context("instance không tồn tại")?;
    let image: String = sqlx::query_scalar("SELECT image FROM engine_versions WHERE engine = $1 AND version = $2")
        .bind(inst.engine.as_str()).bind(&inst.version).fetch_optional(db).await?.context("phiên bản engine không còn trong danh mục")?;
    let members: Vec<Member> = sqlx::query_as("SELECT * FROM members WHERE instance_id = $1 ORDER BY ordinal").bind(id).fetch_all(db).await?;
    let nodes: Vec<Node> = sqlx::query_as("SELECT * FROM nodes WHERE id IN (SELECT node_id FROM members WHERE instance_id = $1)").bind(id).fetch_all(db).await?;
    let mut hosts = HashMap::new();
    for n in &nodes {
        hosts.insert(n.id, Host::connect(n, &app.cfg)?);
    }
    let ports: Vec<(Uuid, String, i32)> = sqlx::query_as(
        "SELECT p.member_id, p.name, p.port FROM member_ports p JOIN members m ON m.id = p.member_id WHERE m.instance_id = $1").bind(id).fetch_all(db).await?;
    let endpoints = sqlx::query_as("SELECT * FROM endpoints WHERE instance_id = $1 ORDER BY kind DESC, ordinal").bind(id).fetch_all(db).await?;
    let public_host = sqlx::query_scalar("SELECT public_host FROM regions WHERE id = $1").bind(&inst.region_id).fetch_one(db).await?;
    let users: Vec<DbUser> = sqlx::query_as("SELECT * FROM db_users WHERE instance_id = $1 ORDER BY is_primary DESC, name").bind(id).fetch_all(db).await?;
    let users = users.into_iter().map(|u| { let p = app.vault.open(&u.secret)?; Ok((u, p)) }).collect::<Result<_>>()?;
    let databases = sqlx::query_scalar("SELECT name FROM db_databases WHERE instance_id = $1 ORDER BY name").bind(id).fetch_all(db).await?;
    Ok(Cluster {
        sys: app.vault.open(&inst.sys_secret)?,
        ports: ports.into_iter().map(|(m, n, p)| ((m, n), p as u16)).collect(),
        ca: app.ca.clone(),
        inst, image, members, hosts, endpoints, public_host, users, databases,
    })
}

/// Node trống nhất trong vùng còn đủ chỗ, tránh node đã chứa member của cùng instance.
async fn pick_node(tx: &mut PgConnection, inst: &Instance, plan: &Plan, strict: bool) -> Result<Node> {
    let node: Option<Node> = sqlx::query_as(
        "SELECT n.* FROM nodes n
         LEFT JOIN members m ON m.node_id = n.id
         WHERE n.region_id = $1 AND n.state = 'active' AND n.healthy
         GROUP BY n.id
         HAVING n.vcpu - COALESCE(SUM(m.vcpu), 0) >= $2
            AND n.ram_mb - COALESCE(SUM(m.ram_mb), 0) >= $3
            AND n.disk_gb - COALESCE(SUM(m.storage_gb), 0) >= $4
            AND (NOT $6 OR COUNT(*) FILTER (WHERE m.instance_id = $5) = 0)
         ORDER BY COUNT(*) FILTER (WHERE m.instance_id = $5), n.ram_mb - COALESCE(SUM(m.ram_mb), 0) DESC, n.name
         LIMIT 1")
        .bind(&inst.region_id).bind(plan.vcpu).bind(plan.ram_mb).bind(plan.storage_gb).bind(inst.id).bind(strict)
        .fetch_optional(&mut *tx).await?;
    node.with_context(|| format!("vùng {} không còn node phù hợp cho {} vCPU, {} MB RAM, {} GB đĩa", inst.region_id, plan.vcpu, plan.ram_mb, plan.storage_gb))
}

async fn free_port(tx: &mut PgConnection, used: &str, key: impl for<'q> sqlx::Encode<'q, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + 'static, min: i32, max: i32) -> Result<i32> {
    // `used` là một trong hai hằng câu lệnh bên dưới, không chứa dữ liệu người dùng.
    let q = format!("SELECT p FROM generate_series($2::int, $3::int) p WHERE p NOT IN ({used}) ORDER BY p LIMIT 1");
    sqlx::query_scalar(sqlx::AssertSqlSafe(q)).bind(key).bind(min).bind(max).fetch_optional(tx).await?.context("hết cổng trống")
}

pub async fn plan(db: impl sqlx::PgExecutor<'_>, id: &str) -> sqlx::Result<Option<Plan>> {
    sqlx::query_as("SELECT * FROM plans WHERE id = $1").bind(id).fetch_optional(db).await
}

/// Bảo đảm instance có đủ member, cổng và endpoint theo `node_count`.
pub async fn place(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.db.begin().await?;
    lock(&mut tx).await?;
    let inst: Instance = sqlx::query_as("SELECT * FROM instances WHERE id = $1 FOR UPDATE").bind(id).fetch_one(&mut *tx).await?;
    let plan = plan(&mut *tx, &inst.plan_id).await?.context("gói không tồn tại")?;
    let engine = *inst.engine;
    let have: Vec<i32> = sqlx::query_scalar("SELECT ordinal FROM members WHERE instance_id = $1").bind(id).fetch_all(&mut *tx).await?;
    let has_primary: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members WHERE instance_id = $1 AND role = 'primary')").bind(id).fetch_one(&mut *tx).await?;
    let clustered = matches!(engine.family(), vdb_core::Family::Search | vdb_core::Family::Streaming);
    let mut need_primary = !has_primary && !clustered;
    let missing = (0..).filter(|o| !have.contains(o)).take((inst.node_count as usize).saturating_sub(have.len()));
    for ordinal in missing {
        let node = pick_node(&mut tx, &inst, &plan, app.cfg.require_anti_affinity).await?;
        let mid = Uuid::now_v7();
        let role = if clustered { "node" } else if std::mem::take(&mut need_primary) { "primary" } else { "replica" };
        sqlx::query("INSERT INTO members (id, instance_id, ordinal, role, node_id, vcpu, ram_mb, storage_gb) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(mid).bind(id).bind(ordinal).bind(role).bind(node.id).bind(plan.vcpu).bind(plan.ram_mb).bind(plan.storage_gb)
            .execute(&mut *tx).await?;
        for (name, _) in engines::member_ports(engine) {
            let port = free_port(&mut tx, "SELECT port FROM member_ports WHERE node_id = $1", node.id, node.port_min, node.port_max).await?;
            sqlx::query("INSERT INTO member_ports (node_id, port, member_id, name) VALUES ($1,$2,$3,$4)")
                .bind(node.id).bind(port).bind(mid).bind(name).execute(&mut *tx).await?;
        }
    }
    let (min, max): (i32, i32) = sqlx::query_as("SELECT port_min, port_max FROM regions WHERE id = $1").bind(&inst.region_id).fetch_one(&mut *tx).await?;
    for (kind, ordinal) in engines::endpoint_kinds(engine, inst.node_count) {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM endpoints WHERE instance_id = $1 AND kind = $2 AND ordinal = $3)")
            .bind(id).bind(kind).bind(ordinal).fetch_one(&mut *tx).await?;
        if !exists {
            let port = free_port(&mut tx, "SELECT public_port FROM endpoints WHERE region_id = $1", inst.region_id.clone(), min, max).await?;
            sqlx::query("INSERT INTO endpoints (id, instance_id, region_id, kind, ordinal, public_port) VALUES ($1,$2,$3,$4,$5,$6)")
                .bind(Uuid::now_v7()).bind(id).bind(&inst.region_id).bind(kind).bind(ordinal).bind(port).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Đổi tài nguyên của các member hiện có theo gói mới, nếu node của chúng còn chỗ.
pub async fn resize(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.db.begin().await?;
    lock(&mut tx).await?;
    let plan: Plan = sqlx::query_as("SELECT p.* FROM plans p JOIN instances i ON i.plan_id = p.id WHERE i.id = $1").bind(id).fetch_one(&mut *tx).await?;
    sqlx::query("UPDATE members SET vcpu = $2, ram_mb = $3, storage_gb = GREATEST(storage_gb, $4) WHERE instance_id = $1")
        .bind(id).bind(plan.vcpu).bind(plan.ram_mb).bind(plan.storage_gb).execute(&mut *tx).await?;
    let over: Option<String> = sqlx::query_scalar(
        "SELECT n.name FROM nodes n JOIN members m ON m.node_id = n.id
         WHERE n.id IN (SELECT node_id FROM members WHERE instance_id = $1)
         GROUP BY n.id HAVING SUM(m.vcpu) > n.vcpu OR SUM(m.ram_mb) > n.ram_mb OR SUM(m.storage_gb) > n.disk_gb LIMIT 1")
        .bind(id).fetch_optional(&mut *tx).await?;
    if let Some(n) = over {
        bail!("node {n} không đủ tài nguyên cho gói mới");
    }
    tx.commit().await?;
    Ok(())
}
