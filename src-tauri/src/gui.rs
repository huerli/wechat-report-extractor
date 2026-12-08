use crate::{
    antigravity,
    clipboard_watch::{self, ClipboardMonitor},
    collector, extractor,
    models::{
        sort_records_by_occurred_at, AppSettings, CodexStatus, ExtractionResult, FaultRecord,
        ImageInspectResult, WechatAiItem,
    },
    qqdocs, sheet_webview,
    storage::{
        default_collector_config_path, default_credentials_path, default_data_dir,
        default_legacy_dirs, default_local_data_dir, write_json_value, Storage,
    },
    tencent_docs, updater, wechatauto,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

pub struct AppState {
    storage: Storage,
    records: Mutex<Vec<FaultRecord>>,
    settings: Arc<Mutex<AppSettings>>,
    clipboard_monitor: ClipboardMonitor,
    collector_config_path: PathBuf,
    collector_lock: Mutex<()>,
}

impl AppState {
    fn init(app: &AppHandle, collector_config_override: Option<PathBuf>) -> Self {
        let data_dir = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| default_data_dir());
        let legacy = default_legacy_dirs(&data_dir);
        let storage = Storage::new(data_dir, &legacy);
        let mut records = storage.load_records();
        sort_records_by_occurred_at(&mut records);
        let settings = storage.load_settings();
        let collector_config_path =
            collector_config_override.unwrap_or_else(default_collector_config_path);
        Self {
            storage,
            records: Mutex::new(records),
            settings: Arc::new(Mutex::new(settings)),
            clipboard_monitor: ClipboardMonitor::default(),
            collector_config_path,
            collector_lock: Mutex::new(()),
        }
    }

    fn credentials_path(&self, config: &Value) -> Result<PathBuf, String> {
        if let Some(path) = config["credentialsPath"].as_str() {
            return Ok(self
                .collector_config_path
                .parent()
                .ok_or("无法定位配置目录")?
                .join(path));
        }
        if config.as_object().is_some_and(|object| object.is_empty()) {
            return Ok(self
                .collector_config_path
                .with_file_name("tencent-docs.local.json"));
        }
        if let Some(root) = config["dataRoot"].as_str() {
            return Ok(PathBuf::from(root).join("tencent-docs.local.json"));
        }
        Ok(default_credentials_path())
    }
}

