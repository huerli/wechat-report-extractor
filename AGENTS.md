# AGENTS.md — wechat-report-extractor 子项目规范

本文件补充工作区根 `AGENTS.md`，适用于 `wechat-report-extractor` 项目。

## 架构约定

- **技术栈**：纯 Rust + Tauri v2 后端（`src-tauri/`）+ 零构建原生 HTML/CSS/ES Module 前端（`ui/`）。
- **核心模块**：
  - `src-tauri/src/models.rs`：报活记录（对齐腾讯文档 10 列）、AI 配置、腾讯文档配置与本地规则配置模型。
  - `src-tauri/src/image_slice.rs`：纯 Rust 长截图自动重叠切片与 JPEG 压缩编码。
  - `src-tauri/src/clipboard_watch.rs`：跨平台剪贴板读写与后台图片监听（`arboard`）。
  - `src-tauri/src/extractor.rs`：OpenAI 兼容视觉/文本大模型提取 + 离线本地正则规则引擎 + 跨切片去重与时间格式化。
  - `src-tauri/src/tencent_docs.rs`：腾讯文档 TSV 行生成、CSV 导出与可选 API/Webhook 推送。
  - `src-tauri/src/storage.rs`：应用配置与报活台账本地 JSON 持久化。
  - `src-tauri/src/updater.rs`：接入 `shared/toolbox-updater` 统一在线更新。
- **更新弹窗同步**：修改 `shared/toolbox-updater/ui/` 后通过 `node shared/toolbox-updater/sync-ui.mjs` 同步至 `wechat-report-extractor/ui/`。

## 静态检查

```bash
cargo check --manifest-path wechat-report-extractor/src-tauri/Cargo.toml
```
