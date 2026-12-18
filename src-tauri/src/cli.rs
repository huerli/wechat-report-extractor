use crate::{
    collector, extractor,
    models::{
        sort_records_by_acquired_then_occurred, ExtractionResult, FaultRecord, ImageInput,
        WechatAiItem,
    },
    platform_client, qqdocs, report_config, sheet_webview,
    storage::{default_local_data_dir, Storage},
    tencent_docs, wechatauto,
};
use base64::Engine;
use chrono::{Duration as ChronoDuration, Local, Utc};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::ExitCode,
};

mod notify;
mod reports;

struct CliError {
    code: u8,
    message: String,
}

impl CliError {
    fn usage(msg: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: msg.into(),
        }
    }
    fn runtime(msg: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: msg.into(),
        }
    }
}

type CliResult<T> = std::result::Result<T, CliError>;

pub fn run_cli(args: &[String]) -> ExitCode {
    let mut pretty = false;
    let mut data_dir: Option<PathBuf> = None;
    let mut rest: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pretty" => {
                pretty = true;
                i += 1;
            }
            "--data-dir" => {
                let Some(val) = args.get(i + 1) else {
                    return emit_error("cli", pretty, CliError::usage("缺少 --data-dir 参数值。"));
                };
                data_dir = Some(PathBuf::from(val));
                i += 2;
            }
            _ => {
                rest.push(args[i].clone());
                i += 1;
            }
        }
    }

    let Some(cmd) = rest.first().map(String::as_str) else {
        print_help();
        return ExitCode::SUCCESS;
    };

    match cmd {
        "--help" | "-h" | "help" => {
            print_help();
            return ExitCode::SUCCESS;
        }
        "--version" | "-V" => {
            println!("wechat-report-extractor {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "run" => {
            return cmd_run(&rest[1..], pretty, data_dir.as_deref());
        }
        "login" => {
            return cmd_login(&rest[1..], pretty);
        }
        _ => {}
    }

    let sub_args = &rest[1..];
    let result = match cmd {
        "settings" | "config" | "loco-search" | "check" | "sheet-sync" =>
            reports::inspect(cmd, sub_args, data_dir.as_deref(), pretty),
        "verify" | "clean-locos" | "parse-register" =>
            reports::batch(cmd, sub_args, data_dir.as_deref(), pretty),
        "extract" => cmd_extract(sub_args, data_dir.as_deref(), pretty),
        "wechat-read" => cmd_wechat_read(sub_args, data_dir.as_deref(), pretty),
        "wechat-notify" => notify::run(sub_args, data_dir.as_deref()),
        "sheet-check" => cmd_sheet_check(sub_args, data_dir.as_deref(), pretty),
        "push" => cmd_push(sub_args, data_dir.as_deref(), pretty),
        "records" => cmd_records(sub_args, data_dir.as_deref()),
        other => Err(CliError::usage(format!(
            "未知子命令：{other}。运行 --help 查看全部机器人 CLI 用法。"
        ))),
    };

    match result {
        Ok(val) => {
            let envelope = json!({
                "ok": true,
                "command": cmd,
                "at": Utc::now(),
                "result": val,
            });
            print_json(&envelope, pretty);
            ExitCode::SUCCESS
        }
        Err(err) => emit_error(cmd, pretty, err),
    }
}

fn emit_error(cmd: &str, pretty: bool, err: CliError) -> ExitCode {
    let envelope = json!({
        "ok": false,
        "command": cmd,
        "at": Utc::now(),
        "error": err.message,
    });
    print_json(&envelope, pretty);
    ExitCode::from(err.code)
}

fn print_json(val: &Value, pretty: bool) {
    if pretty {
        println!(
            "{}",
            serde_json::to_string_pretty(val).unwrap_or_else(|_| val.to_string())
        );
    } else {
        println!("{val}");
    }
}

