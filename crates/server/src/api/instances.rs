use super::{A, audit, cidrs, more::{check_restore, tags}};
use crate::{Shared, auth::{Auth, Role}, billing, crypto, engines::{Cluster, import::Source}, error::*, models::*, monitor, ops, pitr, placement};
use axum::{Json, extract::{Path, Query, State}};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vdb_core::{Engine, Family, names, params::{self, Params}, state};

type Res = ApiResult<Json<Value>>;
fn ok() -> Res {
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn find(app: &A, a: &Auth, id: Uuid, need: Role) -> ApiResult<Instance> {
    let i = placement::instance(&app.db, id).await?.filter(|i| i.state != state::DELETED).ok_or(ApiError::NotFound("instance"))?;
    a.project(app, i.project_id, need).await.map_err(|e| match e {
        ApiError::NotFound(_) => ApiError::NotFound("instance"),
        e => e,
    })?;
    Ok(i)
}
pub(super) fn must_run(i: &Instance) -> ApiResult<()> {
    if i.state == state::RUNNING { Ok(()) } else { Err(ApiError::Conflict("Instance phải đang chạy".into())) }
}

/// Chuyển trạng thái và xếp thao tác trong cùng giao dịch.
pub(super) async fn submit(mut tx: sqlx::Transaction<'static, sqlx::Postgres>, a: &Auth, i: &Instance, kind: &str, payload: Value, to: &str) -> Res {
    let op = ops::enqueue(&mut *tx, i.id, kind, payload.clone(), &a.actor()).await?;
    ops::set_state(&mut *tx, i.id, to, None).await?;
    audit(&mut *tx, &a.actor(), &format!("instance.{kind}"), Some(i.project_id), Some(i.id), payload).await?;
    tx.commit().await?;
    Ok(Json(json!({"operation_id": op})))
}

pub async fn list(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Json<Vec<Value>>> {
    a.project(&app, pid, Role::Viewer).await?;
    Ok(Json(sqlx::query_scalar(
        "SELECT to_jsonb(i) - 'sys_secret' || jsonb_build_object(
           'healthy_members', (SELECT count(*) FROM members m WHERE m.instance_id = i.id AND m.healthy),
           'step', (SELECT step FROM operations o WHERE o.instance_id = i.id AND o.status IN ('queued','running')))
         FROM instances i WHERE project_id = $1 AND deleted_at IS NULL ORDER BY created_at DESC").bind(pid).fetch_all(&app.db).await?))
}

fn yes() -> bool { true }
fn one() -> i32 { 1 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    name: String,
    engine: Engine,
    version: Option<String>,
    plan_id: String,
    region_id: String,
    #[serde(default = "one")]
    node_count: i32,
    #[serde(default = "one")]
    cycle_months: i32,
    #[serde(default)]
    allowed_cidrs: Vec<String>,
    #[serde(default)]
    params: Params,
    #[serde(default = "yes")]
    backup_enabled: bool,
    restore_backup_id: Option<Uuid>,
    restore_point: Option<RestorePoint>,
    #[serde(default)]
    tags: Vec<String>,
    coupon: Option<String>,
}

/// Dữ liệu của một instance PostgreSQL khác tại một thời điểm.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestorePoint { instance_id: Uuid, at: chrono::DateTime<chrono::Utc> }

pub async fn create(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>, Json(b): Json<Create>) -> Res {
    a.project(&app, pid, Role::Operator).await?;
    let info = b.engine.info();
    names::label(&b.name).map_err(bad)?;
    params::validate(b.engine, &b.params).map_err(bad)?;
    let allowed = cidrs(&b.allowed_cidrs)?;
    let tags = tags(&b.tags)?;
    if !info.node_counts.contains(&b.node_count) {
        return Err(bad(format!("Số node hợp lệ: {:?}", info.node_counts)));
    }
    if !billing::CYCLES.contains(&b.cycle_months) {
        return Err(bad("Chu kỳ thanh toán không hợp lệ"));
    }
    let plan = placement::plan(&app.db, &b.plan_id).await?.filter(|p| p.enabled && *p.engine == b.engine).ok_or_else(|| bad("Gói không hợp lệ cho engine này"))?;
    let region: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM regions WHERE id = $1 AND enabled)").bind(&b.region_id).fetch_one(&app.db).await?;
    if !region {
        return Err(bad("Vùng chưa mở"));
    }
    let mut version = b.version;
    let mut databases: Vec<String> = info.default_database.iter().map(|d| (*d).into()).collect();
    if let Some(bid) = b.restore_backup_id {
        let bk: Backup = sqlx::query_as("SELECT * FROM backups WHERE id = $1 AND project_id = $2 AND state = 'completed'").bind(bid).bind(pid).fetch_optional(&app.db).await?.ok_or(ApiError::NotFound("bản sao lưu"))?;
        if bk.engine != b.engine.as_str() {
            return Err(bad(format!("Bản sao lưu là của {}", bk.engine)));
        }
        version = version.or(Some(bk.version));
        databases = bk.databases;
    }
    let mut source = None;
    if let Some(r) = &b.restore_point {
        if b.restore_backup_id.is_some() { return Err(bad("Chỉ chọn một nguồn khôi phục")); }
        let src = check_restore(&app, pid, r.instance_id, r.at).await?;
        // Dữ liệu chép nguyên khối nên engine và phiên bản phải giống hệt nguồn.
        if *src.engine != b.engine || version.as_ref().is_some_and(|v| *v != src.version) { return Err(bad(format!("Phải dùng đúng {} {}", src.engine.as_str(), src.version))); }
        version = Some(src.version.clone());
        source = Some(src);
    }
    let version: String = sqlx::query_scalar("SELECT version FROM engine_versions WHERE engine = $1 AND enabled AND CASE WHEN $2::text IS NULL THEN is_default ELSE version = $2 END")
        .bind(b.engine.as_str()).bind(&version).fetch_optional(&app.db).await?.ok_or_else(|| bad("Phiên bản không được hỗ trợ"))?;

    let mut tx = app.db.begin().await?;
    // Khoá project để hai yêu cầu song song không cùng lọt qua hạn mức.
    let quota: i32 = sqlx::query_scalar("SELECT quota_instances FROM projects WHERE id = $1 FOR UPDATE").bind(pid).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound("project"))?;
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM instances WHERE project_id = $1 AND deleted_at IS NULL").bind(pid).fetch_one(&mut *tx).await?;
    if used >= i64::from(quota) {
        return Err(ApiError::Conflict(format!("Project đã dùng hết hạn mức {quota} instance")));
    }
    let pay_first = app.cfg.require_payment;
    let price = plan.price_vnd * i64::from(b.node_count);
    let inst: Instance = sqlx::query_as(
        "INSERT INTO instances (id, project_id, name, engine, version, plan_id, region_id, node_count, state, params, allowed_cidrs, sys_secret, backup_enabled, price_vnd, cycle_months, restore_backup_id, period_end, tags, pitr_source, pitr_time)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16, CASE WHEN $17 THEN NULL ELSE now() + make_interval(months => $15) END, $18, $19, $20) RETURNING *")
        .bind(Uuid::now_v7()).bind(pid).bind(&b.name).bind(b.engine.as_str()).bind(version).bind(&plan.id).bind(&b.region_id).bind(b.node_count)
        .bind(if pay_first { state::AWAITING_PAYMENT } else { state::PROVISIONING }).bind(sqlx::types::Json(&b.params)).bind(allowed)
        .bind(app.vault.seal(&crypto::password())).bind(b.backup_enabled && info.backups).bind(price).bind(b.cycle_months).bind(b.restore_backup_id).bind(pay_first).bind(tags).bind(source.as_ref().map(|s| s.id)).bind(b.restore_point.as_ref().map(|r| r.at))
        .fetch_one(&mut *tx).await?;
    for d in &databases {
        sqlx::query("INSERT INTO db_databases (instance_id, name) VALUES ($1,$2)").bind(inst.id).bind(d).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO db_users (instance_id, name, secret, is_primary, access, databases) VALUES ($1,$2,$3,true,'admin',$4)")
        .bind(inst.id).bind(info.default_user).bind(app.vault.seal(&crypto::password())).bind(&databases).execute(&mut *tx).await?;
    if let Some(s) = &source {
        // User của nguồn giữ nguyên mật khẩu để ứng dụng chuyển sang chỉ cần đổi địa chỉ.
        sqlx::query("INSERT INTO db_users (instance_id, name, secret, access, databases) SELECT $1, name, secret, access, databases FROM db_users WHERE instance_id = $2 AND NOT is_primary").bind(inst.id).bind(s.id).execute(&mut *tx).await?;
    }
    let percent = match b.coupon.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => billing::use_coupon(&mut tx, c, &inst).await?,
        None => 0,
    };
    billing::invoice_new(&mut tx, &app, &inst, percent).await?;
    if !pay_first {
        ops::enqueue(&mut *tx, inst.id, "provision", json!({}), &a.actor()).await?;
    }
    audit(&mut *tx, &a.actor(), "instance.create", Some(pid), Some(inst.id), json!({"name": b.name, "engine": b.engine, "plan": plan.id, "nodes": b.node_count})).await?;
    tx.commit().await?;
    Ok(Json(json!({"id": inst.id, "state": inst.state})))
}

#[derive(Deserialize)]
pub struct Quote { plan_id: String, node_count: i32, cycle_months: i32, coupon: Option<String> }
pub async fn quote(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>, Json(b): Json<Quote>) -> Res {
    a.project(&app, pid, Role::Viewer).await?;
    let plan = placement::plan(&app.db, &b.plan_id).await?.filter(|p| p.enabled).ok_or_else(|| bad("Gói không hợp lệ"))?;
    if !plan.engine.info().node_counts.contains(&b.node_count) || !billing::CYCLES.contains(&b.cycle_months) {
        return Err(bad("Số node hoặc chu kỳ không hợp lệ"));
    }
    let percent = match b.coupon.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => billing::check_coupon(&mut *app.db.acquire().await?, c, pid, plan.engine.as_str()).await?,
        None => 0,
    };
    let t = billing::total(plan.price_vnd * i64::from(b.node_count) * i64::from(b.cycle_months), percent, app.cfg.vat_percent);
    Ok(Json(json!({"list_vnd": t.subtotal + t.discount, "discount_percent": percent, "discount_vnd": t.discount, "subtotal_vnd": t.subtotal, "vat_vnd": t.vat, "total_vnd": t.subtotal + t.vat})))
}

pub async fn get(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>) -> Res {
    let i = find(&app, &a, id, Role::Viewer).await?;
    let role = a.project(&app, i.project_id, Role::Viewer).await?;
    let mut members: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(m) || jsonb_build_object('node_name', n.name, 'node_address', n.address) FROM members m JOIN nodes n ON n.id = m.node_id WHERE instance_id = $1 ORDER BY ordinal").bind(id).fetch_all(&app.db).await?;
    if !a.is_staff() {
        // Tên và địa chỉ hạ tầng chỉ dành cho nhân viên.
        for m in &mut members {
            if let Some(o) = m.as_object_mut() { for k in ["node_name", "node_address", "node_id"] { o.remove(k); } }
        }
    }
    let endpoints: Vec<Endpoint> = sqlx::query_as("SELECT * FROM endpoints WHERE instance_id = $1 ORDER BY kind DESC, ordinal").bind(id).fetch_all(&app.db).await?;
    let users: Vec<DbUser> = sqlx::query_as("SELECT * FROM db_users WHERE instance_id = $1 ORDER BY is_primary DESC, name").bind(id).fetch_all(&app.db).await?;
    let databases: Vec<String> = sqlx::query_scalar("SELECT name FROM db_databases WHERE instance_id = $1 ORDER BY name").bind(id).fetch_all(&app.db).await?;
    let op: Option<Operation> = sqlx::query_as("SELECT * FROM operations WHERE instance_id = $1 ORDER BY created_at DESC LIMIT 1").bind(id).fetch_optional(&app.db).await?;
    let host: String = sqlx::query_scalar("SELECT public_host FROM regions WHERE id = $1").bind(&i.region_id).fetch_one(&app.db).await?;
    let plan = placement::plan(&app.db, &i.plan_id).await?;
    Ok(Json(json!({"instance": i, "engine": i.engine.info(), "plan": plan, "host": host, "members": members, "endpoints": endpoints,
        "pitr": pitr::window(&app, id).await?.map(|(from, until, size)| json!({"from": from, "until": until, "size_bytes": size})),
        "users": users, "databases": databases, "operation": op.map(|o| public_op(o, a.is_staff())), "can_write": role >= Role::Operator})))
}

/// Chi tiết lỗi có thể chứa địa chỉ và log hạ tầng nên khách chỉ thấy thông báo chung.
fn public_op(mut o: Operation, staff: bool) -> Operation {
    if !staff && o.error.is_some() {
        o.error = Some("Thao tác gặp lỗi, đội vận hành đang xử lý".into());
    }
    o
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    name: Option<String>,
    allowed_cidrs: Option<Vec<String>>,
    deletion_protection: Option<bool>,
    backup_enabled: Option<bool>,
    backup_hour: Option<i32>,
    backup_retention_days: Option<i32>,
    cycle_months: Option<i32>,
    tags: Option<Vec<String>>,
}
pub async fn update(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<Update>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    if let Some(n) = &b.name { names::label(n).map_err(bad)?; }
    if b.cycle_months.is_some_and(|c| !billing::CYCLES.contains(&c)) {
        return Err(bad("Chu kỳ thanh toán không hợp lệ"));
    }
    if b.backup_enabled == Some(true) && !i.engine.info().backups {
        return Err(bad("Engine này chưa hỗ trợ sao lưu"));
    }
    let allowed = b.allowed_cidrs.as_deref().map(cidrs).transpose()?;
    let tags = b.tags.as_deref().map(tags).transpose()?;
    sqlx::query("UPDATE instances SET name = COALESCE($2, name), allowed_cidrs = COALESCE($3, allowed_cidrs), deletion_protection = COALESCE($4, deletion_protection),
                 backup_enabled = COALESCE($5, backup_enabled), backup_hour = COALESCE($6, backup_hour), backup_retention_days = COALESCE($7, backup_retention_days), cycle_months = COALESCE($8, cycle_months), tags = COALESCE($9, tags) WHERE id = $1")
        .bind(id).bind(&b.name).bind(&allowed).bind(b.deletion_protection).bind(b.backup_enabled).bind(b.backup_hour).bind(b.backup_retention_days).bind(b.cycle_months).bind(&tags).execute(&app.db).await?;
    audit(&app.db, &a.actor(), "instance.update", Some(i.project_id), Some(id), json!({"name": b.name, "allowed_cidrs": allowed, "deletion_protection": b.deletion_protection,
        "backup_enabled": b.backup_enabled, "backup_hour": b.backup_hour, "backup_retention_days": b.backup_retention_days, "cycle_months": b.cycle_months, "tags": tags})).await?;
    ok()
}

pub async fn remove(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    if i.deletion_protection {
        return Err(ApiError::Conflict("Instance đang bật chống xoá, hãy tắt trước".into()));
    }
    submit(app.db.begin().await?, &a, &i, "delete", json!({}), state::DELETING).await
}

#[derive(Deserialize, Default)]
pub struct ActionBody { target: Option<Uuid> }
pub async fn action(State(app): State<Shared>, a: Auth, Path((id, action)): Path<(Uuid, String)>, body: Option<Json<ActionBody>>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    let wrong = || ApiError::Conflict("Trạng thái hiện tại không cho phép thao tác này".into());
    match action.as_str() {
        "restart" => { must_run(&i)?; submit(app.db.begin().await?, &a, &i, "restart", json!({}), state::UPDATING).await }
        "stop" => { must_run(&i)?; submit(app.db.begin().await?, &a, &i, "stop", json!({}), state::UPDATING).await }
        "start" if i.state == state::STOPPED => submit(app.db.begin().await?, &a, &i, "start", json!({}), state::UPDATING).await,
        "failover" => {
            must_run(&i)?;
            let from: Option<Uuid> = sqlx::query_scalar("SELECT id FROM members WHERE instance_id = $1 AND role = 'primary'").bind(id).fetch_optional(&app.db).await?;
            let target = body.and_then(|b| b.target);
            let ready: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members WHERE instance_id = $1 AND role = 'replica' AND state = 'ready' AND healthy AND ($2::uuid IS NULL OR id = $2))").bind(id).bind(target).fetch_one(&app.db).await?;
            let from = from.filter(|_| ready).ok_or_else(|| ApiError::Conflict("Không có replica khoẻ để chuyển sang".into()))?;
            submit(app.db.begin().await?, &a, &i, "failover", ops::failover_payload(from, target), state::UPDATING).await
        }
        // Chạy lại thao tác thất bại gần nhất, từ bước đầu; mọi bước đều chạy lại được.
        "retry" if i.state == state::ERROR => {
            let last: (String, Value) = sqlx::query_as("SELECT kind, payload FROM operations WHERE instance_id = $1 AND status = 'failed' AND kind NOT IN ('backup','rebuild','import') ORDER BY created_at DESC LIMIT 1")
                .bind(id).fetch_optional(&app.db).await?.ok_or_else(wrong)?;
            let to = match last.0.as_str() { "provision" => state::PROVISIONING, "delete" => state::DELETING, _ => state::UPDATING };
            submit(app.db.begin().await?, &a, &i, &last.0, last.1, to).await
        }
        "start" | "retry" => Err(wrong()),
        _ => Err(ApiError::NotFound("thao tác")),
    }
}

#[derive(Deserialize)]
pub struct PlanBody { plan_id: String }
pub async fn change_plan(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<PlanBody>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    must_run(&i)?;
    let plan = placement::plan(&app.db, &b.plan_id).await?.filter(|p| p.enabled && *p.engine == *i.engine && p.id != i.plan_id).ok_or_else(|| bad("Gói không hợp lệ"))?;
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE instances SET plan_id = $2 WHERE id = $1").bind(id).bind(&plan.id).execute(&mut *tx).await?;
    billing::change_price(&mut tx, &app, &i, plan.price_vnd * i64::from(i.node_count), &format!("đổi sang gói {}", plan.id)).await?;
    let op = ops::enqueue(&mut *tx, id, "apply", json!({}), &a.actor()).await?;
    ops::set_state(&mut *tx, id, state::UPDATING, None).await?;
    audit(&mut *tx, &a.actor(), "instance.plan", Some(i.project_id), Some(id), json!({"from": i.plan_id, "to": plan.id})).await?;
    tx.commit().await?;
    Ok(Json(json!({"operation_id": op})))
}

#[derive(Deserialize)]
pub struct VersionBody { version: String }
pub async fn change_version(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<VersionBody>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    must_run(&i)?;
    if !i.engine.info().upgrade_in_place {
        return Err(bad("Engine này nâng phiên bản bằng cách nhân bản sang instance mới"));
    }
    let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM engine_versions WHERE engine = $1 AND version = $2 AND enabled)").bind(i.engine.as_str()).bind(&b.version).fetch_one(&app.db).await?;
    let parts = |v: &str| v.split('.').map(|p| p.parse().unwrap_or(0)).collect::<Vec<u32>>();
    if !known || parts(&b.version) <= parts(&i.version) {
        return Err(bad("Chỉ nâng được lên phiên bản mới hơn đang được hỗ trợ"));
    }
    sqlx::query("UPDATE instances SET version = $2 WHERE id = $1").bind(id).bind(&b.version).execute(&app.db).await?;
    submit(app.db.begin().await?, &a, &i, "apply", json!({"version": b.version}), state::UPDATING).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportBody { host: String, port: Option<u16>, user: String, password: String, database: String, target: String, #[serde(default = "yes")] tls: bool }
pub async fn import(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<ImportBody>) -> Res {
    if a.is_staff() { return Err(ApiError::Forbidden("Nhân viên không ghi vào dữ liệu của khách".into())); }
    let (c, mut tx) = live(&app, &a, id).await?;
    if !c.engine().info().databases { return Err(bad("Engine này chưa hỗ trợ chuyển dữ liệu")); }
    if !c.databases.contains(&b.target) { return Err(ApiError::NotFound("database")); }
    if [&b.host, &b.user, &b.database].iter().any(|s| s.is_empty() || s.len() > 253 || s.contains('\0')) || b.password.contains('\0') { return Err(bad("Thông tin máy chủ nguồn không hợp lệ")); }
    let src = Source { port: b.port.unwrap_or(c.engine().info().port), host: b.host.trim().into(), user: b.user, password: b.password, database: b.database, target: b.target, tls: b.tls };
    crate::alerts::resolve(&app, &src.host, src.port).await.map_err(|e| bad(format!("{e:#}")))?;
    let sealed = app.vault.seal(&serde_json::to_string(&src).map_err(anyhow::Error::from)?);
    let op = ops::enqueue(&mut *tx, id, "import", json!({"source": sealed, "target": src.target}), &a.actor()).await?;
    audit(&mut *tx, &a.actor(), "instance.import", Some(c.inst.project_id), Some(id), json!({"host": src.host, "database": src.database, "target": src.target})).await?;
    tx.commit().await?;
    Ok(Json(json!({"operation_id": op})))
}

#[derive(Deserialize)]
pub struct ScaleBody { node_count: i32 }
pub async fn scale(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<ScaleBody>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    must_run(&i)?;
    let info = i.engine.info();
    if !info.replication || !info.node_counts.contains(&b.node_count) || b.node_count == i.node_count {
        return Err(bad("Số node không hợp lệ cho engine này"));
    }
    let unit = i.price_vnd / i64::from(i.node_count);
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE instances SET node_count = $2 WHERE id = $1").bind(id).bind(b.node_count).execute(&mut *tx).await?;
    billing::change_price(&mut tx, &app, &i, unit * i64::from(b.node_count), &format!("đổi từ {} sang {} node", i.node_count, b.node_count)).await?;
    let op = ops::enqueue(&mut *tx, id, "scale", json!({}), &a.actor()).await?;
    ops::set_state(&mut *tx, id, state::UPDATING, None).await?;
    audit(&mut *tx, &a.actor(), "instance.scale", Some(i.project_id), Some(id), json!({"from": i.node_count, "to": b.node_count})).await?;
    tx.commit().await?;
    Ok(Json(json!({"operation_id": op})))
}

pub async fn set_params(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<Params>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    must_run(&i)?;
    params::validate(*i.engine, &b).map_err(bad)?;
    sqlx::query("UPDATE instances SET params = $2 WHERE id = $1").bind(id).bind(sqlx::types::Json(&b)).execute(&app.db).await?;
    submit(app.db.begin().await?, &a, &i, "apply", json!({"params": b}), state::UPDATING).await
}

#[derive(Deserialize)]
pub struct Range { hours: Option<i32> }
pub async fn metrics(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Query(q): Query<Range>) -> ApiResult<Json<Vec<Value>>> {
    find(&app, &a, id, Role::Viewer).await?;
    let hours = q.hours.unwrap_or(1).clamp(1, 168);
    // Gộp về tối đa khoảng 120 điểm mỗi node.
    Ok(Json(sqlx::query_scalar(
        "SELECT jsonb_build_object('ordinal', ordinal, 'role', role, 'ram_mb', ram_mb, 'storage_gb', storage_gb, 'points', jsonb_agg(p ORDER BY at)) FROM (
           SELECT m.ordinal, m.role, m.ram_mb, m.storage_gb, b.at, jsonb_build_object('at', b.at, 'cpu', b.cpu, 'mem', b.mem, 'disk', b.disk,
             'rx', GREATEST(b.rx - lag(b.rx) OVER w, 0) / NULLIF(EXTRACT(EPOCH FROM b.at - lag(b.at) OVER w), 0),
             'tx', GREATEST(b.tx - lag(b.tx) OVER w, 0) / NULLIF(EXTRACT(EPOCH FROM b.at - lag(b.at) OVER w), 0)) p
           FROM members m JOIN (
             SELECT member_id, date_bin(make_interval(secs => GREATEST($2 * 30, 60)), at, 'epoch') at, avg(cpu_percent) cpu, avg(mem_bytes)::bigint mem, max(disk_bytes) disk, max(net_rx) rx, max(net_tx) tx
             FROM metrics WHERE at > now() - make_interval(hours => $2) GROUP BY 1, 2) b ON b.member_id = m.id
           WHERE m.instance_id = $1 WINDOW w AS (PARTITION BY m.id ORDER BY b.at)) x GROUP BY ordinal, role, ram_mb, storage_gb ORDER BY ordinal")
        .bind(id).bind(hours).fetch_all(&app.db).await?))
}

#[derive(Deserialize)]
pub struct LogQuery { node: Option<i32> }
pub async fn logs(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Query(q): Query<LogQuery>) -> Res {
    find(&app, &a, id, Role::Operator).await?;
    let c = placement::load(&app, id).await?;
    let m = c.members.iter().find(|m| m.ordinal == q.node.unwrap_or(m.ordinal)).ok_or(ApiError::NotFound("node"))?;
    Ok(Json(json!({"node": m.ordinal, "text": c.host(m)?.logs(&m.container(), 300).await?})))
}

pub async fn operations(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>) -> ApiResult<Json<Vec<Operation>>> {
    find(&app, &a, id, Role::Viewer).await?;
    let ops: Vec<Operation> = sqlx::query_as("SELECT * FROM operations WHERE instance_id = $1 ORDER BY created_at DESC LIMIT 50").bind(id).fetch_all(&app.db).await?;
    Ok(Json(ops.into_iter().map(|o| public_op(o, a.is_staff())).collect()))
}

/// Nạp cụm để sửa user, database, topic ngay trong yêu cầu. Giữ khoá để không chồng lên nhau hay lên thao tác nền.
async fn live(app: &A, a: &Auth, id: Uuid) -> ApiResult<(Cluster, sqlx::Transaction<'static, sqlx::Postgres>)> {
    let i = find(app, a, id, Role::Operator).await?;
    must_run(&i)?;
    let mut tx = app.db.begin().await?;
    let still: Option<String> = sqlx::query_scalar("SELECT state FROM instances WHERE id = $1 FOR UPDATE NOWAIT").bind(id).fetch_optional(&mut *tx).await
        .map_err(|_| ApiError::Conflict("Instance đang có thay đổi khác, thử lại sau".into()))?;
    if still.as_deref() != Some(state::RUNNING) {
        return Err(ApiError::Conflict("Instance phải đang chạy".into()));
    }
    // Sao lưu không đụng tới user hay cấu hình nên chạy song song được.
    let busy: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM operations WHERE instance_id = $1 AND status IN ('queued','running') AND kind <> 'backup')").bind(id).fetch_one(&mut *tx).await?;
    if busy {
        return Err(ApiError::Conflict("Instance đang có thay đổi khác, thử lại sau".into()));
    }
    Ok((placement::load(app, id).await?, tx))
}

pub async fn create_database(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<NameBody>) -> Res {
    names::identifier(&b.name).map_err(bad)?;
    let (mut c, mut tx) = live(&app, &a, id).await?;
    if !c.engine().info().databases {
        return Err(bad("Engine này không có database"));
    }
    if c.databases.len() >= 100 {
        return Err(ApiError::Conflict("Tối đa 100 database mỗi instance".into()));
    }
    sqlx::query("INSERT INTO db_databases (instance_id, name) VALUES ($1,$2)").bind(id).bind(&b.name).execute(&mut *tx).await?;
    sqlx::query("UPDATE db_users SET databases = array_append(databases, $2) WHERE instance_id = $1 AND is_primary").bind(id).bind(&b.name).execute(&mut *tx).await?;
    c.create_database(&b.name).await?;
    if let Some((u, pw)) = c.users.iter_mut().find(|(u, _)| u.is_primary) {
        u.databases.push(b.name.clone());
        let (u, pw) = (u.clone(), pw.clone());
        c.apply_user(&u, &pw).await?;
    }
    audit(&mut *tx, &a.actor(), "database.create", Some(c.inst.project_id), Some(id), json!({"name": b.name})).await?;
    tx.commit().await?;
    ok()
}
#[derive(Deserialize)]
pub struct NameBody { name: String }

pub async fn drop_database(State(app): State<Shared>, a: Auth, Path((id, name)): Path<(Uuid, String)>) -> Res {
    let (c, mut tx) = live(&app, &a, id).await?;
    if !c.databases.contains(&name) {
        return Err(ApiError::NotFound("database"));
    }
    c.drop_database(&name).await?;
    sqlx::query("DELETE FROM db_databases WHERE instance_id = $1 AND name = $2").bind(id).bind(&name).execute(&mut *tx).await?;
    sqlx::query("UPDATE db_users SET databases = array_remove(databases, $2) WHERE instance_id = $1").bind(id).bind(&name).execute(&mut *tx).await?;
    audit(&mut *tx, &a.actor(), "database.drop", Some(c.inst.project_id), Some(id), json!({"name": name})).await?;
    tx.commit().await?;
    ok()
}

#[derive(Deserialize)]
pub struct NewUser { name: String, access: String, #[serde(default)] databases: Vec<String> }
pub async fn create_user(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<NewUser>) -> Res {
    names::identifier(&b.name).map_err(bad)?;
    let (mut c, mut tx) = live(&app, &a, id).await?;
    let info = c.engine().info();
    if !info.users {
        return Err(bad("vCAS chỉ có một user"));
    }
    if !info.access.contains(&b.access.as_str()) {
        return Err(bad(format!("Quyền phải là một trong: {}", info.access.join(", "))));
    }
    if let Some(d) = b.databases.iter().find(|d| !c.databases.contains(d)) {
        return Err(bad(format!("Không có database {d}")));
    }
    if info.databases && b.databases.is_empty() {
        return Err(bad("Chọn ít nhất một database"));
    }
    if c.users.len() >= 100 {
        return Err(ApiError::Conflict("Tối đa 100 user mỗi instance".into()));
    }
    let pw = crypto::password();
    let u: DbUser = sqlx::query_as("INSERT INTO db_users (instance_id, name, secret, access, databases) VALUES ($1,$2,$3,$4,$5) RETURNING *")
        .bind(id).bind(&b.name).bind(app.vault.seal(&pw)).bind(&b.access).bind(&b.databases).fetch_one(&mut *tx).await?;
    c.users.push((u.clone(), pw.clone()));
    c.apply_user(&u, &pw).await?;
    audit(&mut *tx, &a.actor(), "user.create", Some(c.inst.project_id), Some(id), json!({"name": b.name, "access": b.access, "databases": b.databases})).await?;
    tx.commit().await?;
    Ok(Json(json!({"name": b.name, "password": pw})))
}

pub async fn drop_user(State(app): State<Shared>, a: Auth, Path((id, name)): Path<(Uuid, String)>) -> Res {
    let (mut c, mut tx) = live(&app, &a, id).await?;
    let (u, _) = c.users.iter().find(|(u, _)| u.name == name).ok_or(ApiError::NotFound("user"))?;
    if u.is_primary {
        return Err(ApiError::Conflict("Không xoá được user mặc định".into()));
    }
    c.users.retain(|(u, _)| u.name != name);
    c.drop_user(&name).await?;
    sqlx::query("DELETE FROM db_users WHERE instance_id = $1 AND name = $2").bind(id).bind(&name).execute(&mut *tx).await?;
    audit(&mut *tx, &a.actor(), "user.drop", Some(c.inst.project_id), Some(id), json!({"name": name})).await?;
    tx.commit().await?;
    ok()
}

pub async fn reveal_password(State(app): State<Shared>, a: Auth, Path((id, name)): Path<(Uuid, String)>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    if a.is_staff() {
        return Err(ApiError::Forbidden("Nhân viên không xem được mật khẩu của khách".into()));
    }
    let s: String = sqlx::query_scalar("SELECT secret FROM db_users WHERE instance_id = $1 AND name = $2").bind(id).bind(&name).fetch_optional(&app.db).await?.ok_or(ApiError::NotFound("user"))?;
    audit(&app.db, &a.actor(), "user.reveal", Some(i.project_id), Some(id), json!({"name": name})).await?;
    Ok(Json(json!({"password": app.vault.open(&s)?})))
}

pub async fn reset_password(State(app): State<Shared>, a: Auth, Path((id, name)): Path<(Uuid, String)>) -> Res {
    if a.is_staff() {
        return Err(ApiError::Forbidden("Nhân viên không đổi được mật khẩu của khách".into()));
    }
    let (mut c, mut tx) = live(&app, &a, id).await?;
    let pw = crypto::password();
    let (u, slot) = c.users.iter_mut().find(|(u, _)| u.name == name).ok_or(ApiError::NotFound("user"))?;
    slot.clone_from(&pw);
    let u = u.clone();
    c.apply_user(&u, &pw).await?;
    sqlx::query("UPDATE db_users SET secret = $3 WHERE instance_id = $1 AND name = $2").bind(id).bind(&name).bind(app.vault.seal(&pw)).execute(&mut *tx).await?;
    audit(&mut *tx, &a.actor(), "user.reset_password", Some(c.inst.project_id), Some(id), json!({"name": name})).await?;
    if c.engine().family() == Family::Memcached {
        // Memcached chỉ đọc file mật khẩu khi khởi động, nên đổi mật khẩu sẽ làm trống cache.
        ops::enqueue(&mut *tx, id, "apply", json!({}), &a.actor()).await?;
        ops::set_state(&mut *tx, id, state::UPDATING, None).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"password": pw})))
}

