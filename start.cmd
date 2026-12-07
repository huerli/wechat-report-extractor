@echo off
cd /d "%~dp0"
cargo build --profile release-fast --manifest-path src-tauri\Cargo.toml || exit /b 1
start "" "%~dp0src-tauri\target\release-fast\wechat-report-extractor.exe" %*