pub fn print_help() {
    println!(
        r#"wechat-report-extractor {}
微信报活提取与采集器（桌面工作台 + 机器人 CLI）

用法:
  wechat-report-extractor settings [show]   查看共用配置摘要（不输出密码、令牌或在线表链接）
  wechat-report-extractor check ai | check endpoint [节点名]
  wechat-report-extractor loco-search <车号或尾号> [--endpoint 节点名]
  wechat-report-extractor verify (--input <JSON路径|-> | --ids <id,...> | --unsynced | --all | --loco <车号>) [选项]
  wechat-report-extractor clean-locos (--input <JSON路径|-> | --ids <id,...> | --unsynced | --all) [--save]
  wechat-report-extractor parse-register <登记表文件路径> [--operation <操作>]... [--save] [--verify]
  wechat-report-extractor sheet-check [--input <文件|->] [--sheet-target <名称|ID>] [--min-last-row <行号>]  只读查重
  wechat-report-extractor sheet-sync list | sheet-sync preview <任务ID> | sheet-sync run <任务ID>
  wechat-report-extractor tencent-docs-login  打开腾讯文档授权窗口
  wechat-report-extractor tencent-docs-mcp    启动聊天端 MCP 服务（标准输入输出）
  wechat-report-extractor [gui [--config <collector.json>]]
  wechat-report-extractor login [--url <在线文档链接>]
  wechat-report-extractor run [--config <collector.json>] [--dry-run]
  wechat-report-extractor extract [选项]
  wechat-report-extractor wechat-read [--chat <群聊名>] [选项]
  wechat-report-extractor wechat-notify --check | --dry-run | --send  独立核验或通知个人报活结果（后两项从标准输入读取统计 JSON）
  wechat-report-extractor push [选项]
  wechat-report-extractor records <list|add|mark-synced|delete|export> [选项]

通用选项:
  --data-dir <目录>        指定本地台账/配置数据目录（默认与应用界面共用）
  --pretty                 以缩进 JSON 输出（默认单行紧凑 JSON，便于机器人解析）
  --help, -h               显示帮助
  --version, -V            显示版本

退出码: 0=成功, 1=运行失败, 2=参数错误

核对与入库（verify / extract / wechat-read / parse-register）:
  --verify / --no-verify   提取默认遵循 GUI 的自动核实开关，登记表默认只解析
  --endpoint <节点名>      默认用 GUI 所选节点，__auto__ 表示自动遍历
  --no-evidence            不查询报活时刻的版本、脉冲证据
  --no-auto-apply          只记录核对结果，不回填车号和版本
  --save                   去重入库或更新选中记录；不指定时仅返回结果
  --push-sheet             仅同步本批，核实时只推送核实通过的记录
  --sheet-target <名称|ID> 使用 GUI 配置的在线表；也可用 --sheet-url / --sheet-name
  --dry-run                不入库、不写表；指定推送时预检目标，核实仍会访问配置的服务
  verify --input -         可从标准输入接收提取结果、records 数组或包含车号的记录数组

子命令说明:
  login                    打开内置浏览器窗口登录腾讯文档（无 OpenAPI 权限时登录一次即可持久化登录态）
    --url <链接>           默认 https://docs.qq.com/

  run                      定时/增量微信文字采集（按 SQLite 游标去重写入在线表，免 OpenAPI 自动走内置网页）
    --config <file.json>   默认使用 GUI 保存的定时采集配置
    --dry-run              演练模式，不写入在线表、不推进游标

  extract                  从文字/文件/stdin/图片提取结构化报活记录
    --text <文本>          直接传入报活文本
    --text-file <路径|->   从文件读取文本（- 表示标准输入）
    --stdin                从标准输入读取文本
    --image <图片路径>     附加待识别截图（可重复指定多次）
    --mode <auto|local|ai> 提取模式（默认 auto：含图片时走 ai，纯文字走 local）
    --save                 追加保存到本地台账（自动去重）
    --push-sheet           同时写入腾讯文档在线表
    --push-webhook         同时推送到 Webhook
    --sheet-url <URL>      目标腾讯文档链接（默认读取已保存配置）
    --sheet-name <工作表>  目标工作表名
    --credentials <路径>   腾讯文档 OpenAPI 凭据文件路径
    --webhook-url <URL>    Webhook 地址
    --webhook-token <令牌> Webhook Bearer Token
    --dry-run              不执行保存/写入副作用

  wechat-read              调用微信读取指定群聊时间窗内的消息（含图片）并提取
    --chat <群聊名>        默认使用界面保存的群名、发送者，未填群名时回退采集配置
    --start <时间>         起始时间，如 "2026-12-08 08:00:00"
    --lookback-hours <N>   未指定 --start 时向前读取的小时数（默认 24）
    --end <时间>           结束时间（可选）
    --sender <发送者>      按发送者筛选，多个用逗号分隔
    --python-exe <路径>    指定已安装 wechatauto-replica 的 python.exe
    --mode <local|ai|raw>  local=离线规则提取（默认），ai=AI 图文提取，raw=仅返回原始消息
    --save / --push-sheet / --push-webhook / --dry-run（同 extract）

  push                     将报活记录写入腾讯文档在线表和/或 Webhook
    --target <sheet|webhook|both>
    --input <JSON路径|->   输入 JSON（支持记录数组、extract/wechat-read 输出 JSON）
    --ids <id1,id2>        从本地台账选取指定记录 ID
    --unsynced             从本地台账选取全部未同步记录（未传 --input/--ids 时默认）
    --no-mark-synced       写入后不自动标记本地台账为已同步
    --dry-run              试运行，仅检查目标表与去重计数

  records                  本地台账管理
    records list [--unsynced|--synced] [--loco <车号>] [--query <关键词>] [--limit <N>]
    records add --input <JSON路径|-> [--no-dedup]
    records mark-synced (--ids <id1,id2> | --all)
    records delete (--ids <id1,id2> | --all)
    records export --format <csv|tsv|json> [--output <路径>] [--unsynced] [--ids <id1,id2>]
                   [--include-header] [--prepend-seq]"#,
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_run(args: &[String], pretty: bool, data_dir: Option<&Path>) -> ExitCode {
    let mut config: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                let Some(v) = args.get(i + 1) else {
                    let out = json!({"ok": false, "error": "用法：wechat-report-extractor run --config <file.json> [--dry-run]"});
                    print_json(&out, pretty);
                    return ExitCode::from(2);
                };
                config = Some(PathBuf::from(v));
                i += 2;
            }
            "--dry-run" => {
                dry_run = true;
                i += 1;
            }
            other => {
                let out = json!({"ok": false, "error": format!("未知参数：{other}。用法：wechat-report-extractor run --config <file.json> [--dry-run]")});
                print_json(&out, pretty);
                return ExitCode::from(2);
            }
        }
    }
    let config_path = config.unwrap_or_else(|| report_config::collector_path(data_dir));
    if !config_path.is_file() {
        return emit_error("run", pretty, CliError::usage("未找到采集配置，请在 GUI 保存或传入 --config。"));
    }
    if collector::needs_webview(&config_path) {
        sheet_webview::run_headless_cli_op(pretty, move |app| {
            let output = collector::run_with_app(&config_path, dry_run, Some(&app), false);
            let code = if output["ok"] == true { 0 } else { 1 };
            (code, output)
        });
    }
    let output = collector::run(&config_path, dry_run);
    print_json(&output, pretty);
    if output["ok"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_login(args: &[String], pretty: bool) -> ExitCode {
    let mut url = String::from("https://docs.qq.com/");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--url" => {
                let Some(v) = args.get(i + 1) else {
                    return emit_error("login", pretty, CliError::usage("--url 缺少参数值。"));
                };
                url = v.clone();
                i += 2;
            }
            other => {
                return emit_error("login", pretty, CliError::usage(format!("login 未知参数：{other}")));
            }
        }
    }
    match sheet_webview::open_login_standalone(url) {
        Ok(()) => {
            print_json(&json!({"ok": true, "command": "login", "at": Utc::now(), "result": {"closed": true}}), pretty);
            ExitCode::SUCCESS
        }
        Err(e) => emit_error("login", pretty, CliError::runtime(e)),
    }
}

