# AGENTS.md — wechat-report-extractor

本规范补充根目录 `AGENTS.md`，适用于独立的微信报活提取与采集器项目（合并原 `wechat-report-extractor` 与 `wechat-report-collector`）。

## 1. 架构与接口约定

- **单二进制双模式**：无参数或 `gui` 启动纯 Rust + Tauri v2 桌面界面；传入子命令（`run` / `extract` / `wechat-read` / `push` / `records`）以无头 CLI 模式运行，stdout 输出结构化 JSON，退出码 `0`=成功、`1`=运行失败、`2`=参数错误。
- **独立运行**：不依赖 `his-sim-tools` 源码或窗口；在线表写入统一走内置 `src-tauri/src/qqdocs.rs` 腾讯文档 OpenAPI。
- **共享更新器**：通过 `shared/toolbox-updater` 接入在线更新，更新源为 `https://64.81.112.231:9443/wechat-report-extractor/latest.json`，前端弹窗通过 `node shared/toolbox-updater/sync-ui.mjs` 同步。

## 2. 编译检查与规范

- Rust 编译检查：`cargo check --manifest-path src-tauri/Cargo.toml`
- 前端语法检查：`node --check ui/app.js`
- 严禁在仓库中保留单元测试文件或 `#[cfg(test)]` 模块；临时验证脚本需在临时目录执行后删除。
- 严禁提交任何本机配置、密钥、令牌、采集进度数据库或消息样本（如 `*.local.json`、`*.status.json`、`*.dry-run.json`、`*.sqlite`、`records.json`、`settings.json`）。
- 每次功能或缺陷改动验证通过后，同步更新 `docs/releases/UNRELEASED.md` 并立即提交本仓库与上级子模块指针。