fn load_json_obj(path: &Path) -> Result<Value, String> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            let data: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
                .map_err(|e| format!("{}：{e}", path.display()))?;
            if data.is_object() {
                Ok(data)
            } else {
                Err(format!("配置必须是 JSON 对象：{}", path.display()))
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("无法读取 {}：{e}", path.display())),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CollectorSetupFields {
    chat: String,
    sender: String,
    sheet_url: String,
    sheet_name: String,
    initial_lookback_hours: u16,
    python_exe: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CollectorAuthorization {
    client_id: String,
    open_id: String,
    client_secret: String,
    access_token: String,
    refresh_token: String,
}

#[tauri::command]
fn wre_list_records(state: State<'_, AppState>) -> Vec<FaultRecord> {
    state.records.lock().unwrap().clone()
}

#[tauri::command]
fn wre_save_records(state: State<'_, AppState>, mut records: Vec<FaultRecord>) -> Result<(), String> {
    sort_records_by_occurred_at(&mut records);
    let mut guard = state.records.lock().unwrap();
    state.storage.save_records(&records)?;
    *guard = records;
    Ok(())
}

#[tauri::command]
fn wre_append_records(
    state: State<'_, AppState>,
    new_records: Vec<FaultRecord>,
) -> Result<Vec<FaultRecord>, String> {
    let mut guard = state.records.lock().unwrap();
    let mut updated = new_records;
    updated.extend(guard.iter().cloned());
    sort_records_by_occurred_at(&mut updated);
    state.storage.save_records(&updated)?;
    *guard = updated.clone();
    Ok(updated)
}

#[tauri::command]
fn wre_add_empty_record(state: State<'_, AppState>) -> Result<Vec<FaultRecord>, String> {
    let mut rec = FaultRecord::empty();
    {
        let settings = state.settings.lock().unwrap();
        if !settings.rules.default_device_version.trim().is_empty() {
            rec.device_version = settings.rules.default_device_version.trim().to_string();
        }
        if !settings.rules.default_owner.trim().is_empty() {
            rec.owner = settings.rules.default_owner.trim().to_string();
        }
        if !settings.rules.default_handling_status.trim().is_empty() {
            rec.handling_status = settings.rules.default_handling_status.trim().to_string();
        }
    }
    let mut guard = state.records.lock().unwrap();
    let mut updated = vec![rec];
    updated.extend(guard.iter().cloned());
    sort_records_by_occurred_at(&mut updated);
    state.storage.save_records(&updated)?;
    *guard = updated.clone();
    Ok(updated)
}

#[tauri::command]
fn wre_get_settings(state: State<'_, AppState>) -> AppSettings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn wre_save_settings(state: State<'_, AppState>, settings: AppSettings) -> Result<(), String> {
    let mut current = state.settings.lock().unwrap();
    state.storage.save_settings(&settings)?;
    *current = settings;
    Ok(())
}

#[tauri::command]
fn wre_save_wechat_filters(
    state: State<'_, AppState>,
    chat: String,
    sender_ids: String,
) -> Result<(), String> {
    let mut current = state.settings.lock().unwrap();
    if current.rules.target_chat_name == chat && current.rules.target_sender_ids == sender_ids {
        return Ok(());
    }
    let mut settings = current.clone();
    settings.rules.target_chat_name = chat;
    settings.rules.target_sender_ids = sender_ids;
    state.storage.save_settings(&settings)?;
    *current = settings;
    Ok(())
}

#[tauri::command]
fn wre_inspect_image(
    state: State<'_, AppState>,
    name: String,
    data_url: String,
) -> Result<ImageInspectResult, String> {
    let (max_h, overlap) = {
        let s = state.settings.lock().unwrap();
        (s.ai.max_slice_height, s.ai.slice_overlap)
    };
    wechatauto::inspect_image_input(name, data_url, max_h, overlap)
}

#[tauri::command]
fn wre_read_clipboard_image(state: State<'_, AppState>) -> Result<ImageInspectResult, String> {
    let (max_h, overlap) = {
        let s = state.settings.lock().unwrap();
        (s.ai.max_slice_height, s.ai.slice_overlap)
    };
    clipboard_watch::read_clipboard_image(max_h, overlap)
}

#[tauri::command]
fn wre_read_clipboard_text() -> Result<String, String> {
    clipboard_watch::read_clipboard_text()
}

#[tauri::command]
fn wre_set_clipboard_watch(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> bool {
    state
        .clipboard_monitor
        .set_enabled(enabled, app, state.settings.clone())
}

#[tauri::command]
fn wre_get_clipboard_watch(state: State<'_, AppState>) -> bool {
    state.clipboard_monitor.is_enabled()
}

#[tauri::command]
async fn wre_test_ai_connection(state: State<'_, AppState>) -> Result<String, String> {
    let ai = state.settings.lock().unwrap().ai.clone();
    extractor::test_ai_connection(&ai).await
}

#[tauri::command]
async fn wre_check_agy_usage(agy_bin: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || antigravity::usage(&agy_bin))
        .await
        .map_err(|e| format!("查询 Gemini 额度失败：{e}"))?
}

#[tauri::command]
async fn wre_check_codex_status(
    state: State<'_, AppState>,
    codex_bin: Option<String>,
) -> Result<CodexStatus, String> {
    let bin = codex_bin
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.settings.lock().unwrap().ai.codex_bin.clone());
    tauri::async_runtime::spawn_blocking(move || extractor::check_codex_status(&bin))
        .await
        .map_err(|e| format!("检测 Codex 状态失败：{e}"))
}

#[tauri::command]
fn wre_launch_codex_login(
    state: State<'_, AppState>,
    codex_bin: Option<String>,
) -> Result<String, String> {
    let bin = codex_bin
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.settings.lock().unwrap().ai.codex_bin.clone());
    extractor::launch_codex_login(&bin)
}

