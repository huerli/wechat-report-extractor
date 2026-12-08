#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if [ "$#" -eq 0 ]; then
  cargo build --profile release-fast --manifest-path src-tauri/Cargo.toml
  exec ./src-tauri/target/release-fast/wechat-report-extractor
fi
exec cargo run --profile release-fast --manifest-path src-tauri/Cargo.toml -- "$@"
