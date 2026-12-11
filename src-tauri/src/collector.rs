use crate::{
    extractor::extract_from_text_local,
    models::RuleConfig,
    qqdocs::CollectorSheet,
    storage::{default_local_data_dir, write_json_value},
};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

type Result<T> = std::result::Result<T, String>;

const ID_HEADER: &str = "采集记录ID";
const SETTLE_SECONDS: i64 = 30;
const MAX_WINDOW_SECONDS: i64 = 24 * 3600;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    chat: String,
    sheet_url: String,
    sheet_name: String,
    #[serde(default)]
    sender: String,
    #[serde(default)]
    account: String,
    data_root: Option<PathBuf>,
    python_exe: Option<PathBuf>,
    initial_lookback_hours: Option<u16>,
    credentials_path: Option<PathBuf>,
    #[serde(default)]
    write_mode: String,
    #[serde(default)]
    rules: RuleConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Batch {
    account: String,
    chat_id: String,
    messages: Vec<Message>,
    image_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    source_id: String,
    text: String,
}

struct Columns {
    id: usize,
    fields: [Option<usize>; 10],
    combined_vehicle: Option<usize>,
    width: usize,
}

impl Columns {
    fn resolve(rows: &[Vec<String>]) -> Result<Self> {
        let headers = rows
            .first()
            .ok_or("请在目标工作表第一行填写报活台账表头。")?;
        let col = |names: &[&str]| -> Result<Option<usize>> {
            for name in names {
                let mut matches = headers.iter().enumerate().filter(|(_, value)| {
                    value.trim().split(['（', '(']).next().unwrap_or("").trim() == *name
                });
                if let Some((index, _)) = matches.next() {
                    if matches.next().is_some() {
                        return Err(format!("目标工作表有重复的「{name}」列。"));
                    }
                    return Ok(Some(index));
                }
            }
            Ok(None)
        };
        let id = col(&[ID_HEADER])?.ok_or("目标工作表缺少「采集记录ID」列。")?;
        let combined_vehicle = col(&["车号+车次", "车号/车次", "机车号/车次"])?;
        let fields = [
            col(&["机车号", "车号", "机车编号"])?,
            col(&["设备版本", "设备类型", "版本号"])?,
            col(&["车次"])?,
            col(&["问题发生时间", "故障时间", "发生时间", "时间"])?,
            col(&["地点", "位置", "站场"])?,
            col(&["问题详细描述", "问题描述", "故障描述", "故障详情"])?,
            col(&["问题类型"])?,
            col(&["厂家原因分析及处理意见"])?,
            col(&["责任人"])?,
            col(&["处理情况", "处理状态"])?,
        ];
        if fields[0].is_none() && combined_vehicle.is_none() {
            return Err("目标工作表缺少「机车号」或「车号+车次」列。".into());
        }
        if fields[3].is_none() || fields[5].is_none() {
            return Err("目标工作表缺少时间或问题描述列。".into());
        }
        let width = fields
            .iter()
            .flatten()
            .copied()
            .chain(combined_vehicle)
            .chain([id])
            .max()
            .unwrap_or(id)
            + 1;
        Ok(Self {
            id,
            fields,
            combined_vehicle,
            width,
        })
    }
}

fn records(batch: &Batch, rules: &RuleConfig) -> Result<Vec<(String, [String; 10])>> {
    if batch.account.trim().is_empty() || batch.chat_id.trim().is_empty() {
        return Err("微信读取器未返回有效的账号和会话标识。".into());
    }
    let mut out = Vec::new();
    for message in &batch.messages {
        if message.source_id.is_empty() {
            return Err("微信读取器未返回消息来源标识。".into());
        }
        let extracted = match extract_from_text_local(&message.text, rules) {
            Ok(res) => res.records,
            Err(_) => continue,
        };
        for (index, mut record) in extracted.into_iter().enumerate() {
            if record.locomotive_no.trim().is_empty()
                || record.problem_description.trim().is_empty()
            {
                continue;
            }
            if record.device_version.trim().is_empty() {
                record.device_version = rules.default_device_version.clone();
            }
            if record.owner.trim().is_empty() {
                record.owner = rules.default_owner.clone();
            }
            if record.handling_status.trim().is_empty() {
                record.handling_status = rules.default_handling_status.clone();
            }
            let source = json!([batch.account, batch.chat_id, message.source_id, index]);
            let id = format!(
                "wx-{}",
                format_args!("{:x}", Sha256::digest(source.to_string().as_bytes()))
            );
            out.push((id, record.to_tencent_cells()));
        }
    }
    Ok(out)
}

