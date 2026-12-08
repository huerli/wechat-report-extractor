@echo off
setlocal
cd /d "%~dp0"
if "%~1"=="" (
  cargo build --profile release-fast --manifest-path src-tauri\Cargo.toml || exit /b 1
  start "" "%~dp0src-tauri\target\release-fast\wechat-report-extractor.exe"
  exit /b 0
)
cargo run --profile release-fast --manifest-path src-tauri\Cargo.toml -- %*
exit /b %errorlevel%
