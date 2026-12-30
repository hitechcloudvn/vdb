//! Khôi phục về thời điểm, chi phí, xuất CSV, thông báo.
use super::{audit, instances::{find, must_run, submit}};
use crate::{Shared, auth::{Auth, Role, StaffAdmin, Staff}, error::*, pitr};
use axum::{Json, extract::{Path, State}, http::header, response::{IntoResponse, Response}};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vdb_core::{Family, names, state};

type Res = ApiResult<Json<Value>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pitr { enabled: bool }
pub async fn set_pitr(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>, Json(b): Json<Pitr>) -> Res {
    let i = find(&app, &a, id, Role::Operator).await?;
    must_run(&i)?;
    if i.engine.family() != Family::Postgres { return Err(bad("Chỉ PostgreSQL khôi phục được về thời điểm bất kỳ")); }
    if i.pitr_enabled == b.enabled { return Ok(Json(json!({"operation_id": null}))); }
    if b.enabled {
        // Nhật ký cũ có khoảng trống nên phải dọn xong mới bắt đầu chuỗi mới.
        let dirty: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pitr_bases WHERE instance_id = $1) OR EXISTS (SELECT 1 FROM pitr_wal WHERE instance_id = $1)").bind(id).fetch_one(&app.db).await?;
        if dirty { return Err(ApiError::Conflict("Đang dọn dữ liệu của lần bật trước, thử lại sau vài phút".into())); }
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE instances SET pitr_enabled = $2, pitr_until = NULL, pitr_error = NULL WHERE id = $1").bind(id).bind(b.enabled).execute(&mut *tx).await?;
    submit(tx, &a, &i, "apply", json!({"pitr": b.enabled}), state::UPDATING).await
}

/// Kiểm tra nguồn và thời điểm khách chọn khi tạo instance. Trả về phiên bản phải dùng.
pub async fn check_restore(app: &super::A, project: Uuid, source: Uuid, at: DateTime<Utc>) -> ApiResult<crate::models::Instance> {
    let src = crate::placement::instance(&app.db, source).await?.filter(|i| i.project_id == project && i.state != state::DELETED && i.state != state::DELETING).ok_or(ApiError::NotFound("instance nguồn"))?;
    let (from, until, _) = pitr::window(app, source).await?.ok_or_else(|| bad("Instance nguồn chưa có dữ liệu để khôi phục về thời điểm"))?;
    if at < from || at > until {
        return Err(bad(format!("Thời điểm phải từ {} đến {}", from.to_rfc3339(), until.to_rfc3339())));
    }
    if pitr::base_for(app, source, at).await?.is_none() { return Err(bad("Nhật ký quanh thời điểm này bị thiếu một đoạn, hãy chọn thời điểm khác")); }
    Ok(src)
}

