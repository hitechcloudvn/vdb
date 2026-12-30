# HiTechCloud vDB

Nền tảng Cloud Database: khách tự tạo và quản lý PostgreSQL, MySQL, MariaDB, Redis, Valkey, Kafka, OpenSearch và vCAS (Memcached) qua web, ứng dụng, dòng lệnh hoặc REST API.

| Phần | Vị trí | Công nghệ |
|---|---|---|
| Máy chủ: API, điều phối, giám sát, gateway TCP | `crates/server` | Rust, axum, sqlx, bollard |
| Dòng lệnh `vdb` | `crates/cli` | Rust, clap |
| Engine, tham số, quy tắc đặt tên dùng chung | `crates/core` | Rust |
| Trang khách hàng và trang quản trị | `web` | React, Vite |
| Ứng dụng Windows, macOS, Linux, Android, iOS | `apps/tauri` | Tauri 2 |
| Ứng dụng HarmonyOS | `apps/harmonyos` | ArkTS |

## Tính năng

- Tạo, đổi gói, thêm bớt node, dừng, khởi động lại, đổi tham số
- Primary và replica cho PostgreSQL, MySQL, MariaDB, Redis, Valkey; tự chuyển đổi khi node chính hỏng; cổng riêng cho replica chỉ đọc
- Cụm 3 node cho Kafka và OpenSearch
- TLS bắt buộc với CA riêng, danh sách IP được phép, user theo quyền
- Sao lưu theo lịch, tải về, khôi phục hoặc nhân bản thành instance mới
- Bảng lệnh SQL và Redis trên web, danh sách phiên và truy vấn chậm, ngắt phiên, độ trễ consumer Kafka, danh sách index OpenSearch
- Chuyển dữ liệu từ máy chủ PostgreSQL, MySQL, MariaDB bên ngoài; nâng phiên bản engine; gợi ý tối ưu
- Khôi phục PostgreSQL về đúng giây bất kỳ
- Khai báo instance bằng file YAML với `vdb apply`
- Cảnh báo qua webhook, Telegram và email, số liệu cho Prometheus
- Nhãn, chi phí theo nhóm, tải CSV
- REST API kèm đặc tả OpenAPI tại `/api/v1/openapi.json`
- Project nhiều thành viên với ba mức quyền, API token, nhật ký thao tác
- Hoá đơn trả trước, gia hạn, tạm ngưng khi quá hạn, mã giảm giá

## Chạy thử trên máy

Cần Rust, Node 22 trở lên, pnpm và Docker.

```bash
docker run -d --name vdb-meta -p 127.0.0.1:5499:5432 -e POSTGRES_PASSWORD=vdb -e POSTGRES_DB=vdb postgres:17-alpine
```

```bash
pnpm -C web install --frozen-lockfile && pnpm -C web build
```

```bash
set -a; . deploy/dev.env; set +a; cargo run -p vdb-server
```

Mở `http://localhost:8080` cho khách, `http://localhost:8080/admin/` cho nhân viên. `deploy/dev.env` bật đăng nhập thử không mật khẩu, không dùng cho môi trường thật.

## Kiểm thử

```bash
cargo test --workspace
```

```bash
python3 tests/e2e.py
```

`tests/e2e.py` tạo instance thật trên Docker và kết nối qua gateway bằng client chính thức. Thêm tên để chỉ chạy một phần, ví dụ `python3 tests/e2e.py valkey canhbao`. `tests/auth.py` kiểm luồng SSO với một máy chủ OIDC giả.

## Tài liệu

- [Vận hành](docs/van-hanh.md): cài đặt, thêm node, SSO, sao lưu, thanh toán, giới hạn hiện tại
- [API và dòng lệnh](docs/api.md)
- [Build và ký ứng dụng](docs/ung-dung.md)

## Giấy phép

[Apache License 2.0](LICENSE). Giấy phép không bao gồm quyền dùng tên và logo HiTechCloud. Các engine cơ sở dữ liệu và thư viện đi kèm theo giấy phép riêng của từng dự án.