fn append_rows_from_grid(
    existing_rows: &[Vec<String>],
    columns: &Columns,
    records: Vec<(String, [String; 10])>,
) -> Vec<Vec<String>> {
    let mut known_ids: HashSet<_> = existing_rows
        .iter()
        .skip(1)
        .filter_map(|row| row.get(columns.id))
        .map(|id| id.trim().to_owned())
        .collect();
    let mut appended = Vec::new();
    for (id, values) in records {
        if !known_ids.insert(id.clone()) {
            continue;
        }
        let mut row = vec![String::new(); columns.width];
        row[columns.id] = id;
        if let Some(index) = columns.combined_vehicle {
            row[index] = if values[2].is_empty() {
                values[0].clone()
            } else {
                format!("{} / {}", values[0], values[2])
            };
        }
        for (index, value) in columns.fields.iter().zip(values) {
            if let Some(index) = index {
                row[*index] = value;
            }
        }
        appended.push(row);
    }
    appended
}

fn resolve_credentials_file(config_path: &Path, config: &Config, root: &Path) -> PathBuf {
    let config_dir = config_path.parent().unwrap_or(root);
    config.credentials_path.as_ref().map_or_else(
        || root.join("tencent-docs.local.json"),
        |path| config_dir.join(path),
    )
}

/// Returns true when the collector config should run via built-in WebView (no OpenAPI credentials or writeMode == "webview").
pub fn needs_webview(config_path: &Path) -> bool {
    let config_path =
        std::path::absolute(config_path).unwrap_or_else(|_| config_path.to_path_buf());
    let Ok(raw) = fs::read_to_string(&config_path) else {
        return false;
    };
    let Ok(config) = serde_json::from_str::<Config>(raw.trim_start_matches('\u{feff}')) else {
        return false;
    };
    let mode = config.write_mode.trim().to_ascii_lowercase();
    if mode == "openapi" {
        return false;
    }
    if mode == "webview" {
        return true;
    }
    let root = config
        .data_root
        .clone()
        .unwrap_or_else(default_local_data_dir);
    let creds_path = resolve_credentials_file(&config_path, &config, &root);
    crate::qqdocs::Credentials::open(creds_path).is_err()
}

pub fn run(config_path: &Path, dry_run: bool) -> Value {
    run_with_app(config_path, dry_run, None, false)
}

pub fn run_with_app(
    config_path: &Path,
    dry_run: bool,
    app: Option<&tauri::AppHandle>,
    allow_reveal: bool,
) -> Value {
    let config_path =
        std::path::absolute(config_path).unwrap_or_else(|_| config_path.to_path_buf());
    let result = if cfg!(windows) {
        collect(&config_path, dry_run, app, allow_reveal, read_wechat)
    } else {
        Err("微信定时采集需要在已登录微信的 Windows 用户会话中运行。".into())
    };
    let output = match result {
        Ok(result) => json!({"ok": true, "at": Utc::now(), "dryRun": dry_run, "result": result}),
        Err(error) => json!({"ok": false, "at": Utc::now(), "dryRun": dry_run, "error": error}),
    };
    let status_path = config_path.with_extension(if dry_run {
        "dry-run.json"
    } else {
        "status.json"
    });
    if let Err(error) = write_json_value(&status_path, &output) {
        eprintln!("无法写入状态文件：{error}");
    }
    output
}

