//! Đặc tả OpenAPI 3.1 của phần API dành cho khách. tests/e2e.py đối chiếu với router đang chạy.
use axum::Json;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// (method, đường dẫn, nhóm, tóm tắt, quyền, trường trong body dạng "tên:kiểu", dấu ? là không bắt buộc)
type Op = (&'static str, &'static str, &'static str, &'static str, &'static str, &'static str);
#[rustfmt::skip]
const OPS: &[Op] = &[
    ("get", "/catalog", "Danh mục", "Engine, phiên bản, gói, vùng, tham số", "", ""),
    ("get", "/ca.pem", "Danh mục", "Chứng thư CA để xác minh TLS", "", ""),
    ("get", "/me", "Tài khoản", "Tài khoản và các project token truy cập được", "viewer", ""),
    ("get", "/projects/{pid}/instances", "Instance", "Danh sách instance", "viewer", ""),
    ("post", "/projects/{pid}/instances", "Instance", "Tạo instance. restore_point gồm instance_id và at để dựng từ một thời điểm của PostgreSQL khác. Tên là duy nhất trong project nên gửi lại cùng yêu cầu trả 409 chứ không tạo trùng", "operator", "name:string engine:string plan_id:string region_id:string version:string? node_count:integer? cycle_months:integer? allowed_cidrs:string[]? params:object? backup_enabled:boolean? restore_backup_id:uuid? restore_point:object? tags:string[]? coupon:string?"),
    ("post", "/projects/{pid}/quote", "Hoá đơn", "Tính giá trước khi tạo", "viewer", "plan_id:string node_count:integer cycle_months:integer coupon:string?"),
    ("get", "/instances/{id}", "Instance", "Chi tiết, địa chỉ kết nối, user, node, thao tác gần nhất", "viewer", ""),
    ("patch", "/instances/{id}", "Instance", "Sửa tên, nhãn, IP được phép, lịch sao lưu, chống xoá", "operator", "name:string? allowed_cidrs:string[]? deletion_protection:boolean? backup_enabled:boolean? backup_hour:integer? backup_retention_days:integer? cycle_months:integer? tags:string[]?"),
    ("put", "/instances/{id}/pitr", "Sao lưu", "Bật hoặc tắt khôi phục về thời điểm bất kỳ (PostgreSQL). Khoảng khôi phục được nằm ở trường pitr của instance", "operator", "enabled:boolean"),
    ("delete", "/instances/{id}", "Instance", "Xoá instance và dữ liệu", "operator", ""),
    ("post", "/instances/{id}/actions/{action}", "Instance", "Thao tác: restart, stop, start, failover, retry", "operator", "target:uuid?"),
    ("put", "/instances/{id}/plan", "Instance", "Đổi gói", "operator", "plan_id:string"),
    ("put", "/instances/{id}/nodes", "Instance", "Đổi số node", "operator", "node_count:integer"),
    ("put", "/instances/{id}/params", "Instance", "Đặt toàn bộ tham số, dạng tên và giá trị chuỗi", "operator", "*:string"),
    ("put", "/instances/{id}/version", "Instance", "Nâng phiên bản tại chỗ (Redis, Valkey, Kafka, OpenSearch, vCAS). PostgreSQL, MySQL, MariaDB: tạo instance mới từ bản sao lưu với version mong muốn", "operator", "version:string"),
    ("post", "/instances/{id}/import", "Dữ liệu", "Chép một database từ máy chủ PostgreSQL, MySQL hoặc MariaDB bên ngoài. Bảng trùng tên ở đích bị thay", "operator", "host:string port:integer? user:string password:string database:string target:string tls:boolean?"),
    ("get", "/instances/{id}/advice", "Giám sát", "Gợi ý tối ưu", "viewer", ""),
    ("get", "/instances/{id}/operations", "Instance", "Lịch sử thao tác", "viewer", ""),
    ("get", "/instances/{id}/metrics", "Giám sát", "Số liệu theo node; ?hours=1 đến 168", "viewer", ""),
    ("get", "/instances/{id}/logs", "Giám sát", "300 dòng log gần nhất; ?node=0", "operator", ""),
    ("get", "/instances/{id}/insights", "Giám sát", "Phiên đang mở, truy vấn chậm, consumer group, index tuỳ engine", "operator", ""),
    ("delete", "/instances/{id}/sessions/{sid}", "Giám sát", "Ngắt một phiên", "operator", ""),
    ("post", "/instances/{id}/query", "Dữ liệu", "Chạy SQL hoặc một lệnh Redis bằng user của instance; tối đa 30 giây, 500 dòng", "operator", "query:string user:string? database:string?"),
    ("post", "/instances/{id}/databases", "Dữ liệu", "Tạo database", "operator", "name:string"),
    ("delete", "/instances/{id}/databases/{name}", "Dữ liệu", "Xoá database", "operator", ""),
    ("post", "/instances/{id}/users", "Dữ liệu", "Tạo user, trả về mật khẩu", "operator", "name:string access:string databases:string[]?"),
    ("delete", "/instances/{id}/users/{name}", "Dữ liệu", "Xoá user", "operator", ""),
    ("get", "/instances/{id}/users/{name}/password", "Dữ liệu", "Đọc mật khẩu", "operator", ""),
    ("post", "/instances/{id}/users/{name}/password", "Dữ liệu", "Sinh mật khẩu mới", "operator", ""),
    ("get", "/instances/{id}/topics", "Kafka", "Danh sách topic", "viewer", ""),
    ("post", "/instances/{id}/topics", "Kafka", "Tạo topic", "operator", "name:string partitions:integer retention_hours:integer"),
    ("delete", "/instances/{id}/topics/{name}", "Kafka", "Xoá topic", "operator", ""),
    ("get", "/projects/{pid}/backups", "Sao lưu", "Bản sao lưu của project", "viewer", ""),
    ("post", "/instances/{id}/backups", "Sao lưu", "Sao lưu ngay", "operator", ""),
    ("delete", "/backups/{id}", "Sao lưu", "Xoá bản sao lưu", "operator", ""),
    ("get", "/backups/{id}/files/{file}", "Sao lưu", "Tải file; tên file nằm trong trường objects của bản sao lưu", "operator", ""),
    ("get", "/projects/{pid}/alerts", "Cảnh báo", "Kênh nhận, quy tắc và cảnh báo gần đây", "viewer", ""),
    ("post", "/projects/{pid}/alerts/channels", "Cảnh báo", "Thêm kênh webhook (url), telegram (token, chat_id) hoặc email (email của thành viên)", "operator", "name:string kind:string url:string? token:string? chat_id:string? email:string?"),
    ("delete", "/projects/{pid}/alerts/channels/{id}", "Cảnh báo", "Xoá kênh nhận", "operator", ""),
    ("post", "/projects/{pid}/alerts/channels/{id}/test", "Cảnh báo", "Gửi tin thử", "operator", ""),
    ("post", "/projects/{pid}/alerts/rules", "Cảnh báo", "Thêm quy tắc; metric: cpu, memory, disk, lag, connections, down, backup", "operator", "metric:string threshold:number? for_minutes:integer? instance_id:uuid?"),
    ("delete", "/projects/{pid}/alerts/rules/{id}", "Cảnh báo", "Xoá quy tắc", "operator", ""),
    ("get", "/projects/{pid}/metrics", "Giám sát", "Số liệu mới nhất theo định dạng Prometheus", "viewer", ""),
    ("get", "/projects/{pid}/invoices", "Hoá đơn", "Hoá đơn của project", "viewer", ""),
    ("get", "/projects/{pid}/invoices.csv", "Hoá đơn", "Toàn bộ hoá đơn dạng CSV", "viewer", ""),
    ("get", "/projects/{pid}/costs", "Hoá đơn", "Chi phí tháng theo instance, engine, nhãn và số đã trả 12 tháng gần nhất", "viewer", ""),
    ("get", "/announcements", "Tài khoản", "Thông báo bảo trì, sự cố đang hiệu lực", "viewer", ""),
    ("get", "/projects/{pid}/audit.csv", "Tài khoản", "Nhật ký dạng CSV, tối đa 50.000 dòng gần nhất", "viewer", ""),
    ("get", "/projects/{pid}/audit", "Tài khoản", "Nhật ký thao tác", "viewer", ""),
];

