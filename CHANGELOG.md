# Thay đổi

## Chưa phát hành

- Mã nguồn theo giấy phép Apache-2.0

## 0.3.0

- Khôi phục PostgreSQL về thời điểm bất kỳ (PITR): dựng instance mới với dữ liệu tại đúng giây đã chọn
- Email: thư mời thành viên, hoá đơn mới, nhắc hạn trả, kênh cảnh báo qua email
- `vdb apply -f`: khai báo instance bằng file YAML, xem trước bằng `--dry-run`
- Nhãn cho instance, lọc theo nhãn, trang chi phí theo engine, nhãn và tháng
- Tải hoá đơn và nhật ký dạng CSV
- Thông báo bảo trì do quản trị đăng, hiện ở đầu portal

## 0.2.0

Bản đầu tiên được phát hành.

- Tám dịch vụ: PostgreSQL, MySQL, MariaDB, Redis, Valkey, Kafka, OpenSearch, vCAS
- Portal khách hàng, trang quản trị, dòng lệnh `vdb`, ứng dụng cho máy tính và điện thoại
- REST API kèm đặc tả OpenAPI 3.1, giới hạn tần suất, trang tài liệu trong portal
- Bảng lệnh SQL và Redis trên web, danh sách phiên, truy vấn chậm, ngắt phiên, độ trễ consumer Kafka
- Cảnh báo qua webhook và Telegram, số liệu Prometheus
- Chuyển dữ liệu từ PostgreSQL, MySQL, MariaDB bên ngoài
- Nâng phiên bản engine, nhân bản instance, tải bản sao lưu
- Gợi ý tối ưu theo cấu hình, số liệu và thống kê của engine
- Mã giảm giá, hoá đơn trả trước, tạm ngưng và mở lại theo thanh toán