#[derive(Default)]
struct PushOptions {
    push_sheet: bool,
    push_webhook: bool,
    sheet_url: Option<String>,
    sheet_name: Option<String>,
    sheet_target: Option<String>,
    credentials: Option<PathBuf>,
    webhook_url: Option<String>,
    webhook_token: Option<String>,
}

fn take_arg<'a>(args: &'a [String], i: &mut usize, flag: &str) -> CliResult<&'a str> {
    let val = args
        .get(*i + 1)
        .ok_or_else(|| CliError::usage(format!("参数 {flag} 缺少值。")))?;
    *i += 2;
    Ok(val.as_str())
}

fn read_text_source(path_or_dash: &str) -> CliResult<String> {
    if path_or_dash == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| CliError::runtime(format!("读取标准输入失败：{e}")))?;
        Ok(buf)
    } else {
        fs::read_to_string(path_or_dash)
            .map_err(|e| CliError::runtime(format!("读取文件 {path_or_dash} 失败：{e}")))
    }
}

fn image_path_to_input(path: &Path) -> CliResult<ImageInput> {
    let bytes = fs::read(path)
        .map_err(|e| CliError::runtime(format!("读取图片 {} 失败：{e}", path.display())))?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => "image/png",
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("image.png")
        .to_string();
    Ok(ImageInput {
        name,
        data_url: format!("data:{mime};base64,{b64}"),
    })
}

fn block_on_async<F: std::future::Future>(fut: F) -> CliResult<F::Output> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| CliError::runtime(format!("初始化异步运行时失败：{e}")))?;
    Ok(rt.block_on(fut))
}

fn resolve_sheet_defaults(storage: &Storage, opts: &PushOptions) -> CliResult<(String, String, PathBuf)> {
    let cfg = report_config::load_json_obj(&storage.collector_path).map_err(CliError::runtime)?;
    let (url, tab) = report_config::sheet(&storage.load_settings(), &cfg,
        opts.sheet_url.as_deref(), opts.sheet_name.as_deref(), opts.sheet_target.as_deref()
    ).map_err(CliError::usage)?;
    let creds = match &opts.credentials {
        Some(p) => p.clone(),
        None => report_config::credentials_path(&storage.collector_path, &cfg).map_err(CliError::runtime)?,
    };
    Ok((url, tab, creds))
}

struct DeferredWebViewSheetPush {
    url: String,
    tab: String,
    records: Vec<FaultRecord>,
    dry_run: bool,
}

fn execute_optional_pushes(
    storage: &Storage,
    records: &[FaultRecord],
    push_opts: &PushOptions,
    dry_run: bool,
) -> CliResult<(Option<Value>, Option<DeferredWebViewSheetPush>)> {
    if !push_opts.push_sheet && !push_opts.push_webhook {
        return Ok((None, None));
    }
    let mut out = serde_json::Map::new();
    let mut deferred_webview: Option<DeferredWebViewSheetPush> = None;
    if push_opts.push_sheet {
        let (url, tab, creds_path) = resolve_sheet_defaults(storage, push_opts)?;
        if url.trim().is_empty() {
            return Err(CliError::usage(
                "未指定目标在线表格链接（请传 --sheet-url 或在配置中保存目标在线表链接）。",
            ));
        }
        let openapi = qqdocs::is_qqdocs_sheet_url(&url)
            .then(|| qqdocs::Credentials::open(creds_path).ok()).flatten();
        let result = openapi.map(|creds| qqdocs::append_fault_records(&creds, &url, &tab, records, dry_run));
        match result {
            Some(Ok(res)) => { out.insert("sheet".into(), res); }
            Some(Err(err)) if push_opts.credentials.is_some() => return Err(CliError::runtime(err)),
            _ => deferred_webview = Some(DeferredWebViewSheetPush {
                url, tab, records: records.to_vec(), dry_run,
            }),
        }
    }
    if push_opts.push_webhook {
        let mut td = storage.load_settings().tencent_docs;
        if let Some(ref u) = push_opts.webhook_url {
            td.webhook_url = u.clone();
        }
        if let Some(ref t) = push_opts.webhook_token {
            td.webhook_token = t.clone();
        }
        if dry_run {
            if td.webhook_url.trim().is_empty() {
                return Err(CliError::usage(
                    "未指定 Webhook 地址（请传 --webhook-url 或在设置中填写）。",
                ));
            }
            out.insert(
                "webhook".into(),
                json!({
                    "dryRun": true,
                    "wouldPush": records.len(),
                    "configured": true,
                }),
            );
        } else {
            let msg = block_on_async(tencent_docs::push_records_to_webhook(&td, records))?
                .map_err(CliError::runtime)?;
            out.insert(
                "webhook".into(),
                json!({
                    "dryRun": false,
                    "pushed": records.len(),
                    "message": msg,
                }),
            );
        }
    }
    let val = if out.is_empty() {
        None
    } else {
        Some(Value::Object(out))
    };
    Ok((val, deferred_webview))
}