fn schema(t: &str) -> Value {
    match t {
        "string[]" => json!({"type": "array", "items": {"type": "string"}}),
        "uuid" => json!({"type": "string", "format": "uuid"}),
        t => json!({"type": t}),
    }
}

static DOC: LazyLock<Value> = LazyLock::new(|| {
    let mut paths = json!({});
    for (method, path, tag, summary, role, body) in OPS {
        let params: Vec<Value> = path.split('/').filter_map(|p| p.strip_prefix('{')?.strip_suffix('}'))
            .map(|n| json!({"name": n, "in": "path", "required": true, "schema": schema(if matches!(n, "pid" | "id") { "uuid" } else { "string" })})).collect();
        let mut op = json!({"tags": [tag], "summary": summary, "parameters": params, "responses": {
            "200": {"description": "Thành công"}, "default": {"description": "Lỗi", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}}}});
        if role.is_empty() { op["security"] = json!([]); } else { op["x-role"] = json!(role); }
        if !body.is_empty() {
            let s = if let Some(t) = body.strip_prefix("*:") { json!({"type": "object", "additionalProperties": schema(t)}) } else {
                let (mut props, mut req) = (json!({}), vec![]);
                for f in body.split(' ') {
                    let (name, t) = f.split_once(':').unwrap_or((f, "string"));
                    if !t.ends_with('?') { req.push(name); }
                    props[name] = schema(t.trim_end_matches('?'));
                }
                json!({"type": "object", "properties": props, "required": req})
            };
            op["requestBody"] = json!({"required": true, "content": {"application/json": {"schema": s}}});
        }
        paths[path][method] = op;
    }
    json!({
        "openapi": "3.1.0",
        "info": {"title": "HiTechCloud vDB API", "version": env!("CARGO_PKG_VERSION"), "description": "Gửi API token của project ở header Authorization: Bearer. Thao tác trên instance chạy nền: đọc GET /instances/{id} tới khi operation.status là succeeded hoặc failed. Giới hạn 1200 yêu cầu mỗi phút; vượt mức trả 429 kèm Retry-After."},
        "servers": [{"url": "/api/v1"}],
        "security": [{"token": []}],
        "components": {
            "securitySchemes": {"token": {"type": "http", "scheme": "bearer"}},
            "schemas": {"Error": {"type": "object", "properties": {"error": {"type": "string"}, "message": {"type": "string"}}, "required": ["error", "message"]}}
        },
        "paths": paths
    })
});

pub async fn spec() -> Json<&'static Value> {
    Json(&DOC)
}
