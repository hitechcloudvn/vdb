<p align="center"><img src="images/banner-vi.png" alt="HiTechCloud vDB"></p>

# Showcase: HiTechCloud vDB

[English](SHOWCASE.md) · **Tiếng Việt** · [Về README](../../README.vi.md)

Cơ sở dữ liệu đám mây khách tự tạo, tự sao lưu, tự nâng cấu hình, với tám loại engine.

Tải về: [PowerPoint](vdb-vi.pptx) · [PDF](vdb-vi.pdf)

## Vì sao nên làm thành dịch vụ

| Trước đây | Với dự án này |
| --- | --- |
| Mỗi nhóm tự cài, tự vá cơ sở dữ liệu của mình | Engine, phiên bản và tham số lấy từ một danh mục chung |
| Có sao lưu nhưng chưa ai khôi phục thử | Khôi phục hoặc nhân bản thành instance mới ngay trên web |
| Cơ sở dữ liệu lỡ mở ra Internet | Bắt buộc TLS, mỗi instance có danh sách IP được phép kết nối |

## Khách hàng có gì

<img src="images/features-vi.png" alt="Tám engine; Replica và tự chuyển đổi; Sao lưu và khôi phục; Công cụ trên web; Cảnh báo và số liệu; Project và hoá đơn">

## Hình ảnh thực tế

**Tạo instance: chọn engine, gói và xem giá**

<img src="../../docs/presentation/images/shot-create.png" alt="Tạo instance: chọn engine, gói và xem giá">

**Thông tin kết nối của một instance PostgreSQL mẫu**

<img src="../../docs/presentation/images/shot-instance.png" alt="Thông tin kết nối của một instance PostgreSQL mẫu">

**Tổng quan cho nhân viên khi chạy thử**

<img src="../../docs/presentation/images/shot-admin.png" alt="Tổng quan cho nhân viên khi chạy thử">

## Chuyện gì xảy ra khi tạo instance

<img src="images/flow-vi.png" alt="Chọn engine và gói → Bộ điều phối chọn node → Container khởi động → Gateway mở cổng → Giám sát tiếp quản">

## Bố cục mã nguồn

| Thành phần | Nhiệm vụ |
| --- | --- |
| crates/server | API, điều phối, giám sát, gateway TCP; Rust với axum, sqlx, bollard |
| crates/cli | Dòng lệnh vdb |
| crates/core | Engine, tham số, quy tắc đặt tên dùng chung cho máy chủ và dòng lệnh |
| web | Trang khách hàng và trang quản trị, React và Vite |
| apps/tauri | Ứng dụng Windows, macOS, Linux, Android, iOS |
| apps/harmonyos | Ứng dụng HarmonyOS viết bằng ArkTS |

## Chạy thử trên một máy

1. Cài Rust, Node 22 trở lên, pnpm và Docker
2. Chạy cơ sở dữ liệu của hệ thống, dựng web rồi chạy máy chủ
3. Đăng nhập thử, vào /admin/ thêm máy của bạn làm node
4. Tạo một instance rồi kết nối bằng client chính thức

```bash
# metadata database for a local trial
docker run -d --name vdb-meta -p 127.0.0.1:5499:5432 \
  -e POSTGRES_PASSWORD=dev -e POSTGRES_DB=vdb postgres:17-alpine

# web, then server (deploy/dev.env is for trials only)
pnpm -C web install --frozen-lockfile && pnpm -C web build
set -a; . deploy/dev.env; set +a
cargo run -p vdb-server

# http://localhost:8080 customers, /admin/ staff
```

## Giới hạn hiện tại

- **Sao chép bất đồng bộ.** Khi tự chuyển đổi có thể mất những lần ghi cuối. Phát hiện node hỏng mất khoảng 30 giây.
- **Khôi phục về một thời điểm.** Chỉ PostgreSQL khôi phục được về đúng giây bất kỳ.
- **Kafka và OpenSearch.** Hai engine này chưa có sao lưu và chưa đổi được quy mô.
- **Cấu hình chạy thử không an toàn.** deploy/dev.env có khoá công khai và đăng nhập không mật khẩu. Không dùng cho môi trường thật.

## Xem trước bài giới thiệu

[<img src="images/deck-vi.png" alt="Xem trước bài giới thiệu">](vdb-vi.pdf)