fn collect(
    config_path: &Path,
    dry_run: bool,
    app: Option<&tauri::AppHandle>,
    allow_reveal: bool,
    read_batch: impl FnOnce(&Config, i64, i64) -> Result<Batch>,
) -> Result<Value> {
    let raw = fs::read_to_string(config_path).map_err(|e| format!("读取采集配置失败：{e}"))?;
    let config: Config = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("采集配置格式错误：{e}"))?;
    let chat = config.chat.trim();
    let url = config.sheet_url.trim();
    let tab = config.sheet_name.trim();
    if chat.is_empty() || tab.is_empty() || !crate::sheet_webview::online_sheet_url_allowed(url).is_ok() {
        return Err("请配置微信群名、有效的在线表格链接和目标子表名称。".into());
    }
    let lookback = config.initial_lookback_hours.unwrap_or(24);
    if !(1..=168).contains(&lookback) {
        return Err("首次回溯小时数 initialLookbackHours 要在 1 到 168 之间。".into());
    }
    let root = config
        .data_root
        .clone()
        .unwrap_or_else(default_local_data_dir);
    if !root.is_absolute() {
        return Err("dataRoot 必须是绝对路径。".into());
    }
    let credentials_path = resolve_credentials_file(config_path, &config, &root);
    let mode = config.write_mode.trim().to_ascii_lowercase();
    let openapi_ctx = if mode == "webview" {
        None
    } else {
        match crate::qqdocs::Credentials::open(credentials_path) {
            Ok(c) if crate::qqdocs::is_qqdocs_sheet_url(url) => Some(c),
            Ok(_) => None,
            Err(err) => {
                if mode == "openapi" {
                    return Err(err);
                }
                None
            }
        }
    };
    if openapi_ctx.is_none() && app.is_none() {
        return Err("未配置腾讯文档 OpenAPI 授权，且内置网页运行时未就绪。".into());
    }

    let end_now = Utc::now().timestamp() - SETTLE_SECONDS;
    let initial = end_now - i64::from(lookback) * 3600;
    let store = root.join("wechat_reports").join("collector.sqlite");
    let key = format!(
        "{:x}",
        Sha256::digest(
            json!([chat, config.sender.trim(), config.account.trim(), url, tab])
                .to_string()
                .as_bytes(),
        )
    );

    let existing_read_only = dry_run && store.is_file();
    let mut db = if existing_read_only {
        Connection::open_with_flags(&store, OpenFlags::SQLITE_OPEN_READ_ONLY)
    } else if dry_run {
        Connection::open_in_memory()
    } else {
        fs::create_dir_all(root.join("wechat_reports"))
            .map_err(|e| format!("创建采集数据目录失败：{e}"))?;
        Connection::open(&store)
    }
    .map_err(|e| format!("无法打开采集进度数据库：{e}"))?;
    db.busy_timeout(Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    if !existing_read_only {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS wechat_cursor (
            target TEXT PRIMARY KEY, watermark INTEGER NOT NULL, source TEXT, destination TEXT
        )",
        )
        .map_err(|e| e.to_string())?;
    }
    if !dry_run {
        db.execute(
            "INSERT OR IGNORE INTO wechat_cursor(target,watermark) VALUES (?1,?2)",
            params![key, initial],
        )
        .map_err(|e| format!("初始化采集进度失败：{e}"))?;
    }
    let tx = db
        .transaction_with_behavior(if dry_run {
            TransactionBehavior::Deferred
        } else {
            TransactionBehavior::Immediate
        })
        .map_err(|e| format!("采集任务正在运行，或无法锁定进度：{e}"))?;
    let (watermark, source, destination): (i64, Option<String>, Option<String>) = tx
        .query_row(
            "SELECT watermark, source, destination FROM wechat_cursor WHERE target=?1",
            [&key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or((initial, None, None));

    // Both old and new cursors store the last successfully covered second.
    let start = watermark;
    let end = end_now.min(watermark + MAX_WINDOW_SECONDS);
    if end < watermark {
        return Err("系统时间早于采集游标，请检查 Windows 时间。".into());
    }
    let batch = read_batch(&config, start, end)?;
    let source_identity = json!([batch.account, batch.chat_id]).to_string();
    if source.as_deref().is_some_and(|old| old != source_identity) {
        return Err("微信账号或会话与首次运行时不一致，采集进度保持原值。".into());
    }
    let records = records(&batch, &config.rules)?;
    let eligible = records.len();
    let mut written = 0;
    let mut pending = 0;
    let mut destination_identity = destination;
    let backend_label = if openapi_ctx.is_some() {
        "qqdocs_openapi"
    } else {
        "webview"
    };

    if eligible > 0 || dry_run || destination_identity.is_none() {
        if let Some(ref ctx) = openapi_ctx {
            let sheet = CollectorSheet::read(ctx, url, tab)?;
            let identity = json!(sheet.identity()).to_string();
            if destination_identity
                .as_deref()
                .is_some_and(|old| old != identity)
            {
                return Err("目标在线工作表身份发生变化，采集进度保持原值。".into());
            }
            destination_identity = Some(identity);
            let cols = Columns::resolve(&sheet.rows)?;
            let rows = append_rows_from_grid(&sheet.rows, &cols, records);
            pending = rows.len();
            if !dry_run {
                sheet.append_and_verify(ctx, &rows, cols.id)?;
                written = rows.len();
            }
        } else if let Some(app_handle) = app {
            let sheet = crate::sheet_webview::read_sheet_blocking(app_handle, url, tab, allow_reveal)?;
            let identity = json!([sheet.file_key, sheet.sheet_id]).to_string();
            if destination_identity
                .as_deref()
                .is_some_and(|old| old != identity)
            {
                return Err("目标在线工作表身份发生变化，采集进度保持原值。".into());
            }
            destination_identity = Some(identity);
            let cols = Columns::resolve(&sheet.rows)?;
            let rows = append_rows_from_grid(&sheet.rows, &cols, records);
            pending = rows.len();
            if !dry_run && !rows.is_empty() {
                let start_row = sheet.header_row + sheet.rows.len();
                crate::sheet_webview::append_rows_blocking(
                    app_handle,
                    url,
                    &sheet.sheet_name,
                    start_row,
                    &rows,
                    allow_reveal,
                )?;
                written = rows.len();
            }
        }
    }
    if !dry_run {
        tx.execute(
            "UPDATE wechat_cursor SET watermark=?2, source=?3, destination=?4 WHERE target=?1",
            params![key, end, source_identity, destination_identity],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| format!("保存采集进度失败：{e}"))?;
    }
    Ok(json!({
        "start": DateTime::from_timestamp(start, 0),
        "startInclusive": false,
        "end": DateTime::from_timestamp(end, 0),
        "endInclusive": true,
        "backend": backend_label,
        "textMessages": batch.messages.len(),
        "imageMessages": batch.image_count,
        "matchedReports": eligible,
        "deduplicated": eligible - pending,
        "wouldAppend": pending,
        "written": written,
    }))
}

#[cfg(windows)]
fn read_wechat(config: &Config, start: i64, end: i64) -> Result<Batch> {
    use std::{
        io::{Read, Seek},
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        thread,
        time::Instant,
    };

    if config
        .python_exe
        .as_ref()
        .is_some_and(|path| !path.is_absolute() || !path.is_file())
    {
        return Err("pythonExe 必须指向已安装 wechatauto-replica 的 python.exe 绝对路径。".into());
    }
    let python = crate::wechatauto::resolve_python_exe(
        &default_local_data_dir(),
        config.python_exe.as_deref(),
    );
    let mut output = tempfile::tempfile().map_err(|e| e.to_string())?;
    let writer = output.try_clone().map_err(|e| e.to_string())?;
    let mut child = Command::new(python)
        .creation_flags(0x08000000)
        .args(["-I", "-X", "utf8", "-c", include_str!("read_wechat.py")])
        .args([
            config.chat.trim(),
            &start.to_string(),
            &end.to_string(),
            config.sender.trim(),
            config.account.trim(),
        ])
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动现有 Windows 微信读取器：{e}"))?;
    let max_bytes = 32 * 1024 * 1024;
    let deadline = Instant::now() + Duration::from_secs(180);
    let status = loop {
        let unreadable = output
            .metadata()
            .map_or(true, |info| info.len() > max_bytes);
        if Instant::now() >= deadline || unreadable {
            let _ = child.kill();
            let _ = child.wait();
            return Err("微信读取超时或数据量过大，采集进度保持原值。".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("无法等待微信读取器：{e}"));
            }
        }
    };
    if !status.success() {
        return Err(format!("微信读取器异常退出（{status}）。"));
    }
    output.rewind().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    output
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max_bytes {
        return Err("微信读取器返回了过多数据，采集进度保持原值。".into());
    }
    let result: Value = serde_json::from_slice(&bytes).map_err(|_| "微信读取器返回了无效数据。")?;
    if result["kind"] == "error" {
        return Err(result["error"].as_str().unwrap_or("微信读取失败。").into());
    }
    if result["kind"] != "complete" {
        return Err("微信读取器没有返回完整结果。".into());
    }
    serde_json::from_value(result).map_err(|_| "微信读取器返回的会话或消息标识无效。".into())
}

#[cfg(not(windows))]
fn read_wechat(config: &Config, _: i64, _: i64) -> Result<Batch> {
    let _ = &config.python_exe;
    Err("微信定时采集任务需要在微信已登录的 Windows 用户会话中运行。".into())
}