fn need_kafka(c: &Cluster) -> ApiResult<()> {
    if c.engine().info().topics { Ok(()) } else { Err(bad("Chỉ Kafka có topic")) }
}
pub async fn topics(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>) -> Res {
    must_run(&find(&app, &a, id, Role::Viewer).await?)?;
    let c = placement::load(&app, id).await?;
    need_kafka(&c)?;
    Ok(Json(json!(c.topics().await?)))
}
#[derive(Deserialize)]
pub struct NewTopic { name: String, partitions: i32, retention_hours: i64 }
pub async fn create_topic(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<NewTopic>) -> Res {
    names::topic(&b.name).map_err(bad)?;
    if !(1..=2048).contains(&b.partitions) || !(1..=2160).contains(&b.retention_hours) {
        return Err(bad("Partition từ 1 đến 2048, thời gian giữ từ 1 đến 2160 giờ"));
    }
    let (c, tx) = live(&app, &a, id).await?;
    need_kafka(&c)?;
    c.create_topic(&b.name, b.partitions, b.retention_hours).await.map_err(|e| {
        if format!("{e:#}").contains("already exists") { ApiError::Conflict("Topic đã tồn tại".into()) } else { e.into() }
    })?;
    tx.commit().await?;
    audit(&app.db, &a.actor(), "topic.create", Some(c.inst.project_id), Some(id), json!({"name": b.name, "partitions": b.partitions})).await?;
    ok()
}
pub async fn delete_topic(State(app): State<Shared>, a: Auth, Path((id, name)): Path<(Uuid, String)>) -> Res {
    names::topic(&name).map_err(bad)?;
    let (c, tx) = live(&app, &a, id).await?;
    need_kafka(&c)?;
    c.delete_topic(&name).await?;
    tx.commit().await?;
    audit(&app.db, &a.actor(), "topic.delete", Some(c.inst.project_id), Some(id), json!({"name": name})).await?;
    ok()
}

pub async fn backup(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    must_run(&i)?;
    if !i.engine.info().backups {
        return Err(bad("Engine này chưa hỗ trợ sao lưu"));
    }
    let b = monitor::start_backup(&app, &i, "manual", &a.actor()).await?;
    audit(&app.db, &a.actor(), "backup.create", Some(i.project_id), Some(id), json!({"backup": b})).await?;
    Ok(Json(json!({"id": b})))
}
pub async fn delete_backup(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>) -> Res {
    let b: Backup = sqlx::query_as("SELECT * FROM backups WHERE id = $1").bind(id).fetch_optional(&app.db).await?.ok_or(ApiError::NotFound("bản sao lưu"))?;
    a.project(&app, b.project_id, Role::Operator).await?;
    let used: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM instances WHERE restore_backup_id = $1 AND state IN ('awaiting_payment','provisioning','error'))").bind(id).fetch_one(&app.db).await?;
    if b.state == "running" || used {
        return Err(ApiError::Conflict("Bản sao lưu đang được dùng".into()));
    }
    ops::purge_backup(&app, &b).await?;
    audit(&app.db, &a.actor(), "backup.delete", Some(b.project_id), Some(b.instance_id), json!({"backup": id})).await?;
    ok()
}
