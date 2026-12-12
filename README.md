# 微信报活提取器（wechat-report-extractor）

独立运行的纯 Rust + Tauri v2 桌面工具与机器人命令行工具，合并了原微信报活图文提取器与定时增量采集器能力，不再依赖 `his-sim-tools` 轨迹分析工作台。

## 核心能力

首次使用请参阅[中文使用指南](docs/使用指南.md)，按步骤完成报活提取、车号核对、在线填表、多表同步和机器人定时采集。

- **桌面工作台（无参数启动或 `gui`）**：
  - 微信消息读取（Windows `wechatauto-replica` 按群/发送者/时间窗读取图文，Linux X11/剪贴板多选读取）、粘贴/拖拽截图、剪贴板自动监听、长截图重叠切片。
  - 支持离线规则提取、OpenAI 兼容 API、本地 Codex CLI 与本地 Antigravity CLI 识图与文字提取。
  - 本地可编辑报活台账、**免 OpenAPI 内置网页直写在线表**（腾讯文档 / 金山文档等，登录一次持久化 Cookie，GUI 与 CLI 共用；可选配置腾讯文档 OpenAPI 纯 HTTP 通道）、复制 TSV、Webhook 推送与 UTF-8 BOM CSV 导出。
  - 内置「定时采集 / 机器人」配置弹窗（管理采集任务、一键「登录在线表」、可选 OpenAPI 授权、试运行校验与一键复制机器人命令）及统一在线更新（`toolbox-updater`）。
- **机器人 CLI（标准输出 JSON，退出码 `0`=成功 / `1`=运行失败 / `2`=参数错误）**：
  - `settings`：查看桌面端保存的群名、发送者数量、当前服务节点、自动核实开关及在线表等配置摘要
  - `verify`、`loco-search`、`clean-locos`：核实车号和设备版本、搜索候选机车、本地清洗车号
  - `parse-register`、`sheet-sync`：按操作筛选登记表、预览及执行桌面端已保存的多表同步任务
  - `login`：打开内置窗口扫码登录在线表格，持久化登录态供 GUI 与所有 CLI 子命令复用（无需腾讯文档 OpenAPI 权限）
  - `run`：定时增量微信采集（SQLite 游标、按「采集记录ID」查重、在线表写入回读确认，无 OpenAPI 自动走内置网页）
  - `extract`：从文本 / 文件 / stdin / 图片提取结构化报活记录
  - `wechat-read`：按群名、发送者与时间窗读取微信消息并提取
  - `push`：将记录直接写入在线表（自动免 OpenAPI 网页直写或 OpenAPI）和/或 Webhook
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

桌面端保存设置后，CLI 每次调用都会读取这些设置。通常无需再填群名、发送者、服务节点和在线表。提取时按桌面端开关自动核实，纯离线调用请加 `--no-verify`。机器人核实并同步的步骤见[使用指南](docs/使用指南.md#常用机器人命令)。

```powershell
# 0. 无 OpenAPI 权限首次登录在线表（登录一次即可持久化登录态，GUI 与 CLI 共用）
wechat-report-extractor.exe login --url "https://docs.qq.com/sheet/..."

# 1. 增量定时采集（兼容原 wechat-report-collector 配置与脚本；未配 OpenAPI 自动走内置网页）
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
  -IntervalMinutes 60
```

## 开发与编译检查

```powershell
cargo check --manifest-path src-tauri/Cargo.toml
node --check ui/app.js
```
