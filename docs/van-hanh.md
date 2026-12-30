# Vận hành

## Thành phần

Một chương trình `vdb-server` có ba vai trò, chọn bằng `VDB_ROLES`:

- `api`: REST API và giao diện web. Chạy được nhiều bản sau cân bằng tải.
- `worker`: điều phối và giám sát. Chạy được nhiều bản, mỗi lúc chỉ một bản giám sát.
- `gateway`: nhận kết nối của khách ở cổng 20000–29999, lọc IP rồi chuyển tới đúng node. Mỗi vùng cần ít nhất một bản, chọn vùng bằng `VDB_GATEWAY_REGIONS`.

Trạng thái nằm trong một PostgreSQL riêng (metadata). Cơ sở dữ liệu của khách chạy trong container trên các node Docker.

## Cài đặt

1. Chép `deploy/vdb.env.example` thành `deploy/vdb.env` và điền. Tạo khoá chính:

   ```bash
   openssl rand -hex 32
   ```

   Cất bản sao `VDB_MASTER_KEY` ở nơi khác. Mất khoá này là mất mọi mật khẩu đã lưu và CA.
2. Tạo `deploy/.env` có dòng `META_PASSWORD=…`, rồi chạy:

   ```bash
   docker compose -f deploy/docker-compose.yml up -d --build
   ```
3. Đặt Nginx hoặc Caddy có TLS trước cổng 8080. Proxy phải thêm `X-Forwarded-For`.
4. Mở cổng 20000–29999 từ Internet tới máy chạy gateway.
5. Sao lưu PostgreSQL metadata hằng ngày. Dữ liệu này không nằm trong lịch sao lưu của khách.

## SSO

Tạo hai ứng dụng OIDC trên IAM, một cho khách và một cho nhân viên. Redirect URI của cả hai là `<VDB_PUBLIC_URL>/api/v1/auth/callback`. Nhân viên cần role `vdb-admin` (toàn quyền) hoặc `vdb-viewer` (chỉ xem); đổi tên role bằng `VDB_STAFF_ADMIN_ROLES` và `VDB_STAFF_VIEWER_ROLES`. Nhân viên không đọc được mật khẩu, câu lệnh hay bản sao lưu của khách.

## Thêm node

Mỗi node là một máy Linux có Docker 25 trở lên, mở API qua mTLS. Quyền vào Docker API tương đương root nên chỉ cho máy điều phối kết nối tới.

