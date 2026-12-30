# API và dòng lệnh

## REST API

Tạo API token ở trang **Thành viên và token**. Token thuộc một project và có quyền *chỉ xem* hoặc *vận hành*.

```bash
curl -H "Authorization: Bearer $VDB_TOKEN" https://vdb.hitechcloud.vn/api/v1/me
```

Danh sách đầy đủ nằm ở trang **REST API** trong portal và ở `/api/v1/openapi.json` (OpenAPI 3.1). File này nạp được vào Postman hoặc dùng để sinh SDK.

- **Thao tác chạy nền.** Lệnh thay đổi instance trả lời ngay. Đọc `GET /instances/{id}` tới khi `operation.status` là `succeeded` hoặc `failed`.
- **Lỗi** luôn có dạng `{"error": "mã", "message": "nội dung"}`.
- **Gửi lại an toàn.** Tên instance là duy nhất trong project nên gửi lại yêu cầu tạo sẽ nhận 409, không tạo trùng.
- **Giới hạn** 1200 yêu cầu mỗi phút cho mỗi token và mỗi IP. Vượt mức nhận 429 kèm `Retry-After`. Mỗi tiến trình API đếm riêng.

### Bảng lệnh

`POST /instances/{id}/query` chạy bằng user của instance nên quyền do engine quyết định. Mỗi lần gọi là một kết nối mới, tối đa 30 giây và 500 dòng cho mỗi câu lệnh. Nội dung câu lệnh không được ghi vào nhật ký. Lệnh MySQL quá 30 giây bị ngắt kết nối phía API nhưng có thể còn chạy trong engine; xem và ngắt ở tab **Phiên và truy vấn**.

### Chuyển dữ liệu

`POST /instances/{id}/import` chép một database từ máy chủ ngoài. Máy chủ nguồn phải có địa chỉ công cộng. Theo dõi ở `GET /instances/{id}/operations`.

- PostgreSQL nạp trong một giao dịch: lỗi giữa chừng thì đích không đổi. Extension ở nguồn phải là loại user thường được tạo.
- MySQL và MariaDB nạp từng bảng: lỗi giữa chừng thì đích có thể thiếu, chạy lại là đủ.
- Không chép user, quyền và publication. Dữ liệu ghi vào nguồn sau khi bắt đầu không được chép.

### Nâng phiên bản

`PUT /instances/{id}/version` nâng tại chỗ Redis, Valkey, Kafka, OpenSearch và vCAS, không hạ lại được. PostgreSQL, MySQL và MariaDB: sao lưu, rồi tạo instance mới với `restore_backup_id` và `version` mong muốn.

### Khôi phục về thời điểm

Bật bằng `PUT /instances/{id}/pitr` với `{"enabled": true}` (chỉ PostgreSQL, instance khởi động lại một lần). Khi trường `pitr` của `GET /instances/{id}` có `from` và `until` thì tạo instance mới với:

```json
{"name": "don-hang-truoc-su-co", "engine": "postgresql", "plan_id": "postgresql-standard", "region_id": "HCM-01", "restore_point": {"instance_id": "…", "at": "2027-01-31T08:30:00+07:00"}}
```

User của instance cũ được giữ cùng mật khẩu, riêng `vdbadmin` có mật khẩu mới.

### Webhook cảnh báo

Mỗi tin là một `POST` JSON:

```json
{"event": "alert.opened", "text": "don-hang: RAM 96%, vượt ngưỡng 95%", "metric": "memory", "value": 96.2, "threshold": 95, "instance_id": "…", "instance_name": "don-hang", "engine": "postgresql", "project_id": "…", "at": "2026-01-01T00:00:00Z"}
```

`event` là `alert.opened`, `alert.closed` hoặc `test`. Header `X-VDB-Signature` bằng `sha256=` cộng HMAC-SHA256 của phần thân với khoá nhận lúc tạo kênh. Tin gửi lỗi được thử lại 5 lần trong khoảng nửa giờ.

### Prometheus

Tạo token *chỉ xem* rồi lấy số liệu ở `/api/v1/projects/{project}/metrics`. Trang **REST API** có sẵn đoạn cấu hình. Số liệu cập nhật mỗi phút.

## Dòng lệnh

```bash
cargo install --path crates/cli
```

```bash
vdb login
```

Ví dụ:

```bash
vdb create don-hang --engine postgresql --plan postgresql-starter --region HCM-01 --allow 203.0.113.7
```

```bash
vdb query don-hang "SELECT count(*) FROM don"
```

```bash
VDB_SOURCE_PASSWORD=… vdb import don-hang --host db.example.com --user postgres --db cu
```

```bash
vdb connect don-hang
```

`vdb --help` liệt kê mọi lệnh. Thêm `--json` để dùng trong script. `VDB_TOKEN` và `VDB_SERVER` thay được cho bước đăng nhập.

### Khai báo bằng file

```yaml
# vdb.yaml
instances:
  - name: don-hang
    engine: postgresql
    plan: postgresql-standard
    region: HCM-01
    version: "17"
    nodes: 2
    allow: [203.0.113.10, 198.51.100.0/24]
    params: { work_mem: 8192 }
    tags: [env:prod, nhom:ban-hang]
    backup: { enabled: true, hour: 19, keep_days: 14 }  # giờ UTC
    pitr: true
    protect: true
    databases: [shop]
```

```bash
vdb apply -f vdb.yaml --dry-run
```

```bash
vdb apply -f vdb.yaml
```

Lệnh tìm instance theo tên, tạo cái chưa có và sửa phần khác với file. Trường không ghi trong file được giữ nguyên. Lệnh không bao giờ xoá instance hay database, kể cả khi bạn bỏ chúng khỏi file. Đổi gói, số node hoặc phiên bản có thể ngắt kết nối và phát sinh hoá đơn, nên hãy xem trước bằng `--dry-run`.