fn finish_with_webview_sheet_push(
    cmd: &'static str,
    pretty: bool,
    mut base_result: Value,
    deferred: DeferredWebViewSheetPush,
    mark_synced_dir: Option<Option<PathBuf>>,
) -> ! {
    sheet_webview::run_headless_cli_op(pretty, move |app| {
        match sheet_webview::append_fault_records_blocking(
            &app,
            &deferred.url,
            &deferred.tab,
            &deferred.records,
            deferred.dry_run,
            false,
        ) {
            Ok(sheet_res) => {
                if let Some(dir_opt) = mark_synced_dir {
                    if !deferred.dry_run {
                        let storage = Storage::open_default(dir_opt.as_deref());
                        let marked = match reports::mark_synced(&storage, &deferred.records) {
                            Ok(n) => n,
                            Err(err) => return (1, json!({"ok":false,"command":cmd,"error":err.message,"result":base_result})),
                        };
                        base_result["markedSynced"] = json!(marked);
                        if let Some(rows) = base_result["records"].as_array_mut() {
                            for row in rows {
                                if deferred.records.iter().any(|r| row["id"] == r.id) {
                                    row["synced"] = json!(true);
                                }
                            }
                        }
                    }
                }
                if !base_result["push"].is_object() {
                    base_result["push"] = json!({});
                }
                base_result["push"]["sheet"] = sheet_res;
                (
                    0,
                    json!({
                        "ok": true,
                        "command": cmd,
                        "at": Utc::now(),
                        "result": base_result,
                    }),
                )
            }
            Err(err) => (
                1,
                json!({
                    "ok": false,
                    "command": cmd,
                    "at": Utc::now(),
                    "error": reports::push_failure(CliError::runtime(err), base_result["saved"].is_object()).message,
                    "result": base_result,
                }),
            ),
        }
    })
}

fn cmd_extract(args: &[String], data_dir: Option<&Path>, pretty: bool) -> CliResult<Value> {
    let mut text_parts: Vec<String> = Vec::new();
    let mut image_paths: Vec<PathBuf> = Vec::new();
    let mut mode = "auto".to_string();
    let mut flow = reports::Flow::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--text" => text_parts.push(take_arg(args, &mut i, "--text")?.to_string()),
            "--text-file" => {
                let p = take_arg(args, &mut i, "--text-file")?;
                text_parts.push(read_text_source(p)?);
            }
            "--stdin" => {
                text_parts.push(read_text_source("-")?);
                i += 1;
            }
            "--image" => {
                image_paths.push(PathBuf::from(take_arg(args, &mut i, "--image")?));
            }
            "--mode" => mode = take_arg(args, &mut i, "--mode")?.to_ascii_lowercase(),
            _ => flow.parse(args, &mut i)?,
        }
    }

    let combined_text = text_parts
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");

    if combined_text.is_empty() && image_paths.is_empty() {
        return Err(CliError::usage(
            "extract 至少需要传入 --text、--text-file、--stdin 或 --image 之一。",
        ));
    }

    let effective_mode = match mode.as_str() {
        "auto" => {
            if !image_paths.is_empty() {
                "ai"
            } else {
                "local"
            }
        }
        "local" => {
            if !image_paths.is_empty() {
                return Err(CliError::usage(
                    "包含 --image 图片时不能使用 --mode local，请使用 --mode ai 或 auto。",
                ));
            }
            "local"
        }
        "ai" => "ai",
        other => {
            return Err(CliError::usage(format!(
                "无效的 --mode 值：{other}（可选 auto / local / ai）。"
            )))
        }
    };

    let storage = Storage::open_default(data_dir);
    let settings = storage.load_settings();

    let extracted: ExtractionResult = if effective_mode == "local" {
        extractor::extract_from_text_local(&combined_text, &settings.rules)
            .map_err(CliError::runtime)?
    } else {
        let mut items: Vec<WechatAiItem> = Vec::new();
        if !combined_text.is_empty() {
            items.push(WechatAiItem::Text {
                text: combined_text.clone(),
            });
        }
        for img_path in &image_paths {
            let image = image_path_to_input(img_path)?;
            items.push(WechatAiItem::Image { image });
        }
        block_on_async(extractor::extract_from_wechat_ai(
            settings.ai.clone(),
            items,
            |_, _| {},
        ))?
        .map_err(CliError::runtime)?
    };

    flow.finish("extract", &storage, data_dir, pretty, extracted.records, json!({
        "mode": extracted.mode, "sliceCount": extracted.slice_count, "warnings": extracted.warnings,
    }))
}

