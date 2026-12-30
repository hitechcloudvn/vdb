#!/bin/bash
# Build APK và AAB cho Android. Cần ANDROID_HOME, NDK_HOME và Java 17 trở lên.
# Muốn ký để phát hành: đặt ANDROID_KEYSTORE (file), ANDROID_KEY_ALIAS, ANDROID_KEYSTORE_PASSWORD.
set -euo pipefail
cd "$(dirname "$0")"
npm ci --silent
[ -d gen/android ] || npx tauri android init --ci
# Phiên đăng nhập nằm trong bộ nhớ ứng dụng, không cho sao lưu lên đám mây của thiết bị.
m=gen/android/app/src/main/AndroidManifest.xml
grep -q allowBackup "$m" || sed -i.bak 's/<application/<application android:allowBackup="false"/' "$m"
npx tauri android build --ci --apk --aab --target aarch64 armv7 "$@"
out=gen/android/app/build/outputs
if [ -n "${ANDROID_KEYSTORE:-}" ]; then
  bt=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
  "$bt/zipalign" -f -p 4 $out/apk/universal/release/app-universal-release-unsigned.apk $out/aligned.apk
  "$bt/apksigner" sign --ks "$ANDROID_KEYSTORE" --ks-key-alias "$ANDROID_KEY_ALIAS" --ks-pass env:ANDROID_KEYSTORE_PASSWORD --out $out/hitechcloud-vdb.apk $out/aligned.apk
  jarsigner -keystore "$ANDROID_KEYSTORE" -storepass:env ANDROID_KEYSTORE_PASSWORD $out/bundle/universalRelease/app-universal-release.aab "$ANDROID_KEY_ALIAS" >/dev/null
fi
find $out -name '*.apk' -o -name '*.aab'