#[tauri::command]
fn wre_get_wechat_read_mode() -> &'static str {
    #[cfg(target_os = "linux")]
    if wechatauto::x11::is_available() {
        return "clipboard-x11";
    }
    if cfg!(windows) {
        "direct"
    } else if cfg!(target_os = "linux") {
        "clipboard"
    } else {
        "manual"
    }
}

#[tauri::command]
async fn wre_read_wechat_chat(
    app: AppHandle,
    state: State<'_, AppState>,
    chat: String,
    start: String,
    end: Option<String>,
    sender: Option<String>,
    image_events: tauri::ipc::Channel<wechatauto::ChatImageEvent>,
    copy_from_wechat: Option<bool>,
) -> Result<wechatauto::ChatContent, String> {
    #[cfg(windows)]
    {
        let _ = copy_from_wechat;
        let app_local_data = app
            .path()
            .app_local_data_dir()
            .unwrap_or_else(|_| default_local_data_dir());
        let (max_h, overlap) = {
            let s = state.settings.lock().unwrap();
            (s.ai.max_slice_height, s.ai.slice_overlap)
        };
        let python_exe = load_json_obj(&state.collector_config_path)
            .ok()
            .and_then(|cfg| cfg["pythonExe"].as_str().map(PathBuf::from))
            .filter(|p| !p.as_os_str().is_empty());
        tauri::async_runtime::spawn_blocking(move || {
            wechatauto::read_chat(
                app_local_data,
                python_exe,
                chat,
                start,
                end,
                sender,
                max_h,
                overlap,
                |event| {
                    image_events
                        .send(event)
                        .map_err(|e| format!("无法传送微信图片：{e}"))
                },
            )
        })
        .await
        .map_err(|e| format!("微信消息读取任务失败：{e}"))?
    }
    #[cfg(target_os = "linux")]
    {
        let _ = (app, state, chat);
        let content = tauri::async_runtime::spawn_blocking(move || {
            wechatauto::clipboard::read_chat(
                &start,
                end.as_deref(),
                sender.as_deref(),
                copy_from_wechat.unwrap_or(false),
            )
        })
        .await
        .map_err(|e| format!("微信消息读取任务失败：{e}"))??;
        image_events
            .send(wechatauto::ChatImageEvent::Complete)
            .map_err(|e| format!("无法返回微信消息读取结果：{e}"))?;
        Ok(content)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (app, state, chat, start, end, sender, image_events, copy_from_wechat);
        Err("请在微信中复制报活文本，再使用「读取剪贴板」。".into())
    }
}

#[tauri::command]
fn wre_extract_from_text(
    state: State<'_, AppState>,
    text: String,
) -> Result<ExtractionResult, String> {
    let rules = state.settings.lock().unwrap().rules.clone();
    extractor::extract_from_text_local(&text, &rules)
}

#[tauri::command]
async fn wre_extract_from_wechat(
    state: State<'_, AppState>,
    items: Vec<WechatAiItem>,
    progress: tauri::ipc::Channel<(usize, usize)>,
) -> Result<ExtractionResult, String> {
    let ai = state.settings.lock().unwrap().ai.clone();
    extractor::extract_from_wechat_ai(ai, items, |current, total| {
        let _ = progress.send((current, total));
    })
    .await
}

#[tauri::command]
fn wre_copy_for_tencent_docs(
    state: State<'_, AppState>,
    record_ids: Vec<String>,
) -> Result<Value, String> {
    let td_cfg = state.settings.lock().unwrap().tencent_docs.clone();
    let mut guard = state.records.lock().unwrap();
    let selected: Vec<FaultRecord> = if record_ids.is_empty() {
        guard.iter().filter(|r| !r.synced).cloned().collect()
    } else {
        guard
            .iter()
            .filter(|r| record_ids.iter().any(|id| id == &r.id))
            .cloned()
            .collect()
    };

    if selected.is_empty() {
        return Err("没有可复制的报活记录（请勾选记录或取消仅未填入筛选）。".into());
    }

    let tsv = tencent_docs::format_tencent_tsv(
        &selected,
        td_cfg.include_header_on_copy,
        td_cfg.prepend_empty_seq_col,
    );
    clipboard_watch::write_clipboard_text(&tsv)?;

    if td_cfg.auto_mark_synced_on_copy {
        for rec in guard.iter_mut() {
            if selected.iter().any(|s| s.id == rec.id) {
                rec.synced = true;
            }
        }
        state.storage.save_records(&guard)?;
    }

    Ok(json!({
        "count": selected.len(),
        "autoMarkedSynced": td_cfg.auto_mark_synced_on_copy,
        "records": guard.clone()
    }))
}