fn cmd_wechat_read(args: &[String], data_dir: Option<&Path>, pretty: bool) -> CliResult<Value> {
    let mut chat = String::new();
    let mut start: Option<String> = None;
    let mut end: Option<String> = None;
    let mut lookback_hours: u16 = 24;
    let mut sender: Option<String> = None;
    let mut python_exe: Option<PathBuf> = None;
    let mut mode = "local".to_string();
    let mut flow = reports::Flow::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--chat" => chat = take_arg(args, &mut i, "--chat")?.to_string(),
            "--start" => start = Some(take_arg(args, &mut i, "--start")?.to_string()),
            "--end" => end = Some(take_arg(args, &mut i, "--end")?.to_string()),
            "--lookback-hours" => {
                let raw = take_arg(args, &mut i, "--lookback-hours")?;
                lookback_hours = raw
                    .parse::<u16>()
                    .map_err(|_| CliError::usage("--lookback-hours 必须为正整数。"))?;
            }
            "--sender" => sender = Some(take_arg(args, &mut i, "--sender")?.to_string()),
            "--python-exe" => {
                python_exe = Some(PathBuf::from(take_arg(args, &mut i, "--python-exe")?))
            }
            "--mode" => mode = take_arg(args, &mut i, "--mode")?.to_ascii_lowercase(),
            _ => flow.parse(args, &mut i)?,
        }
    }

    if !matches!(mode.as_str(), "local" | "ai" | "raw") {
        return Err(CliError::usage(format!(
            "无效的 --mode 值：{mode}（可选 local / ai / raw）。"
        )));
    }

    let storage = Storage::open_default(data_dir);
    let settings = storage.load_settings();
    let cfg = report_config::load_json_obj(&storage.collector_path).map_err(CliError::runtime)?;
    let (default_chat, default_sender) = report_config::wechat_defaults(&settings, &cfg);
    if chat.trim().is_empty() { chat = default_chat.to_string(); }
    if sender.is_none() && !default_sender.is_empty() { sender = Some(default_sender.into()); }
    if python_exe.is_none() && !report_config::text(&cfg, "pythonExe").is_empty() {
        python_exe = Some(PathBuf::from(report_config::text(&cfg, "pythonExe")));
    }
    #[cfg(windows)]
    if chat.trim().is_empty() {
        return Err(CliError::usage("未配置微信群，请在界面保存群名或传入 --chat。"));
    }
    if mode == "raw" && flow.requires_records() {
        return Err(CliError::usage("raw 模式不支持保存、推送或核实，请使用 local 或 ai。"));
    }
    flow.hint = Some(chat.clone());
    let start_str = start.unwrap_or_else(|| {
        (Local::now() - ChronoDuration::hours(i64::from(lookback_hours.clamp(1, 720))))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    });

    #[cfg(windows)]
    let (content, images): (wechatauto::ChatContent, Vec<(usize, crate::models::ImageInspectResult)>) = {
        let mut collected_images = Vec::new();
        let content = wechatauto::read_chat(
            default_local_data_dir(),
            python_exe,
            chat.clone(),
            start_str.clone(),
            end.clone(),
            sender.clone(),
            settings.ai.max_slice_height,
            settings.ai.slice_overlap,
            |ev| {
                if let wechatauto::ChatImageEvent::Image { image, after_text } = ev {
                    collected_images.push((after_text, image));
                }
                Ok(())
            },
        )
        .map_err(CliError::runtime)?;
        (content, collected_images)
    };

    #[cfg(target_os = "linux")]
    let (content, images): (wechatauto::ChatContent, Vec<(usize, crate::models::ImageInspectResult)>) = {
        let _ = python_exe;
        let content = wechatauto::clipboard::read_chat(
            &start_str,
            end.as_deref(),
            sender.as_deref(),
            false,
        )
        .map_err(CliError::runtime)?;
        (content, Vec::new())
    };

    #[cfg(not(any(windows, target_os = "linux")))]
    return Err(CliError::runtime(
        "当前平台不支持直接读取微信消息，请使用 extract 子命令传入文本或图片。",
    ));

    if mode == "raw" {
        let image_meta: Vec<Value> = images
            .iter()
            .map(|(after_text, img)| {
                json!({
                    "name": img.name,
                    "width": img.width,
                    "height": img.height,
                    "sliceCount": img.slice_count,
                    "hash": img.hash,
                    "afterText": after_text,
                })
            })
            .collect();
        return Ok(json!({
            "mode": "raw",
            "chat": chat,
            "start": start_str,
            "end": end,
            "messageCount": content.count,
            "textBlockCount": content.text_blocks.len(),
            "imageCount": images.len(),
            "unavailableImages": content.unavailable_images,
            "textBlocks": content.text_blocks,
            "images": image_meta,
        }));
    }

    let extracted = if mode == "local" {
        let joined = content.text_blocks.join("\n\n");
        if joined.trim().is_empty() {
            ExtractionResult {
                records: Vec::new(),
                raw_model_output: String::new(),
                slice_count: 0,
                mode: "local_rules".into(),
                warnings: if !images.is_empty() {
                    vec![format!(
                        "读取到 {} 张图片但当前为 --mode local，未对图片做视觉识别（可改用 --mode ai）。",
                        images.len()
                    )]
                } else {
                    Vec::new()
                },
            }
        } else {
            extractor::extract_from_text_local(&joined, &settings.rules)
                .map_err(CliError::runtime)?
        }
    } else {
        // Interleave text blocks & images in original order
        let mut items: Vec<WechatAiItem> = Vec::new();
        let mut img_iter = images.iter().peekable();
        while let Some(&(after_text, ref img)) = img_iter.peek().copied() {
            if after_text == 0 {
                items.push(WechatAiItem::Image {
                    image: ImageInput {
                        name: img.name.clone(),
                        data_url: img.data_url.clone(),
                    },
                });
                img_iter.next();
            } else {
                break;
            }
        }
        for (idx, tb) in content.text_blocks.iter().enumerate() {
            if !tb.trim().is_empty() {
                items.push(WechatAiItem::Text { text: tb.clone() });
            }
            let pos = idx + 1;
            while let Some(&(after_text, ref img)) = img_iter.peek().copied() {
                if after_text <= pos {
                    items.push(WechatAiItem::Image {
                        image: ImageInput {
                            name: img.name.clone(),
                            data_url: img.data_url.clone(),
                        },
                    });
                    img_iter.next();
                } else {
                    break;
                }
            }
        }
        for (_, img) in img_iter {
            items.push(WechatAiItem::Image {
                image: ImageInput {
                    name: img.name.clone(),
                    data_url: img.data_url.clone(),
                },
            });
        }
        if items.is_empty() {
            ExtractionResult {
                records: Vec::new(),
                raw_model_output: String::new(),
                slice_count: 0,
                mode: "ai".into(),
                warnings: Vec::new(),
            }
        } else {
            block_on_async(extractor::extract_from_wechat_ai(
                settings.ai.clone(),
                items,
                |_, _| {},
            ))?
            .map_err(CliError::runtime)?
        }
    };

    flow.finish("wechat-read", &storage, data_dir, pretty, extracted.records, json!({
        "mode": extracted.mode, "chat": chat, "start": start_str, "end": end,
        "messageCount": content.count, "textBlockCount": content.text_blocks.len(),
        "imageCount": images.len(), "unavailableImages": content.unavailable_images,
        "sliceCount": extracted.slice_count, "warnings": extracted.warnings,
    }))
}

