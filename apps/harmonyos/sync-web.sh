#!/bin/sh
# Build giao diện và chép vào ứng dụng. Chạy trước khi build bằng DevEco Studio hoặc hvigorw.
set -eu
cd "$(dirname "$0")"
(cd ../../web && npx vite build --mode native)
rm -rf entry/src/main/resources/rawfile/web
cp -R ../../web/dist/native entry/src/main/resources/rawfile/web
