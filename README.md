# 微信报活提取器（wechat-report-extractor）

## 快速开始

在项目目录中运行对应脚本。需要 Rust、Cargo 和平台对应的 Tauri v2 编译依赖，Cargo 会获取缺少的构建依赖并用 `release-fast` 编译。

Windows

```powershell
# 启动桌面界面
.\start.cmd

# 查看全部机器人 CLI 参数
.\start.cmd --help
```

Linux / macOS

```bash
# 启动桌面界面
./start.sh

# 查看全部机器人 CLI 参数
./start.sh --help
```

关闭主窗口可退出桌面端。在终端运行的机器人命令可按 `Ctrl+C` 停止。

Linux 已加载 NVIDIA 驱动时，桌面界面、`login` 打开的在线表扫码窗口和后台网页写表使用的隐藏 WebView 都默认禁用 WebKitGTK 的 DMA-BUF。可用 `WEBKIT_DISABLE_DMABUF_RENDERER=0 ./start.sh` 恢复默认渲染行为，并按需附加机器人参数。

## 核心能力

微信报活提取器是独立运行的 Rust + Tauri v2 桌面工具与机器人命令行工具，合并了原微信报活图文提取器与定时增量采集器能力，不再依赖 `his-sim-tools` 轨迹分析工作台。

首次使用请参阅[中文使用指南](docs/使用指南.md)，按步骤完成报活提取、车号核对、在线填表、多表同步和机器人定时采集。

多表同步和本机聊天助手可共用[腾讯文档 MCP 连接](docs/使用指南.md#多表同步与聊天共用腾讯文档连接)。用 `tencent-docs-login` 打开授权窗口，用 `tencent-docs-mcp` 启动标准输入输出服务。同步任务按需选择连接方式。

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
  - `wechat-notify` 可单独核实个人收件人并发送定时报活统计，不运行多表同步或写表。
  - `push`：将记录直接写入在线表（自动免 OpenAPI 网页直写或 OpenAPI）和/或 Webhook
  - `records`：本地台账查询、入库去重、同步标记、删除与 CSV/TSV/JSON 导出

## Windows 个人报活通知

使用本机已有的 Windows 微信、提取器的微信读取环境和 `wechatauto-replica`（已验证版本 1.3.0.3）。将绑定保存在当前用户的 `%LOCALAPPDATA%\dev.toolbox.wechat-report-extractor\report-notify\recipient.json`，不要放进项目、自动化提示词或日志。文件为 UTF-8 JSON，包含 `wechatId` 和 `binding` 两个字符串。前者是对方微信号，后者为登录账号内部 ID、收件人内部 ID、微信号按顺序以单个 NUL 字节连接后对 UTF-8 字节计算的 SHA-256 小写十六进制值。只使用与登录进程对应的通讯录中微信号全等且个人会话唯一的记录建立绑定。切换账号或更换收件人需重新核实。

- `wechat-notify --check` 只读检查当前登录账号、微信号和个人会话，不打开聊天窗口。
- `wechat-notify --dry-run` 从标准输入读统计 JSON，检查收件人并返回预览，不占用发送时段。
- `wechat-notify --send` 接收相同输入，仅在北京时间工作日 12、20 点或周末 23 点所在小时内发送当轮结果。需要桌面可交互。只能使用固定绑定，不接受 `--data-dir`、任意消息或收件人参数。

```powershell
'{"from":"2026-12-15T19:55","to":"2026-12-16T12:00","verified":0,"added":0,"duplicate":0,"written":0,"review":0,"issues":[]}' | wechat-report-extractor.exe wechat-notify --dry-run
```

`from`、`to` 均为北京时间。按核实、新增、重复、实写、待复核填非负整数，无法确认的填 `null` 并在 `issues` 中列出原因。可用类别有 `read`、`coverage`、`image`、`verify`、`dedup`、`target`、`preflight`、`save`、`write`、`readback`、`timeout` 和 `other`。不传原文、图片、链接或凭据。

每个时段最多一次发送尝试。仅当指定会话出现由自己发出的新消息且摘要逐字相符才返回 `sent`，本地回读无法证明对方已读。`duplicate` 表示该时段已确认过，本次未重发。超时、中断、未确认或被拦截时，请在 Orca 报告状态并人工核对，不要改用其他通道或重试。绑定目录中的时段状态文件只保存阶段，保留 90 天。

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

## 定时只读核对原表

将任务的程序路径设为包含 `sheet-check` 的新版可执行文件，确认 `--help` 列出此命令。沿用桌面端的在线表配置和同一 Windows 用户的登录态。使用网页登录时需保持用户桌面会话可用，登录过期时手动运行 `login`。已有的 `register-task.ps1` 调用增量采集 `run`，可能写表，不用于只读任务。

```powershell
# 无输入时仅检查表头、表尾和关键列计数
& $exe sheet-check --sheet-target $target
# 用上次人工核实的最后一条描述所在行作为下限，示例中的行号按原表调整
& $exe sheet-check --sheet-target $target --min-last-row 1503 --input C:\reports\batch.json
```

`--sheet-target` 接受已保存目标的名称或 ID，省略时跟随当前默认目标。定时任务建议固定目标。输入为 UTF-8 的记录数组，或包含 `records`、`result.records` 的对象，可用 `--input -` 从标准输入读取。只输出统计和从 1 起算的行号、输入序号，不发送通知、不写表、不标记同步、不推进采集游标。

- 先检查退出码为 0 且 JSON 的 `ok` 为真。读取失败、表尾低于下限或关键列全空时，停止后续处理。表尾下限仅用于检测明显缩短，无法证明中间行全部加载。
- `duplicate` 表示车号、车次、发生日和描述经格式归一后唯一命中，见 `matchedRows`。忽略时分秒、地点、空白和句末句号，同日多次相同故障仍需人工区分。
- `review` 表示多行命中、三项相同、原表缺少车号或车次但另一个编号及日期相同，或同批存在相似项，见 `reviewRows` 和 `earlierInputs`。`incomplete` 表示输入缺项或日期不可解析。`no_match` 仅表示没有达到匹配条件，改写的描述和原表缺项可能漏匹配。任何结果都不自动触发追加或覆盖。

## 开发与编译检查

```powershell
cargo check --manifest-path src-tauri/Cargo.toml
node --check ui/app.js
```