pub async fn costs(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> Res {
    a.project(&app, pid, Role::Viewer).await?;
    let mut v: Value = sqlx::query_scalar(
        "WITH i AS (SELECT * FROM instances WHERE project_id = $1 AND deleted_at IS NULL AND state <> 'awaiting_payment')
         SELECT jsonb_build_object(
          'monthly_vnd', (SELECT COALESCE(sum(price_vnd), 0)::bigint FROM i),
          'by_instance', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', id, 'name', name, 'engine', engine, 'plan_id', plan_id, 'node_count', node_count, 'tags', tags, 'price_vnd', price_vnd, 'cycle_months', cycle_months, 'period_end', period_end) ORDER BY price_vnd DESC, name), '[]') FROM i),
          'by_engine', (SELECT COALESCE(jsonb_object_agg(engine, s), '{}') FROM (SELECT engine, sum(price_vnd)::bigint s FROM i GROUP BY 1) x),
          'by_tag', (SELECT COALESCE(jsonb_object_agg(t, s), '{}') FROM (SELECT t, sum(price_vnd)::bigint s FROM i, unnest(tags) t GROUP BY 1) x),
          'unpaid_vnd', (SELECT COALESCE(sum(total_vnd), 0)::bigint FROM invoices WHERE project_id = $1 AND status = 'unpaid'),
          'paid_by_month', (SELECT COALESCE(jsonb_agg(jsonb_build_object('month', to_char(m, 'YYYY-MM'), 'total_vnd', COALESCE(s, 0)) ORDER BY m), '[]')
             FROM generate_series(date_trunc('month', now() AT TIME ZONE 'Asia/Ho_Chi_Minh') - interval '11 months', date_trunc('month', now() AT TIME ZONE 'Asia/Ho_Chi_Minh'), interval '1 month') m
             LEFT JOIN (SELECT date_trunc('month', paid_at AT TIME ZONE 'Asia/Ho_Chi_Minh') pm, sum(total_vnd)::bigint s FROM invoices WHERE project_id = $1 AND status = 'paid' GROUP BY 1) p ON p.pm = m))").bind(pid).fetch_one(&app.db).await?;
    v["vat_percent"] = json!(app.cfg.vat_percent);
    Ok(Json(v))
}

/// Bảng tính coi ô bắt đầu bằng = + - @ là công thức nên thêm dấu nháy phía trước.
fn cell(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}
fn csv(name: &str, head: &str, rows: Vec<Vec<String>>) -> Response {
    // BOM để Excel nhận đúng tiếng Việt.
    let mut out = format!("\u{feff}{head}\r\n");
    for r in rows { out += &r.iter().map(|c| cell(c)).collect::<Vec<_>>().join(","); out += "\r\n"; }
    ([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))], out).into_response()
}
pub async fn invoices_csv(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Response> {
    a.project(&app, pid, Role::Viewer).await?;
    let v: Vec<crate::models::Invoice> = sqlx::query_as("SELECT * FROM invoices WHERE project_id = $1 ORDER BY number DESC").bind(pid).fetch_all(&app.db).await?;
    Ok(csv("hoa-don.csv", "so,noi_dung,trang_thai,tu,den,han_tra,truoc_vat,giam_gia,vat,tong,ngay_tra,ma_giao_dich", v.into_iter().map(|v| vec![
        format!("VDB-{}", v.number), v.description, v.status, v.period_start.to_rfc3339(), v.period_end.to_rfc3339(), v.due_at.to_rfc3339(), v.subtotal_vnd.to_string(), v.discount_vnd.to_string(),
        v.vat_vnd.to_string(), v.total_vnd.to_string(), v.paid_at.map(|d| d.to_rfc3339()).unwrap_or_default(), v.payment_ref.unwrap_or_default()]).collect()))
}
pub async fn audit_csv(State(app): State<Shared>, a: Auth, Path(pid): Path<Uuid>) -> ApiResult<Response> {
    a.project(&app, pid, Role::Viewer).await?;
    type Row = (DateTime<Utc>, String, String, Option<String>, Value);
    let v: Vec<Row> = sqlx::query_as(
        "SELECT l.at, l.actor, l.action, i.name, l.detail FROM audit_log l LEFT JOIN instances i ON i.id = l.instance_id WHERE l.project_id = $1 ORDER BY l.id DESC LIMIT 50000").bind(pid).fetch_all(&app.db).await?;
    Ok(csv("nhat-ky.csv", "thoi_diem,nguoi_thuc_hien,thao_tac,instance,chi_tiet", v.into_iter().map(|(at, who, what, i, d)| vec![at.to_rfc3339(), who, what, i.unwrap_or_default(), d.to_string()]).collect()))
}

const ANNOUNCEMENTS: &str = "SELECT to_jsonb(x) FROM announcements x";
pub async fn announcements(State(app): State<Shared>, _: Auth) -> ApiResult<Json<Vec<Value>>> {
    Ok(Json(sqlx::query_scalar(sqlx::AssertSqlSafe(format!("{ANNOUNCEMENTS} WHERE now() BETWEEN starts_at AND ends_at ORDER BY level DESC, starts_at DESC LIMIT 5"))).fetch_all(&app.db).await?))
}
pub async fn all_announcements(State(app): State<Shared>, _: Staff) -> ApiResult<Json<Vec<Value>>> {
    Ok(Json(sqlx::query_scalar(sqlx::AssertSqlSafe(format!("{ANNOUNCEMENTS} ORDER BY ends_at DESC LIMIT 200"))).fetch_all(&app.db).await?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Announcement { level: String, title: String, #[serde(default)] body: String, starts_at: Option<DateTime<Utc>>, ends_at: DateTime<Utc> }
pub async fn announce(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Json(b): Json<Announcement>) -> Res {
    let title = b.title.trim();
    if title.is_empty() || title.chars().count() > 120 || b.body.chars().count() > 1000 { return Err(bad("Tiêu đề từ 1 đến 120 ký tự, nội dung tối đa 1000 ký tự")); }
    if !["info", "warning"].contains(&b.level.as_str()) { return Err(bad("Mức phải là info hoặc warning")); }
    let start = b.starts_at.unwrap_or_else(Utc::now);
    if b.ends_at <= start { return Err(bad("Thời điểm kết thúc phải sau lúc bắt đầu")); }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO announcements (id, level, title, body, starts_at, ends_at) VALUES ($1,$2,$3,$4,$5,$6)").bind(id).bind(&b.level).bind(title).bind(b.body.trim()).bind(start).bind(b.ends_at).execute(&app.db).await?;
    audit(&app.db, &a.actor(), "announcement.create", None, None, json!({"title": title})).await?;
    Ok(Json(json!({"id": id})))
}
pub async fn unannounce(State(app): State<Shared>, StaffAdmin(a): StaffAdmin, Path(id): Path<Uuid>) -> Res {
    let r = sqlx::query("DELETE FROM announcements WHERE id = $1").bind(id).execute(&app.db).await?;
    if r.rows_affected() == 0 { return Err(ApiError::NotFound("thông báo")); }
    audit(&app.db, &a.actor(), "announcement.delete", None, None, json!({"id": id})).await?;
    Ok(Json(json!({"ok": true})))
}

/// Nhãn dạng `env:prod`, viết thường, tối đa 10 nhãn.
pub fn tags(list: &[String]) -> ApiResult<Vec<String>> {
    let mut out: Vec<String> = list.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
    out.sort();
    out.dedup();
    if out.len() > 10 { return Err(bad("Tối đa 10 nhãn mỗi instance")); }
    for t in &out { names::label(t).map_err(bad)?; if t.chars().count() > 40 || t.contains(',') { return Err(bad("Nhãn dài tối đa 40 ký tự và không chứa dấu phẩy")); } }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::cell;
    #[test]
    fn csv_cells() {
        assert_eq!(cell("=1+1"), "'=1+1");
        assert_eq!(cell("a,\"b\""), "\"a,\"\"b\"\"\"");
        assert_eq!(cell("Tiếng Việt"), "Tiếng Việt");
    }
}