fn parse_records_json_input(raw: &str) -> CliResult<Vec<FaultRecord>> {
    let val: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| CliError::usage(format!("输入 JSON 格式无效：{e}")))?;
    let arr_val = if val.is_array() {
        val
    } else if let Some(r) = val.get("records").filter(|v| v.is_array()) {
        r.clone()
    } else if let Some(r) = val.pointer("/result/records").filter(|v| v.is_array()) {
        r.clone()
    } else {
        return Err(CliError::usage(
            "输入 JSON 需为记录数组，或包含 records / result.records 数组字段。",
        ));
    };
    let acquired_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut records = Vec::new();
    for row in arr_val.as_array().unwrap() {
        let fields = row.as_object().ok_or_else(|| CliError::usage("每条报活必须是 JSON 对象。"))?;
        if !["locomotiveNo", "problemDescription"].iter().any(|key| {
            fields.get(*key).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
        }) {
            return Err(CliError::usage("报活记录至少需提供车号或故障描述，仅有台账 ID 请使用 --ids。"));
        }
        // A chat preview can lack the incident time. Never check evidence for
        // the current wall-clock time in place of a missing incident time.
        let mut blank = FaultRecord::empty();
        blank.occurred_at.clear();
        blank.created_at = acquired_at.clone();
        let mut input = serde_json::to_value(blank).unwrap();
        input.as_object_mut().unwrap().extend(fields.clone());
        records.push(serde_json::from_value::<FaultRecord>(input)
            .map_err(|e| CliError::usage(format!("解析报活记录字段失败：{e}")))?);
    }
    for rec in &mut records {
        if rec.id.trim().is_empty() {
            rec.id = uuid::Uuid::new_v4().to_string();
        }
        if rec.created_at.trim().is_empty() {
            rec.created_at = acquired_at.clone();
        }
    }
    Ok(records)
}

fn cmd_sheet_check(args: &[String], data_dir: Option<&Path>, pretty: bool) -> CliResult<Value> {
    let mut opts = PushOptions::default();
    let mut input = None;
    let mut min_last = 0;
    let mut i = 0;
    while i < args.len() {
        let flag = &args[i];
        match flag.as_str() {
            "--input" => input = Some(take_arg(args, &mut i, flag)?),
            "--sheet-target" => opts.sheet_target = Some(take_arg(args, &mut i, flag)?.into()),
            "--sheet-name" => opts.sheet_name = Some(take_arg(args, &mut i, flag)?.into()),
            "--min-last-row" => {
                min_last = take_arg(args, &mut i, flag)?.parse::<usize>()
                    .map_err(|_| CliError::usage("请提供有效的表尾行号。"))?;
            }
            _ => return Err(CliError::usage(format!("sheet-check 未知参数：{flag}"))),
        }
    }
    let records = match input {
        Some(path) => parse_records_json_input(&read_text_source(path)?)?,
        None => Vec::new(),
    };
    let storage = Storage::open_default(data_dir);
    let (url, tab, path) = resolve_sheet_defaults(&storage, &opts)?;
    if !qqdocs::is_qqdocs_sheet_url(&url) {
        return Err(CliError::usage("请先配置腾讯文档原表。"));
    }
    if path.is_file() {
        let creds = qqdocs::Credentials::open(path).map_err(|_| CliError::runtime("在线表凭据不可用。"))?;
        let sheet = qqdocs::CollectorSheet::read(&creds, &url, &tab)
            .map_err(|_| CliError::runtime("OpenAPI 读取原表失败，请检查授权和子表。"))?;
        let header = qqdocs::detect_ledger_header_row(&sheet.rows);
        return crate::sheet_check::inspect(&sheet.rows[header..], header, &records, min_last)
            .map_err(CliError::runtime);
    }
    sheet_webview::run_headless_cli_op(pretty, move |app| {
        let result = sheet_webview::read_sheet_blocking(&app, &url, &tab, false)
            .map_err(|_| "无法完整读取原表，请检查登录、目标子表与加载状态。".to_owned())
            .and_then(|s| crate::sheet_check::inspect(&s.rows, s.header_row, &records, min_last));
        match result {
            Ok(result) => (0, json!({"ok":true,"command":"sheet-check","at":Utc::now(),"result":result})),
            Err(error) => (1, json!({"ok":false,"command":"sheet-check","error":error})),
        }
    })
}