1. Tạo CA và chứng thư cho Docker theo [hướng dẫn của Docker](https://docs.docker.com/engine/security/protect-access/).
2. Chép `ca.pem`, `cert.pem`, `key.pem` của phía client vào `/etc/vdb/nodes/<tên node>/` trên máy điều phối, cho uid 10001 đọc được.
3. Trên node, đặt `vm.max_map_count=262144` và giới hạn `nofile` từ 65536 (OpenSearch cần). Đặt thêm `net.ipv4.ip_local_reserved_ports=31000-39999` để hệ điều hành không lấy mất cổng dành cho instance.
4. Tường lửa: cổng Docker (2376) chỉ nhận máy điều phối. Cổng 31000–39999 chỉ nhận gateway, máy điều phối và các node khác.
5. Khai báo node ở trang quản trị, **Máy chủ**, với endpoint `tcp://<ip>:2376`.

Muốn giới hạn dung lượng đĩa thật sự, đặt `/var/lib/docker` trên XFS gắn với tuỳ chọn `pquota` và đánh dấu ô **Docker trên XFS có pquota** của node. Không bật thì gói chỉ là con số để cảnh báo.

Nên có từ ba node mỗi vùng. `VDB_REQUIRE_ANTI_AFFINITY=true` từ chối tạo khi không đủ máy để tách các node của một instance.

## Thanh toán

Với `VDB_REQUIRE_PAYMENT=true`, instance chỉ được tạo sau khi hoá đơn đầu tiên được trả. Hoá đơn gia hạn quá hạn `VDB_GRACE_DAYS` ngày thì instance tạm ngưng, trả xong tự mở lại.

Hệ thống thu tiền báo đã trả bằng:

```bash
curl -X POST -H "Authorization: Bearer $VDB_BILLING_TOKEN" -H "Content-Type: application/json" -d '{"invoice_id":"…","reference":"mã giao dịch"}' https://vdb.hitechcloud.vn/api/v1/admin/billing/paid
```

Mã giảm giá quản lý ở trang quản trị, áp dụng cho hoá đơn đầu tiên của instance, mỗi project dùng một mã một lần.

## Khi có sự cố

- Node chính hỏng được phát hiện sau khoảng 30 giây, rồi replica lên thay. Sao chép là bất đồng bộ nên vài giao dịch cuối có thể mất.
- Instance một node không có dự phòng: máy hỏng thì chờ máy chạy lại, hoặc khôi phục từ bản sao lưu.
- Thao tác lỗi hiện ở trang quản trị, **Thao tác**, kèm nút thử lại.
- Tắt tự chuyển đổi khi bảo trì lớn: `VDB_AUTO_FAILOVER=false`.

## Khôi phục PostgreSQL về thời điểm

Khách bật ở tab Sao lưu, instance khởi động lại một lần. Từ đó PostgreSQL cất từng file WAL vào `vdb-wal` trong volume, máy điều phối gom lên `VDB_BACKUP_URL` mỗi phút và chụp một bản nền mỗi 24 giờ, đều nằm dưới `pitr/<instance>/`.

- Dữ liệu mới nhất khôi phục được trễ khoảng một phút so với hiện tại.
- Thời gian giữ theo `backup_retention_days` của instance, kho giữ thêm tối đa một ngày cho bản nền đầu.
- Kho sao lưu hỏng thì WAL nằm lại trong ổ đĩa của khách và chiếm chỗ. Cột `pitr_error` của bảng `instances` ghi lỗi gần nhất, tab Sao lưu cũng hiện lỗi này.
- Chuỗi WAL bị thiếu một đoạn thì máy điều phối tự chụp bản nền mới. Khoảng bị thiếu không chọn để khôi phục được.
- Khôi phục luôn tạo instance mới, cùng phiên bản với nguồn, không ghi đè instance cũ.

## Email

| Biến | Ý nghĩa |
| --- | --- |
| `VDB_SMTP_URL` | `smtps://user:mật-khẩu@smtp.example.com:465`, hoặc `smtp://…:587?tls=required`. Trống thì không gửi thư |
| `VDB_MAIL_FROM` | Địa chỉ gửi, mặc định `HiTechCloud vDB <no-reply@hitechcloud.vn>` |

Ký tự đặc biệt trong mật khẩu phải viết dạng phần trăm (`@` thành `%40`). Thư chờ nằm trong bảng `mails`, gửi lại tối đa 8 lần trong khoảng 2 giờ rồi bỏ. Tên miền gửi cần có SPF và DKIM.

## Giới hạn hiện tại

- Khôi phục về thời điểm bất kỳ chỉ có cho PostgreSQL. MySQL và MariaDB khôi phục về bản sao lưu.
- Kafka và OpenSearch chưa có sao lưu và chưa thêm bớt node được khi đang chạy.
- Chưa có provider Terraform (dùng `vdb apply`) và OpenSearch Dashboards.
- `VDB_ALLOW_PRIVATE_TARGETS=true` tắt kiểm tra địa chỉ nội bộ của webhook và máy chủ nguồn khi chuyển dữ liệu, chỉ dùng để phát triển.

## Giấy phép engine

Redis 7.2 là bản cuối theo BSD. Redis 8 dùng RSALv2, SSPLv1 hoặc AGPLv3 nên được khai báo sẵn nhưng tắt, chờ bộ phận pháp lý duyệt. Valkey giữ BSD và là lựa chọn nên dùng cho khách mới.
