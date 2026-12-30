//! Gợi ý tối ưu dựa trên cấu hình, số liệu 7 ngày và thống kê của engine.
use super::instances::find;
use crate::{Shared, auth::{Auth, Role}, error::*, placement};
use axum::{Json, extract::{Path, State}};
use serde_json::{Value, json};
use uuid::Uuid;
use vdb_core::state;

/// level: canh_bao (nên xử lý) hoặc goi_y.
fn item(v: &mut Vec<Value>, level: &str, title: String, detail: &str) {
    v.push(json!({"level": level, "title": title, "detail": detail}));
}

pub async fn get(State(app): State<Shared>, a: Auth, Path(id): Path<Uuid>) -> ApiResult<Json<Vec<Value>>> {
    let i = find(&app, &a, id, Role::Viewer).await?;
    let info = i.engine.info();
    let mut v = vec![];
    let (w, g) = ("canh_bao", "goi_y");
    #[derive(sqlx::FromRow)]
    struct Use { points: i64, cpu: Option<f64>, mem: Option<f64>, disk: Option<f64> }
    // Lấy node bận nhất; p95 để một đợt tăng ngắn không làm sai kết luận.
    let u: Use = sqlx::query_as("SELECT COALESCE(max(n), 0)::bigint points, max(cpu) cpu, max(mem) mem, max(disk) disk FROM (
        SELECT count(*) n, percentile_cont(0.95) WITHIN GROUP (ORDER BY x.cpu_percent / m.vcpu)::float8 cpu, percentile_cont(0.95) WITHIN GROUP (ORDER BY x.mem_bytes / 10485.76 / m.ram_mb)::float8 mem,
          (max(x.disk_bytes) FILTER (WHERE x.at > now() - interval '1 hour') / 10737418.24 / NULLIF(m.storage_gb, 0))::float8 disk
        FROM members m JOIN metrics x ON x.member_id = m.id WHERE m.instance_id = $1 AND x.at > now() - interval '7 days' GROUP BY m.id) q").bind(id).fetch_one(&app.db).await?;
    if let Some(d) = u.disk.filter(|d| *d > 80.0) { item(&mut v, w, format!("Đĩa đã dùng {d:.0}%"), "Đổi sang gói lớn hơn hoặc xoá bớt dữ liệu trước khi đầy."); }
    // Cần ít nhất một ngày số liệu mới kết luận về cỡ gói.
    if u.points > 1400 {
        let (cpu, mem) = (u.cpu.unwrap_or(0.0), u.mem.unwrap_or(0.0));
        if cpu > 80.0 { item(&mut v, w, format!("CPU thường xuyên ở mức {cpu:.0}%"), "Đổi sang gói nhiều vCPU hơn, hoặc tối ưu các truy vấn tốn thời gian nhất."); }
        else if cpu < 10.0 && mem < 30.0 { item(&mut v, g, "Gói đang lớn hơn nhu cầu".into(), "CPU dưới 10% và RAM dưới 30% trong phần lớn thời gian. Có thể đổi sang gói nhỏ hơn."); }
        if mem > 92.0 { item(&mut v, w, format!("RAM thường xuyên ở mức {mem:.0}%"), "Đổi sang gói nhiều RAM hơn để tránh bị hệ điều hành dừng tiến trình."); }
    }
    if i.allowed_cidrs.iter().any(|c| c.to_string().ends_with("/0")) { item(&mut v, w, "Mọi địa chỉ IP đều kết nối được".into(), "Chỉ cho phép IP của máy chủ ứng dụng."); }
    if info.replication && i.node_count == 1 { item(&mut v, g, "Chỉ có một node".into(), "Thêm replica để tự chuyển đổi khi node hỏng."); }
    if info.backups && !i.backup_enabled { item(&mut v, w, "Chưa bật sao lưu tự động".into(), "Bật ở tab Sao lưu."); }
    if !i.deletion_protection { item(&mut v, g, "Chưa bật chống xoá".into(), "Bật ở tab Cài đặt nếu đây là dữ liệu thật."); }
    let alerts: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM alert_rules WHERE project_id = $1 AND (instance_id IS NULL OR instance_id = $2)) AND EXISTS (SELECT 1 FROM alert_channels WHERE project_id = $1)").bind(i.project_id).bind(id).fetch_one(&app.db).await?;
    if !alerts { item(&mut v, g, "Chưa có cảnh báo".into(), "Thêm quy tắc và kênh nhận ở trang Cảnh báo."); }
    if i.state == state::RUNNING && !a.is_staff() {
        match tokio::time::timeout(std::time::Duration::from_secs(20), async { placement::load(&app, id).await?.advice().await }).await {
            Ok(Ok(more)) => for (warn, title, detail) in more { item(&mut v, if warn { w } else { g }, title, detail); },
            Ok(Err(e)) => tracing::warn!(instance = %id, "gợi ý tối ưu: {e:#}"),
            Err(_) => tracing::warn!(instance = %id, "gợi ý tối ưu: quá thời gian"),
        }
    }
    v.sort_by_key(|x| x["level"] != w);
    Ok(Json(v))
}
