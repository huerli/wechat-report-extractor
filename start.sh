#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
cargo build --profile release-fast --manifest-path src-tauri/Cargo.toml
exec ./src-tauri/target/release-fast/wechat-report-extractor "$@"
