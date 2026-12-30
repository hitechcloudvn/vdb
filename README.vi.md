<p align="center"><img src="docs/presentation/images/banner-vi.png" alt="HiTechCloud vDB: Cơ sở dữ liệu đám mây khách tự tạo, tự sao lưu, tự nâng cấu hình, với tám loại engine"></p>

# HiTechCloud vDB

[English](README.md) · **Tiếng Việt**

HiTechCloud vDB là nền tảng Cloud Database. Khách tự tạo và quản lý PostgreSQL, MySQL, MariaDB, Redis, Valkey, Kafka, OpenSearch và vCAS (Memcached) qua web, ứng dụng, dòng lệnh hoặc REST API. Nền tảng chạy từng instance trên các node Docker của bạn, đặt sau gateway có TLS, sao lưu và tự chuyển sang replica khi node chính hỏng.

**Showcase**: [tính năng, luồng xử lý, thành phần](docs/presentation/SHOWCASE.vi.md) · **Bài giới thiệu**: [PowerPoint](docs/presentation/vdb-vi.pptx), [PDF](docs/presentation/vdb-vi.pdf)

<p align="center"><img src="docs/presentation/images/features-vi.png" alt="Khách hàng có gì: Tám engine; Replica và tự chuyển đổi; Sao lưu và khôi phục; Công cụ trên web; Cảnh báo và số liệu; Project và hoá đơn"></p>

<p align="center">
<img src="docs/presentation/images/shot-create.png" width="32%" alt="Tạo instance: chọn engine, gói và xem giá">
<img src="docs/presentation/images/shot-instance.png" width="32%" alt="Thông tin kết nối của một instance PostgreSQL mẫu">
<img src="docs/presentation/images/shot-admin.png" width="32%" alt="Tổng quan cho nhân viên khi chạy thử">
</p>

## Cách hoạt động

<p align="center"><img src="docs/presentation/images/flow-vi.png" alt="Chọn engine và gói → Bộ điều phối chọn node → Container khởi động → Gateway mở cổng → Giám sát tiếp quản"></p>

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
docker run -d --name vdb-meta -p 127.0.0.1:5499:5432 -e POSTGRES_PASSWORD=dev -e POSTGRES_DB=vdb postgres:17-alpine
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

## Tài liệu dự án

[Chính sách bảo mật](SECURITY.md) · [Đóng góp](CONTRIBUTING.md) · [Quy tắc ứng xử](CODE_OF_CONDUCT.md) · [Hỗ trợ](SUPPORT.md) · [Nhật ký thay đổi](CHANGELOG.md)