#[tauri::command]
async fn wre_push_to_tencent_docs_api(
    state: State<'_, AppState>,
    record_ids: Vec<String>,
) -> Result<Value, String> {
    let td_cfg = state.settings.lock().unwrap().tencent_docs.clone();
    let selected: Vec<FaultRecord> = {
        let guard = state.records.lock().unwrap();
        if record_ids.is_empty() {
            guard.iter().filter(|r| !r.synced).cloned().collect()
        } else {
            guard
                .iter()
                .filter(|r| record_ids.iter().any(|id| id == &r.id))
                .cloned()
                .collect()
        }
    };

    let message = tencent_docs::push_records_to_webhook(&td_cfg, &selected).await?;
    let updated = {
        let mut guard = state.records.lock().unwrap();
        for rec in guard.iter_mut() {
            if selected.iter().any(|s| s.id == rec.id) {
                rec.synced = true;
            }
        }
        state.storage.save_records(&guard)?;
        guard.clone()
    };

    Ok(json!({
        "message": message,
        "count": selected.len(),
        "records": updated
    }))
}

#[tauri::command]
fn wre_open_online_sheet_window(app: AppHandle, url: Option<String>) -> Result<(), String> {
    sheet_webview::open_login_window(&app, url.as_deref().unwrap_or(""))
}

