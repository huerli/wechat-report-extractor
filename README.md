# 微信报活提取器（wechat-report-extractor）

独立运行的纯 Rust + Tauri v2 桌面工具与机器人命令行工具，合并了原微信报活图文提取器与定时增量采集器能力，不再依赖 `his-sim-tools` 轨迹分析工作台。

## 核心能力

- **桌面工作台（无参数启动或 `gui`）**：
  - 微信消息读取（Windows `wechatauto-replica` 按群/发送者/时间窗读取图文，Linux X11/剪贴板多选读取）、粘贴/拖拽截图、剪贴板自动监听、长截图重叠切片。
  - 支持离线规则提取、OpenAI 兼容 API、本地 Codex CLI 与本地 Antigravity CLI 识图与文字提取。
  - 本地可编辑报活台账、腾讯文档 OpenAPI 纯 HTTP 直写、复制 TSV、Webhook 推送与 UTF-8 BOM CSV 导出。
  - 内置「定时采集 / 机器人」配置弹窗（管理采集任务、腾讯文档 OpenAPI 授权、试运行校验与一键复制机器人命令）及统一在线更新（`toolbox-updater`）。
- **机器人 CLI（标准输出 JSON，退出码 `0`=成功 / `1`=运行失败 / `2`=参数错误）**：
  - `run`：定时增量微信采集（SQLite 游标、按「采集记录ID」查重、腾讯文档写入回读确认）
  - `extract`：从文本 / 文件 / stdin / 图片提取结构化报活记录
  - `wechat-read`：按群名、发送者与时间窗读取微信消息并提取
  - `push`：将记录直接写入腾讯文档在线表和/或 Webhook
  - `records`：本地台账查询、入库去重、同步标记、删除与 CSV/TSV/JSON 导出

## 快速启动

```powershell
# 启动桌面界面
.\start.cmd

# 查看全部机器人 CLI 参数
.\start.cmd --help
```

## 机器人调用示例

所有 CLI 子命令默认输出**单行紧凑 JSON**（加 `--pretty` 输出格式化 JSON，加 `--data-dir <目录>` 可隔离本地数据目录）。

```powershell
# 1. 增量定时采集（兼容原 wechat-report-collector 配置与脚本）
wechat-report-extractor.exe run --config .\collector.local.json --dry-run
wechat-report-extractor.exe run --config .\collector.local.json

# 2. 提取报活文本（离线规则）并保存到本地台账
wechat-report-extractor.exe extract --text "HXD3C-0123 10:30 株洲北站 调防终端黑屏重启" --save

# 3. 提取报活截图（调用已配置 AI 视觉模型）并直接写入腾讯文档在线表
wechat-report-extractor.exe extract --image .\shot1.png --image .\shot2.png --mode ai --save --push-sheet

# 4. 读取微信群最近 4 小时消息并提取（local / ai / raw）
wechat-report-extractor.exe wechat-read --chat "广铁调防群" --lookback-hours 4 --mode ai --save --push-sheet

# 5. 通过管道将提取结果直接推送到在线表或 Webhook
wechat-report-extractor.exe extract --text-file .\msg.txt | wechat-report-extractor.exe push --input - --target sheet

# 6. 本地台账查询与导出
wechat-report-extractor.exe records list --unsynced
wechat-report-extractor.exe records export --format csv --output .\reports.csv
```

## Windows 计划任务注册

```powershell
powershell -NoProfile -File .\scripts\register-task.ps1 `
  -Action Install `
  -ExePath "C:\path\to\wechat-report-extractor.exe" `
  -ConfigPath "C:\path\to\collector.local.json" `
  -IntervalMinutes 10
```

## 开发与编译检查

```powershell
cargo check --manifest-path src-tauri/Cargo.toml
node --check ui/app.js
```
