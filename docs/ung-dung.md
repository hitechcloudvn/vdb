# Build và ký ứng dụng

Mọi ứng dụng dùng chung giao diện trong `web`, build bằng `vite build --mode native`. Địa chỉ máy chủ mặc định là `https://vdb.hitechcloud.vn`, đổi được ở màn hình đăng nhập. Ứng dụng đăng nhập bằng trình duyệt của máy rồi quay lại qua liên kết `vn.hitechcloud.vdb://`.

Trước khi build: `pnpm -C web install --frozen-lockfile`.

| Nền tảng | Máy cần có | Lệnh, chạy trong `apps/tauri` sau `npm ci` |
|---|---|---|
| Linux | Linux, `libwebkit2gtk-4.1-dev` | `npx tauri build -b deb,rpm` |
| Windows | Windows | `npx tauri build` |
| macOS | macOS, Xcode | `npx tauri build --target universal-apple-darwin` |
| Android | JDK 17+, Android SDK và NDK | `./android.sh` |
| iOS | macOS, Xcode, tài khoản Apple Developer | `npx tauri ios init`, rồi `npx tauri ios build` |
| HarmonyOS | DevEco Studio | xem dưới |

`.github/workflows/apps.yml` build Windows, macOS, Linux, Android và iOS (máy mô phỏng) khi gắn thẻ `v*`, khi pull request sửa `apps`, hoặc chạy tay.

## Ký để phát hành

- **Android:** đặt `ANDROID_KEYSTORE`, `ANDROID_KEY_ALIAS`, `ANDROID_KEYSTORE_PASSWORD` trước khi chạy `android.sh`. Trên GitHub là secret `ANDROID_KEYSTORE_BASE64` cùng hai tên sau. Mất keystore là không cập nhật được ứng dụng đã phát hành.
- **macOS:** các secret `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`.
- **iOS:** đặt `APPLE_DEVELOPMENT_TEAM` và đăng nhập tài khoản trong Xcode.
- **Windows:** cần chứng thư ký mã; chưa ký thì SmartScreen cảnh báo khi cài.

## HarmonyOS

1. Chạy `apps/harmonyos/sync-web.sh` để chép giao diện.
2. Mở `apps/harmonyos` bằng DevEco Studio.
3. Vào **Project Structure → Signing Configs**, đăng nhập tài khoản Huawei để tạo chứng thư.
4. Chọn **Build → Build Hap(s)/APP(s)**.