#[tauri::command]
async fn wre_push_to_qqdocs(
    app: AppHandle,
    record_ids: Vec<String>,
    sheet_url: Option<String>,
    sheet_name: Option<String>,
    dry_run: Option<bool>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let selected: Vec<FaultRecord> = {
            let guard = state.records.lock().unwrap();
            if record_ids.is_empty() {
                guard.iter().filter(|r| !r.synced).cloned().collect()
            } else {
                guard
                    .iter()
                    .filter(|r| record_ids.iter().any(|id| id == &r.id))
                    .cloned()
                    .collect()
            }
        };
        if selected.is_empty() {
            return Err("没有可写入的报活记录（请勾选记录或取消仅未同步筛选）。".into());
        }
        let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
        let settings = state.settings.lock().unwrap().clone();
        let url = sheet_url
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let u = settings.tencent_docs.target_online_url.trim();
                (!u.is_empty()).then(|| u.to_string())
            })
            .or_else(|| {
                cfg["sheetUrl"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .ok_or("请先填写目标在线表格链接。")?;
        let tab = sheet_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let t = settings.tencent_docs.target_online_sheet.trim();
                (!t.is_empty()).then(|| t.to_string())
            })
            .or_else(|| {
                cfg["sheetName"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_default();
        let is_dry = dry_run.unwrap_or(false);
        let cred_path = state.credentials_path(&cfg).ok();
        let openapi_creds = cred_path
            .and_then(|p| qqdocs::Credentials::open(p).ok())
            .filter(|_| qqdocs::is_qqdocs_sheet_url(&url));

        let mut res = if let Some(creds) = openapi_creds {
            match qqdocs::append_fault_records(&creds, &url, &tab, &selected, is_dry) {
                Ok(r) => r,
                Err(_) => sheet_webview::append_fault_records_blocking(
                    &app, &url, &tab, &selected, is_dry, true,
                )?,
            }
        } else {
            sheet_webview::append_fault_records_blocking(
                &app, &url, &tab, &selected, is_dry, true,
            )?
        };
        if !is_dry {
            let mut guard = state.records.lock().unwrap();
            for rec in guard.iter_mut() {
                if selected.iter().any(|s| s.id == rec.id) {
                    rec.synced = true;
                }
            }
            state.storage.save_records(&guard)?;
            res["records"] = serde_json::to_value(guard.clone()).unwrap_or(Value::Null);
        }
        Ok(res)
    })
    .await
    .map_err(|e| format!("写入在线表格任务异常：{e}"))?
}

#[tauri::command]
fn wre_load_collector_setup(state: State<'_, AppState>) -> Result<Value, String> {
    let _guard = state
        .collector_lock
        .try_lock()
        .map_err(|_| "采集器正在处理配置。")?;
    let config = load_json_obj(&state.collector_config_path)?;
    let credential_path = state.credentials_path(&config)?;
    let credentials = load_json_obj(&credential_path)?;
    let auth = credentials.get("qqdocs_openapi").unwrap_or(&credentials);
    let exe_path = std::env::current_exe().ok();
    Ok(json!({
        "path": state.collector_config_path,
        "credentialsPath": credential_path,
        "exePath": exe_path,
        "fields": config,
        "authorization": {
            "clientId": auth["clientId"],
            "openId": auth["openId"]
        },
        "hasCredentials": qqdocs::Credentials::open(credential_path).is_ok(),
        "hasWebviewProfile": sheet_webview::has_saved_webview_profile(),
    }))
}

#[tauri::command]
fn wre_save_collector_setup(
    state: State<'_, AppState>,
    fields: CollectorSetupFields,
    authorization: CollectorAuthorization,
) -> Result<(), String> {
    let _guard = state
        .collector_lock
        .try_lock()
        .map_err(|_| "采集器正在运行，请稍后再保存。")?;
    if fields.chat.trim().is_empty()
        || fields.sheet_name.trim().is_empty()
        || sheet_webview::online_sheet_url_allowed(fields.sheet_url.trim()).is_err()
        || !(1..=168).contains(&fields.initial_lookback_hours)
    {
        return Err(
            "请填写群名、有效的在线表格链接、子表名称，以及 1 至 168 小时的回溯范围。".into(),
        );
    }
    let mut config = load_json_obj(&state.collector_config_path)?;
    let parent = state
        .collector_config_path
        .parent()
        .ok_or("无法定位配置目录")?;
    let path = state.credentials_path(&config)?;
    if path == state.collector_config_path {
        return Err("采集配置和授权配置必须使用不同文件。".into());
    }
    if config.as_object().is_some_and(|object| object.is_empty()) {
        config["credentialsPath"] = json!("tencent-docs.local.json");
    }

    let any_auth_input = [
        &authorization.client_id,
        &authorization.open_id,
        &authorization.client_secret,
        &authorization.access_token,
        &authorization.refresh_token,
    ]
    .iter()
    .any(|v| !v.trim().is_empty());

    if any_auth_input {
        let mut credentials = load_json_obj(&path)?;
        let before = credentials.clone();
        let auth = if credentials.get("qqdocs_openapi").is_some() {
            &mut credentials["qqdocs_openapi"]
        } else {
            &mut credentials
        };
        if !auth.is_object() {
            return Err("腾讯文档授权配置格式错误。".into());
        }
        for (key, value) in [
            ("clientId", authorization.client_id),
            ("openId", authorization.open_id),
            ("clientSecret", authorization.client_secret),
            ("accessToken", authorization.access_token),
            ("refreshToken", authorization.refresh_token),
        ] {
            let value = value.trim();
            if !value.is_empty() && auth[key].as_str() != Some(value) {
                auth[key] = json!(value);
                if key == "accessToken" {
                    auth["expiresAt"] = json!(0);
                }
            }
        }
        qqdocs::Credentials::validate_json(credentials.clone())?;
        if credentials != before {
            let credential_dir = path.parent().ok_or("无法定位授权配置目录")?;
            fs::create_dir_all(credential_dir).map_err(|e| format!("无法创建授权目录：{e}"))?;
            write_json_value(&path, &credentials)
                .map_err(|e| format!("无法保存腾讯文档授权：{e}"))?;
        }
    }

    let edited = serde_json::to_value(&fields).map_err(|e| e.to_string())?;
    config
        .as_object_mut()
        .unwrap()
        .extend(edited.as_object().unwrap().clone());
    fs::create_dir_all(parent).map_err(|e| format!("无法创建配置目录：{e}"))?;
    write_json_value(&state.collector_config_path, &config)
        .map_err(|e| format!("无法保存采集配置：{e}"))?;

    {
        let mut settings = state.settings.lock().unwrap();
        settings.tencent_docs.target_online_url = fields.sheet_url.trim().to_string();
        settings.tencent_docs.target_online_sheet = fields.sheet_name.trim().to_string();
        let _ = state.storage.save_settings(&settings);
    }
    Ok(())
}

#[tauri::command]
async fn wre_dry_run_collector(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _guard = state
            .collector_lock
            .try_lock()
            .map_err(|_| "采集器正在运行。")?;
        Ok(collector::run_with_app(
            &state.collector_config_path,
            true,
            Some(&app),
            true,
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn wre_run_collector_now(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _guard = state
            .collector_lock
            .try_lock()
            .map_err(|_| "采集器正在运行。")?;
        Ok(collector::run_with_app(
            &state.collector_config_path,
            false,
            Some(&app),
            true,
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn wre_export_csv_file(
    app: AppHandle,
    state: State<'_, AppState>,
    record_ids: Vec<String>,
) -> Result<Option<String>, String> {
    let selected: Vec<FaultRecord> = {
        let guard = state.records.lock().unwrap();
        if record_ids.is_empty() {
            guard.clone()
        } else {
            guard
                .iter()
                .filter(|r| record_ids.iter().any(|id| id == &r.id))
                .cloned()
                .collect()
        }
    };
    if selected.is_empty() {
        return Err("当前没有可导出的记录。".into());
    }

    let default_name = format!(
        "报活故障台账_{}.csv",
        chrono::Local::now().format("%Y%m%d_%H%M%S")
    );
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app
            .dialog()
            .file()
            .set_file_name(&default_name)
            .add_filter("CSV 表格（UTF-8）", &["csv"]);
        if let Some(win) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&win);
        }
        let Some(file_path) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let target = file_path
            .into_path()
            .map_err(|e| format!("无法获取保存路径：{e}"))?;
        let csv = tencent_docs::format_csv_utf8_bom(&selected);
        fs::write(&target, csv).map_err(|e| format!("写入 CSV 文件失败：{e}"))?;
        Ok(Some(target.to_string_lossy().to_string()))
    })
    .await
    .map_err(|e| format!("导出 CSV 失败：{e}"))?
}

#[tauri::command]
fn wre_open_external_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("仅支持打开 http:// 或 https:// 链接。".into());
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .spawn()
            .map_err(|e| format!("打开浏览器失败：{e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("打开浏览器失败：{e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("打开浏览器失败：{e}"))?;
    }
    Ok(())
}

pub fn launch(collector_config_override: Option<PathBuf>) -> Result<(), String> {
    let cancel_state = Arc::new(updater::UpdateCancelState::default());
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(cancel_state)
        .setup(move |app| {
            let state = AppState::init(app.handle(), collector_config_override.clone());
            app.manage(state);
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                if let Some(state) = window.try_state::<AppState>() {
                    state.clipboard_monitor.stop();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            wre_list_records,
            wre_save_records,
            wre_append_records,
            wre_add_empty_record,
            wre_get_settings,
            wre_save_settings,
            wre_save_wechat_filters,
            wre_inspect_image,
            wre_read_clipboard_image,
            wre_read_clipboard_text,
            wre_set_clipboard_watch,
            wre_get_clipboard_watch,
            wre_test_ai_connection,
            wre_check_agy_usage,
            wre_check_codex_status,
            wre_launch_codex_login,
            wre_get_wechat_read_mode,
            wre_read_wechat_chat,
            wre_extract_from_text,
            wre_extract_from_wechat,
            wre_copy_for_tencent_docs,
            wre_push_to_tencent_docs_api,
            wre_push_to_qqdocs,
            wre_open_online_sheet_window,
            wre_load_collector_setup,
            wre_save_collector_setup,
            wre_dry_run_collector,
            wre_run_collector_now,
            wre_export_csv_file,
            wre_open_external_url,
            updater::check_updates,
            updater::download_update,
            updater::cancel_update,
            updater::install_update,
        ])
        .run(tauri::generate_context!())
        .map_err(|e| format!("启动桌面应用失败：{e}"))
}