fn cmd_push(args: &[String], data_dir: Option<&Path>, pretty: bool) -> CliResult<Value> {
    let mut target = "auto".to_string();
    let mut input_path: Option<String> = None;
    let mut ids: Vec<String> = Vec::new();
    let mut unsynced_only = false;
    let mut mark_synced = true;
    let mut dry_run = false;
    let mut push_opts = PushOptions::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--target" => target = take_arg(args, &mut i, "--target")?.to_ascii_lowercase(),
            "--input" => input_path = Some(take_arg(args, &mut i, "--input")?.to_string()),
            "--ids" => {
                let raw = take_arg(args, &mut i, "--ids")?;
                if raw.split([',', '，']).all(|v| v.trim().is_empty()) {
                    return Err(CliError::usage("--ids 不能为空。"));
                }
                ids.extend(
                    raw.split([',', '，'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                );
            }
            "--unsynced" => {
                unsynced_only = true;
                i += 1;
            }
            "--no-mark-synced" => {
                mark_synced = false;
                i += 1;
            }
            "--sheet-target" => push_opts.sheet_target = Some(take_arg(args, &mut i, "--sheet-target")?.into()),
            "--sheet-url" => {
                push_opts.sheet_url = Some(take_arg(args, &mut i, "--sheet-url")?.to_string())
            }
            "--sheet-name" => {
                push_opts.sheet_name = Some(take_arg(args, &mut i, "--sheet-name")?.to_string())
            }
            "--credentials" => {
                push_opts.credentials = Some(PathBuf::from(take_arg(args, &mut i, "--credentials")?))
            }
            "--webhook-url" => {
                push_opts.webhook_url = Some(take_arg(args, &mut i, "--webhook-url")?.to_string())
            }
            "--webhook-token" => {
                push_opts.webhook_token =
                    Some(take_arg(args, &mut i, "--webhook-token")?.to_string())
            }
            "--dry-run" => {
                dry_run = true;
                i += 1;
            }
            other => return Err(CliError::usage(format!("push 未知参数：{other}"))),
        }
    }

    let storage = Storage::open_default(data_dir);
    let from_local = input_path.is_none();
    if !from_local && (!ids.is_empty() || unsynced_only) {
        return Err(CliError::usage("--input 与本地台账筛选不能同时使用。"));
    }
    let selected: Vec<FaultRecord> = if let Some(ref p) = input_path {
        let raw = read_text_source(p)?;
        parse_records_json_input(&raw)?
    } else {
        let all = storage.load_records();
        if !ids.is_empty() {
            if ids.iter().any(|id| !all.iter().any(|r| &r.id == id)) {
                return Err(CliError::usage("部分台账 ID 不存在，请刷新后重试。"));
            }
            all.into_iter()
                .filter(|r| ids.iter().any(|id| id == &r.id) && !(unsynced_only && r.synced))
                .collect()
        } else if unsynced_only || ids.is_empty() {
            all.into_iter().filter(|r| !r.synced).collect()
        } else {
            all
        }
    };

    if selected.is_empty() {
        return Ok(json!({
            "target": target,
            "count": 0,
            "dryRun": dry_run,
            "message": "没有待写入的报活记录。",
        }));
    }

    match target.as_str() {
        "sheet" => push_opts.push_sheet = true,
        "webhook" => push_opts.push_webhook = true,
        "both" => {
            push_opts.push_sheet = true;
            push_opts.push_webhook = true;
        }
        "auto" => {
            let (sheet_url, _, _) = resolve_sheet_defaults(&storage, &push_opts)?;
            let webhook_url = push_opts
                .webhook_url
                .clone()
                .unwrap_or_else(|| storage.load_settings().tencent_docs.webhook_url);
            if !sheet_url.trim().is_empty() {
                push_opts.push_sheet = true;
            }
            if !webhook_url.trim().is_empty() && !push_opts.push_sheet {
                push_opts.push_webhook = true;
            }
            if !push_opts.push_sheet && !push_opts.push_webhook {
                return Err(CliError::usage(
                    "未检测到可用的在线表或 Webhook 目标，请传 --target sheet --sheet-url ... 或 --target webhook --webhook-url ...。",
                ));
            }
        }
        other => {
            return Err(CliError::usage(format!(
                "无效的 --target 值：{other}（可选 sheet / webhook / both）。"
            )))
        }
    }

    let (push_res, deferred_wv) =
        execute_optional_pushes(&storage, &selected, &push_opts, dry_run)?;

    if let Some(wv) = deferred_wv {
        let base_result = json!({
            "target": target,
            "count": selected.len(),
            "markedSynced": 0,
            "dryRun": dry_run,
            "push": push_res,
        });
        let mark_dir = if from_local && mark_synced {
            Some(data_dir.map(Path::to_path_buf))
        } else {
            None
        };
        finish_with_webview_sheet_push("push", pretty, base_result, wv, mark_dir);
    }

    let marked_synced = if from_local && mark_synced && !dry_run {
        reports::mark_synced(&storage, &selected)?
    } else { 0 };

    Ok(json!({
        "target": target,
        "count": selected.len(),
        "markedSynced": marked_synced,
        "dryRun": dry_run,
        "push": push_res,
    }))
}

fn cmd_records(args: &[String], data_dir: Option<&Path>) -> CliResult<Value> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(CliError::usage(
            "records 需要子操作：list / add / mark-synced / delete / export。",
        ));
    };
    let rest = &args[1..];
    let storage = Storage::open_default(data_dir);

    match sub {
        "list" => {
            let mut only_unsynced = false;
            let mut only_synced = false;
            let mut loco_filter = String::new();
            let mut query = String::new();
            let mut limit: Option<usize> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--unsynced" => {
                        only_unsynced = true;
                        i += 1;
                    }
                    "--synced" => {
                        only_synced = true;
                        i += 1;
                    }
                    "--loco" => loco_filter = take_arg(rest, &mut i, "--loco")?.to_lowercase(),
                    "--query" => query = take_arg(rest, &mut i, "--query")?.to_lowercase(),
                    "--limit" => {
                        limit = Some(
                            take_arg(rest, &mut i, "--limit")?
                                .parse::<usize>()
                                .map_err(|_| CliError::usage("--limit 必须为非负整数。"))?,
                        );
                    }
                    other => return Err(CliError::usage(format!("records list 未知参数：{other}"))),
                }
            }
            let mut all = storage.load_records();
            sort_records_by_acquired_then_occurred(&mut all);
            let total = all.len();
            let loco_alias = crate::platform_client::alternate_df4(&loco_filter);
            let query_alias = crate::platform_client::alternate_df4(&query);
            let mut filtered: Vec<FaultRecord> = all
                .into_iter()
                .filter(|r| {
                    if only_unsynced && r.synced {
                        return false;
                    }
                    if only_synced && !r.synced {
                        return false;
                    }
                    let matches_alias = |term: &Option<String>| {
                        term.as_ref().is_some_and(|term| {
                            crate::platform_client::normalize_df4(&r.locomotive_no)
                                .is_some_and(|code| code.starts_with(term))
                        })
                    };
                    if !loco_filter.is_empty()
                        && !r.locomotive_no.to_lowercase().contains(&loco_filter)
                        && !matches_alias(&loco_alias)
                    {
                        return false;
                    }
                    if !query.is_empty() {
                        let hay = format!(
                            "{} {} {} {} {} {} {}",
                            r.locomotive_no,
                            r.train_no,
                            r.occurred_at,
                            r.location,
                            r.problem_description,
                            r.problem_type,
                            r.vendor_analysis
                        )
                        .to_lowercase();
                        if !hay.contains(&query) && !matches_alias(&query_alias) {
                            return false;
                        }
                    }
                    true
                })
                .collect();
            let matched = filtered.len();
            if let Some(lim) = limit {
                filtered.truncate(lim);
            }
            Ok(json!({
                "total": total,
                "matched": matched,
                "count": filtered.len(),
                "records": filtered,
            }))
        }
        "add" => {
            let mut input_path: Option<String> = None;
            let mut dedup = true;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--input" => input_path = Some(take_arg(rest, &mut i, "--input")?.to_string()),
                    "--no-dedup" => {
                        dedup = false;
                        i += 1;
                    }
                    "--dedup" => {
                        dedup = true;
                        i += 1;
                    }
                    other => return Err(CliError::usage(format!("records add 未知参数：{other}"))),
                }
            }
            let path = input_path
                .ok_or_else(|| CliError::usage("records add 必须提供 --input <file.json|->。"))?;
            let raw = read_text_source(&path)?;
            let mut incoming = parse_records_json_input(&raw)?;
            let saved = reports::save_batch(&storage, &mut incoming, dedup, false, false)?;
            let (added, skipped) = (&saved["added"], &saved["deduplicated"]);
            Ok(json!({
                "inputCount": incoming.len(),
                "added": added,
                "deduplicated": skipped,
                "total": storage.load_records().len(),
            }))
        }
        "mark-synced" => {
            let mut ids: Vec<String> = Vec::new();
            let mut all_flag = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--ids" => {
                        let raw = take_arg(rest, &mut i, "--ids")?;
                        ids.extend(
                            raw.split([',', '，'])
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                        );
                    }
                    "--all" => {
                        all_flag = true;
                        i += 1;
                    }
                    other => {
                        return Err(CliError::usage(format!(
                            "records mark-synced 未知参数：{other}"
                        )))
                    }
                }
            }
            if !all_flag && ids.is_empty() {
                return Err(CliError::usage(
                    "records mark-synced 需要 --ids <id1,id2> 或 --all。",
                ));
            }
            let mut recs = storage.load_records();
            let mut updated = 0usize;
            for r in &mut recs {
                if (all_flag || ids.iter().any(|id| id == &r.id)) && !r.synced {
                    r.synced = true;
                    updated += 1;
                }
            }
            storage.save_records(&recs).map_err(CliError::runtime)?;
            Ok(json!({ "updated": updated, "total": recs.len() }))
        }
        "delete" => {
            let mut ids: Vec<String> = Vec::new();
            let mut all_flag = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--ids" => {
                        let raw = take_arg(rest, &mut i, "--ids")?;
                        ids.extend(
                            raw.split([',', '，'])
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                        );
                    }
                    "--all" => {
                        all_flag = true;
                        i += 1;
                    }
                    other => {
                        return Err(CliError::usage(format!("records delete 未知参数：{other}")))
                    }
                }
            }
            if !all_flag && ids.is_empty() {
                return Err(CliError::usage(
                    "records delete 需要 --ids <id1,id2> 或 --all。",
                ));
            }
            let mut recs = storage.load_records();
            let before = recs.len();
            if all_flag {
                recs.clear();
            } else {
                recs.retain(|r| !ids.iter().any(|id| id == &r.id));
            }
            let deleted = before - recs.len();
            storage.save_records(&recs).map_err(CliError::runtime)?;
            Ok(json!({ "deleted": deleted, "remaining": recs.len() }))
        }
        "export" => {
            let mut format = "csv".to_string();
            let mut output: Option<PathBuf> = None;
            let mut unsynced_only = false;
            let mut ids: Vec<String> = Vec::new();
            let mut include_header = true;
            let mut prepend_seq = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--format" => format = take_arg(rest, &mut i, "--format")?.to_ascii_lowercase(),
                    "--output" => output = Some(PathBuf::from(take_arg(rest, &mut i, "--output")?)),
                    "--unsynced" => {
                        unsynced_only = true;
                        i += 1;
                    }
                    "--ids" => {
                        let raw = take_arg(rest, &mut i, "--ids")?;
                        ids.extend(
                            raw.split([',', '，'])
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                        );
                    }
                    "--include-header" => {
                        include_header = true;
                        i += 1;
                    }
                    "--no-header" => {
                        include_header = false;
                        i += 1;
                    }
                    "--prepend-seq" => {
                        prepend_seq = true;
                        i += 1;
                    }
                    other => {
                        return Err(CliError::usage(format!("records export 未知参数：{other}")))
                    }
                }
            }
            let selected: Vec<FaultRecord> = storage
                .load_records()
                .into_iter()
                .filter(|r| {
                    if unsynced_only && r.synced {
                        return false;
                    }
                    if !ids.is_empty() && !ids.iter().any(|id| id == &r.id) {
                        return false;
                    }
                    true
                })
                .collect();

            let content = match format.as_str() {
                "csv" => tencent_docs::format_csv_utf8_bom(&selected),
                "tsv" => tencent_docs::format_tencent_tsv(&selected, include_header, prepend_seq),
                "json" => serde_json::to_string_pretty(&selected)
                    .map_err(|e| CliError::runtime(e.to_string()))?,
                other => {
                    return Err(CliError::usage(format!(
                        "不支持的导出格式：{other}（可选 csv / tsv / json）。"
                    )))
                }
            };

            if let Some(ref out_path) = output {
                if let Some(parent) = out_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent)
                            .map_err(|e| CliError::runtime(format!("创建导出目录失败：{e}")))?;
                    }
                }
                fs::write(out_path, &content)
                    .map_err(|e| CliError::runtime(format!("写入导出文件失败：{e}")))?;
                Ok(json!({
                    "format": format,
                    "count": selected.len(),
                    "path": out_path,
                }))
            } else {
                Ok(json!({
                    "format": format,
                    "count": selected.len(),
                    "content": content,
                }))
            }
        }
        other => Err(CliError::usage(format!(
            "未知 records 子操作：{other}（可选 list / add / mark-synced / delete / export）。"
        ))),
    }
}
