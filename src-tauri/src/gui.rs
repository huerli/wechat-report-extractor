use crate::{
    antigravity,
    clipboard_watch::{self, ClipboardMonitor},
    collector, extractor,
    models::{
        sort_records_by_acquired_then_occurred, AppSettings, CodexStatus, ExtractionResult,
        FaultRecord,
        ImageInspectResult, ServiceEndpoint, WechatAiItem,
    },
    platform_client, qqdocs, report_config::{self, load_json_obj}, sheet_sync, sheet_webview,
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
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex, MutexGuard, TryLockError},
};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

const EXPIRED_PREVIEW: &str = "预览已失效，请重新预览差异";

struct SheetPreview {
    id: String,
    task: sheet_sync::SyncTaskConfig,
    plan: sheet_sync::SyncPlan,
    applied: bool,
}

impl SheetPreview {
    fn response(&self) -> Value {
        self.plan.preview(&self.id, self.applied)
    }
}

pub struct AppState {
    storage: Storage,
    records: Mutex<Vec<FaultRecord>>,
    settings: Arc<Mutex<AppSettings>>,
    clipboard_monitor: ClipboardMonitor,
    collector_config_path: PathBuf,
    collector_lock: Mutex<()>,
    push_lock: Mutex<()>,
    sheet_operation: Mutex<()>,
    sheet_preview: Mutex<Option<SheetPreview>>,
}

impl AppState {
    // Only real operations exclude one another. A late discard from the WebView
    // must not reject the next preview or queue a second write.
    fn begin_sheet_operation(&self) -> Result<MutexGuard<'_, ()>, String> {
        match self.sheet_operation.try_lock() {
            Ok(guard) => Ok(guard),
            Err(TryLockError::WouldBlock) => Err("多表同步正在进行，请稍后重试".into()),
            Err(TryLockError::Poisoned(err)) => {
                // The previous worker unwound. Its cached plan cannot be replayed.
                let guard = err.into_inner();
                self.discard_preview_if(|_| true);
                self.sheet_operation.clear_poison();
                Ok(guard)
            }
        }
    }

    fn preview_slot(&self) -> MutexGuard<'_, Option<SheetPreview>> {
        self.sheet_preview
            .lock()
            .unwrap_or_else(|err| err.into_inner())
    }

    fn discard_preview_if(&self, matches: impl FnOnce(&SheetPreview) -> bool) {
        // Detach under the cache lock, but release the full table outside it.
        let old = self.preview_slot().take_if(|preview| matches(preview));
        drop(old);
    }

    fn init(app: &AppHandle, collector_config_override: Option<PathBuf>) -> Self {
        let data_dir = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| default_data_dir());
        let legacy = default_legacy_dirs(&data_dir);
        let storage = Storage::new(data_dir, &legacy);
        let mut records = storage.load_records();
        sort_records_by_acquired_then_occurred(&mut records);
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
            push_lock: Mutex::new(()),
            sheet_operation: Mutex::new(()),
            sheet_preview: Mutex::new(None),
        }
    }

    fn credentials_path(&self, config: &Value) -> Result<PathBuf, String> {
        report_config::credentials_path(&self.collector_config_path, config)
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
    let mut guard = state.records.lock().unwrap();
    *guard = state.storage.load_records();
    sort_records_by_acquired_then_occurred(&mut guard);
    guard.clone()
}

#[tauri::command]
fn wre_save_records(state: State<'_, AppState>, mut records: Vec<FaultRecord>) -> Result<(), String> {
    sort_records_by_acquired_then_occurred(&mut records);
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
    let mut known: std::collections::HashSet<_> = guard.iter().map(|r| r.id.clone()).collect();
    let fallback_acquired_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut updated: Vec<_> = new_records
        .into_iter()
        .filter(|r| known.insert(r.id.clone()))
        .map(|mut r| {
            if r.created_at.trim().is_empty() {
                r.created_at = fallback_acquired_at.clone();
            }
            r
        })
        .collect();
    updated.extend(guard.iter().cloned());
    sort_records_by_acquired_then_occurred(&mut updated);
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
    sort_records_by_acquired_then_occurred(&mut updated);
    state.storage.save_records(&updated)?;
    *guard = updated.clone();
    Ok(updated)
}

#[tauri::command]
fn wre_get_settings(state: State<'_, AppState>) -> AppSettings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn wre_save_settings(state: State<'_, AppState>, mut settings: AppSettings) -> Result<(), String> {
    crate::storage::merge_preset_endpoints(&mut settings.endpoints);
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
    skip_mark_synced: Option<bool>,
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

    let mark_synced = td_cfg.auto_mark_synced_on_copy && !skip_mark_synced.unwrap_or(false);
    if mark_synced {
        for rec in guard.iter_mut() {
            if selected.iter().any(|s| s.id == rec.id) {
                rec.synced = true;
            }
        }
        state.storage.save_records(&guard)?;
    }

    Ok(json!({
        "count": selected.len(),
        "autoMarkedSynced": mark_synced,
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
// WebView2 window creation deadlocks in a synchronous Windows IPC command; keep async.
async fn wre_open_online_sheet_window(app: AppHandle, url: Option<String>) -> Result<(), String> {
    sheet_webview::open_login_window(&app, url.as_deref().unwrap_or(""))
}

#[tauri::command]
fn wre_qqdocs_config_get(state: State<'_, AppState>) -> Result<Value, String> {
    let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
    let path = state.credentials_path(&cfg)?;
    Ok(qqdocs::config_view(&path))
}

#[tauri::command]
fn wre_qqdocs_config_save(state: State<'_, AppState>, params: Value) -> Result<Value, String> {
    let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
    let path = state.credentials_path(&cfg)?;
    qqdocs::save_config_from_params(&path, &params)
}

#[tauri::command]
async fn wre_qqdocs_exchange_code(
    state: State<'_, AppState>,
    code: String,
) -> Result<Value, String> {
    let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
    let path = state.credentials_path(&cfg)?;
    tauri::async_runtime::spawn_blocking(move || qqdocs::exchange_code(&path, &code))
        .await
        .map_err(|e| format!("换取腾讯文档授权码失败：{e}"))?
}

#[tauri::command]
async fn wre_qqdocs_refresh_token(state: State<'_, AppState>) -> Result<Value, String> {
    let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
    let path = state.credentials_path(&cfg)?;
    tauri::async_runtime::spawn_blocking(move || qqdocs::refresh_token_now(&path))
        .await
        .map_err(|e| format!("刷新腾讯文档令牌失败：{e}"))?
}

#[tauri::command]
async fn wre_qqdocs_oauth_start(state: State<'_, AppState>) -> Result<Value, String> {
    let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
    let path = state.credentials_path(&cfg)?;
    let state_token = uuid::Uuid::new_v4().to_string();
    let (auth_url, redirect_uri) = qqdocs::build_authorize_url(&path, &state_token)?;

    let parsed_redirect = url::Url::parse(redirect_uri.trim())
        .map_err(|_| "回调地址（Redirect URI）格式无效".to_string())?;
    let host = parsed_redirect.host_str().unwrap_or("").to_ascii_lowercase();
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost");

    if !is_loopback {
        wre_open_external_url(auth_url.clone())?;
        return Ok(json!({
            "authorized": false,
            "manual": true,
            "authorizeUrl": auth_url,
            "message": "已在浏览器打开腾讯文档授权页。同意授权后，请复制跳转后的完整网址粘贴到下方「手动换取授权码」框中。",
        }));
    }

    let port = parsed_redirect.port().unwrap_or(18765);
    let bind_addr = format!("127.0.0.1:{port}");
    let auth_url_open = auth_url.clone();

    tauri::async_runtime::spawn_blocking(move || {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind(&bind_addr).map_err(|e| {
            format!("无法监听本地回调端口 {bind_addr}（{e}），请更换 Redirect URI 端口或使用手动换取授权码。")
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("设置本地监听非阻塞模式失败：{e}"))?;

        wre_open_external_url(auth_url_open)?;

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        let received_code: String = loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req_head = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req_head.lines().next().unwrap_or("");
                    let req_path = first_line.split_whitespace().nth(1).unwrap_or("/");
                    let dummy = format!("http://127.0.0.1{req_path}");
                    let parsed = url::Url::parse(&dummy).ok();
                    let code = parsed.as_ref().and_then(|u| {
                        u.query_pairs()
                            .find(|(k, _)| k == "code")
                            .map(|(_, v)| v.into_owned())
                    });
                    let cb_state = parsed.as_ref().and_then(|u| {
                        u.query_pairs()
                            .find(|(k, _)| k == "state")
                            .map(|(_, v)| v.into_owned())
                    });
                    if let Some(c) = code.filter(|s| !s.trim().is_empty()) {
                        let state_ok = cb_state.as_deref() == Some(state_token.as_str());
                        let (status_line, html) = if state_ok {
                            (
                                "HTTP/1.1 200 OK",
                                "<!doctype html><meta charset='utf-8'><title>授权成功</title><body style='font-family:sans-serif;padding:40px;text-align:center'><h2>✓ 腾讯文档 OpenAPI 授权回调已接收</h2><p>可以关闭此页面，返回「微信报活提取器」查看授权结果。</p></body>",
                            )
                        } else {
                            (
                                "HTTP/1.1 400 Bad Request",
                                "<!doctype html><meta charset='utf-8'><title>校验失败</title><body style='font-family:sans-serif;padding:40px;text-align:center'><h2>授权 state 校验不一致</h2><p>请返回工具重新发起授权。</p></body>",
                            )
                        };
                        let resp = format!(
                            "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                            html.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                        if !state_ok {
                            return Err("OAuth 回调 state 校验失败，请重新点击授权。".into());
                        }
                        break c;
                    } else {
                        let html = "<!doctype html><meta charset='utf-8'><body style='font-family:sans-serif;padding:30px'>等待授权回调…</body>";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                            html.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        return Err("等待腾讯文档浏览器授权回调超时（180 秒）。若浏览器已跳转到回调页，可复制网址粘贴到下方手动换取。".into());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(e) => {
                    return Err(format!("接收 OAuth 本地回调失败：{e}"));
                }
            }
        };

        let config = qqdocs::exchange_code(&path, &received_code)?;
        Ok(json!({
            "authorized": true,
            "manual": false,
            "config": config,
        }))
    })
    .await
    .map_err(|e| format!("腾讯文档 OAuth 授权任务异常：{e}"))?
}

#[tauri::command]
fn wre_import_his_sim_config(
    state: State<'_, AppState>,
    include_endpoints: Option<bool>,
    include_targets: Option<bool>,
    include_qqdocs: Option<bool>,
) -> Result<Value, String> {
    let want_ep = include_endpoints.unwrap_or(true);
    let want_targets = include_targets.unwrap_or(true);
    let want_qq = include_qqdocs.unwrap_or(true);

    let found = platform_client::discover_his_sim_tools_config();
    if found.source_dirs.is_empty() {
        return Err("未在本机发现 his-sim-tools 的配置目录（config.ini / online_sheet_ledger.json），请手动添加或先在 his-sim-tools 保存配置。".into());
    }

    let mut endpoints_imported = 0usize;
    let mut targets_imported = 0usize;
    let mut qqdocs_imported = false;

    let updated_settings = {
        let mut settings = state.settings.lock().unwrap();
        if want_ep {
            for mut ep in found.endpoints {
                ep.preset = toolbox_endpoints::is_preset_key(&ep.name);
                let norm_url = toolbox_endpoints::normalize_endpoint_url(&ep.url);
                if let Some(existing) = settings.endpoints.iter_mut().find(|cur| {
                    cur.name.eq_ignore_ascii_case(&ep.name)
                        || (!norm_url.is_empty()
                            && toolbox_endpoints::normalize_endpoint_url(&cur.url) == norm_url)
                }) {
                    let mut filled = false;
                    if existing.user.trim().is_empty() && !ep.user.trim().is_empty() {
                        existing.user = ep.user.clone();
                        filled = true;
                    }
                    if existing.password.trim().is_empty() && !ep.password.trim().is_empty() {
                        existing.password = ep.password.clone();
                        filled = true;
                    }
                    if existing.label.trim().is_empty() && !ep.label.trim().is_empty() {
                        existing.label = ep.label.clone();
                    }
                    existing.preset = toolbox_endpoints::is_preset_key(&existing.name);
                    if filled {
                        endpoints_imported += 1;
                    }
                } else {
                    settings.endpoints.push(ep);
                    endpoints_imported += 1;
                }
            }
            crate::storage::merge_preset_endpoints(&mut settings.endpoints);
            if settings.active_endpoint.trim().is_empty() && !settings.endpoints.is_empty() {
                settings.active_endpoint = "__auto__".into();
            }
        }
        if want_targets {
            for t in found.online_targets {
                let exists = settings
                    .tencent_docs
                    .online_targets
                    .iter()
                    .any(|cur| cur.url.trim() == t.url.trim() && cur.sheet_name.trim() == t.sheet_name.trim());
                if !exists {
                    settings.tencent_docs.online_targets.push(t);
                    targets_imported += 1;
                }
            }
        }
        state.storage.save_settings(&settings)?;
        settings.clone()
    };

    if want_qq {
        if let Some(qq_val) = found.qqdocs_openapi {
            if let Ok(cfg) = load_json_obj(&state.collector_config_path) {
                if let Ok(cred_path) = state.credentials_path(&cfg) {
                    if qqdocs::Credentials::open(cred_path.clone()).is_err()
                        && qqdocs::save_config_from_params(&cred_path, &qq_val).is_ok()
                    {
                        qqdocs_imported = true;
                    }
                }
            }
        }
    }

    Ok(json!({
        "endpointsImported": endpoints_imported,
        "targetsImported": targets_imported,
        "qqdocsImported": qqdocs_imported,
        "sourceDirs": found.source_dirs,
        "settings": updated_settings,
    }))
}

#[tauri::command]
async fn wre_test_endpoint(endpoint: ServiceEndpoint) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || platform_client::test_endpoint_connection(&endpoint))
        .await
        .map_err(|e| format!("测试服务节点连接异常：{e}"))?
}

#[tauri::command]
async fn wre_verify_locomotives(
    app: AppHandle,
    record_ids: Vec<String>,
    endpoint_name: String,
    include_evidence: bool,
    auto_apply: bool,
    hint_text: Option<String>,
    progress: tauri::ipc::Channel<Value>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let (endpoints, fallback_hint) = {
            let s = state.settings.lock().unwrap();
            (s.endpoints.clone(), s.rules.target_chat_name.clone())
        };
        let mut records_snapshot = state.records.lock().unwrap().clone();
        let target_set: std::collections::HashSet<String> = record_ids.into_iter().collect();

        let hint_text = hint_text.unwrap_or(fallback_hint);
        let endpoint_name = if endpoint_name == "__active__" {
            let settings = state.settings.lock().unwrap();
            platform_client::automatic_endpoint(
                report_config::active_endpoint(&settings), &endpoints, &hint_text,
            ).to_owned()
        } else { endpoint_name };
        let opts = platform_client::VerifyOptions {
            endpoint_name,
            include_evidence,
            auto_apply,
            hint_text,
        };
        let summary = platform_client::verify_records_on_endpoints(
            &mut records_snapshot,
            &target_set,
            &endpoints,
            &opts,
            |current, total, loco| {
                let _ = progress.send(json!({
                    "current": current,
                    "total": total,
                    "loco": loco,
                }));
            },
        )?;

        // Merge verification & applied fields back into live records while preserving concurrent edits on unrelated rows.
        let updated = {
            let mut guard = state.records.lock().unwrap();
            let by_id: std::collections::HashMap<String, FaultRecord> = records_snapshot
                .into_iter()
                .map(|r| (r.id.clone(), r))
                .collect();
            for rec in guard.iter_mut() {
                if let Some(next) = by_id.get(&rec.id) {
                    if target_set.is_empty() || target_set.contains(&rec.id) {
                        rec.loco_verification = next.loco_verification.clone();
                        if auto_apply {
                            rec.locomotive_no = next.locomotive_no.clone();
                            rec.device_version = next.device_version.clone();
                        }
                    }
                }
            }
            state.storage.save_records(&guard)?;
            guard.clone()
        };

        Ok(json!({
            "summary": summary,
            "records": updated,
        }))
    })
    .await
    .map_err(|e| format!("核对机车号任务异常：{e}"))?
}

#[tauri::command]
async fn wre_search_loco_candidates(
    state: State<'_, AppState>,
    endpoint_name: String,
    query: String,
) -> Result<Vec<Value>, String> {
    let endpoints = state.settings.lock().unwrap().endpoints.clone();
    tauri::async_runtime::spawn_blocking(move || {
        platform_client::search_loco_candidates(&endpoints, &endpoint_name, &query)
    })
    .await
    .map_err(|e| format!("查询机车号失败：{e}"))?
}

#[tauri::command]
fn wre_clean_locos_local(
    state: State<'_, AppState>,
    record_ids: Vec<String>,
) -> Result<Value, String> {
    let target_set: std::collections::HashSet<String> = record_ids.into_iter().collect();
    let mut guard = state.records.lock().unwrap();
    let mut changed = 0usize;
    for rec in guard.iter_mut() {
        if !target_set.is_empty() && !target_set.contains(&rec.id) {
            continue;
        }
        let cleaned = platform_client::clean_loco_code(&rec.locomotive_no);
        if !cleaned.is_empty() && cleaned != rec.locomotive_no.trim() {
            rec.locomotive_no = cleaned;
            changed += 1;
        }
    }
    if changed > 0 {
        state.storage.save_records(&guard)?;
    }
    Ok(json!({
        "changed": changed,
        "records": guard.clone(),
    }))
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
        let _push = state.push_lock.lock().map_err(|_| "在线表写入锁异常")?;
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
        let (url, tab) = report_config::sheet(
            &settings, &cfg, sheet_url.as_deref(), sheet_name.as_deref(), None,
        )?;
        if url.is_empty() {
            return Err("请先填写目标在线表格链接。".into());
        }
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
async fn wre_tencent_mcp(
    window: tauri::WebviewWindow,
    action: String,
    token: Option<String>,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("请从应用主窗口管理腾讯文档授权".into());
    }
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sync_state = app
            .try_state::<AppState>()
            .filter(|_| matches!(action.as_str(), "finish" | "save" | "forget"));
        let _operation = sync_state
            .as_ref()
            .map(|s| s.begin_sheet_operation())
            .transpose()?;
        let result = crate::tencent_mcp::connection(&action, token)?;
        if let Some(state) = &sync_state {
            state.discard_preview_if(|p| p.task.use_tencent_mcp);
        }
        Ok(result)
    })
    .await
    .map_err(|_| "管理腾讯文档授权时发生错误".to_string())?
}

#[tauri::command]
fn wre_sheet_sync_list() -> Result<Value, String> {
    Ok(json!({
        "tasks": sheet_sync::load_tasks(),
        "logs": sheet_sync::load_logs(),
    }))
}

#[tauri::command]
fn wre_sheet_sync_save_task(task: sheet_sync::SyncTaskConfig) -> Result<Value, String> {
    let (saved, tasks) = sheet_sync::save_task(task)?;
    Ok(json!({
        "task": saved,
        "tasks": tasks,
    }))
}

#[tauri::command]
fn wre_sheet_sync_delete_task(id: String) -> Result<Value, String> {
    let tasks = sheet_sync::delete_task(&id)?;
    Ok(json!({ "tasks": tasks }))
}

#[tauri::command]
fn wre_sheet_sync_import_his_sim() -> Result<Value, String> {
    sheet_sync::import_from_his_sim_tools()
}

#[tauri::command]
async fn wre_sheet_sync_discard(app: AppHandle, preview_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state.discard_preview_if(|p| p.id == preview_id);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn wre_sheet_sync_preview(
    app: AppHandle,
    task: sheet_sync::SyncTaskConfig,
    progress: tauri::ipc::Channel<Value>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_sheet_operation()?;
        state.discard_preview_if(|_| true);
        let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
        let cred_path = state
            .credentials_path(&cfg)
            .unwrap_or_else(|_| default_credentials_path());
        let plan = sheet_sync::build_plan_from_sources(
            &app,
            &cred_path,
            &task,
            true,
            sheet_sync::PreviewMode::Desktop,
            |msg| {
                let _ = progress.send(json!({ "message": msg }));
            },
        )?;
        let preview = SheetPreview {
            id: uuid::Uuid::new_v4().to_string(),
            task,
            plan,
            applied: false,
        };
        let response = preview.response();
        *state.preview_slot() = Some(preview);
        Ok(response)
    })
    .await
    .map_err(|e| format!("预览多表同步差异失败：{e}"))?
}

#[tauri::command]
async fn wre_sheet_sync_execute(
    app: AppHandle,
    task: sheet_sync::SyncTaskConfig,
    preview_id: Option<String>,
    trigger: Option<String>,
    progress: tauri::ipc::Channel<Value>,
) -> Result<Value, String> {
    let trigger = trigger.unwrap_or_else(|| "manual".into());
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_sheet_operation()?;
        let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
        let cred_path = state
            .credentials_path(&cfg)
            .unwrap_or_else(|_| default_credentials_path());
        let manual = trigger == "manual";
        let report = |msg: &str| {
            let _ = progress.send(json!({ "message": msg }));
        };
        // Consume the preview before I/O. A failed write can already have changed cells.
        let cached = if let Some(id) = preview_id {
            if !manual || !sheet_sync::load_tasks().contains(&task) {
                return Err(EXPIRED_PREVIEW.into());
            }
            let preview = state
                .preview_slot()
                .take_if(|p| !p.applied && p.id == id && p.task == task)
                .ok_or(EXPIRED_PREVIEW)?;
            Some(preview)
        } else {
            state.discard_preview_if(|p| manual || p.task.target.url == task.target.url);
            None
        };
        let result = (|| {
            let plan = if let Some(preview) = cached {
                // MCP writes recheck the target in the actual write session,
                // including the rows and columns that are about to be appended.
                if !preview.plan.writes_via_tencent_mcp(&task) {
                    report("正在复核总表 B 是否与预览一致…");
                    let current = sheet_sync::read_sheet_snapshot(
                        &app,
                        &cred_path,
                        &task.target.url,
                        &task.target.sheet_name,
                        task.use_tencent_mcp,
                        true,
                    )?;
                    preview.plan.verify_target(&current)?;
                }
                preview.plan
            } else {
                sheet_sync::build_plan_from_sources(
                    &app,
                    &cred_path,
                    &task,
                    manual,
                    if manual {
                        sheet_sync::PreviewMode::Desktop
                    } else {
                        sheet_sync::PreviewMode::None
                    },
                    report,
                )?
            };
            let mut res = sheet_sync::apply_plan_to_target(
                &app, &cred_path, &task, &plan, &trigger, manual, report,
            )?;
            if manual {
                let mut preview = SheetPreview {
                    id: uuid::Uuid::new_v4().to_string(),
                    task: task.clone(),
                    plan,
                    applied: true,
                };
                res["plan"] = preview.response();
                preview.plan.release_operations();
                *state.preview_slot() = Some(preview);
            }
            Ok::<_, String>(res)
        })();
        if let Err(err) = &result {
            sheet_sync::record_failed_sync(&task, &trigger, err);
        }
        result
    })
    .await
    .map_err(|e| format!("执行多表同步失败：{e}"))?
}

#[tauri::command]
async fn wre_sheet_sync_auto_map(
    app: AppHandle,
    source_url: String,
    source_sheet: String,
    target_url: String,
    target_sheet: String,
    exclude_target: Option<String>,
    use_tencent_mcp: Option<bool>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let cfg = load_json_obj(&state.collector_config_path).unwrap_or_else(|_| json!({}));
        let cred_path = state
            .credentials_path(&cfg)
            .unwrap_or_else(|_| default_credentials_path());
        let use_mcp = use_tencent_mcp.unwrap_or(false);
        let src_snap = sheet_sync::read_sheet_snapshot(
            &app, &cred_path, &source_url, &source_sheet, use_mcp, true,
        )?;
        let tgt_snap = sheet_sync::read_sheet_snapshot(
            &app, &cred_path, &target_url, &target_sheet, use_mcp, true,
        )?;
        let mappings = sheet_sync::auto_map_headers(
            &src_snap.headers,
            &tgt_snap.headers,
            exclude_target.as_deref(),
        );
        Ok(json!({
            "sourceHeaders": src_snap.headers,
            "targetHeaders": tgt_snap.headers,
            "mappings": mappings,
            "count": mappings.len(),
        }))
    })
    .await
    .map_err(|e| format!("自动匹配列名失败：{e}"))?
}

#[tauri::command]
async fn wre_parse_register(name: String, content: String) -> Result<Vec<FaultRecord>, String> {
    use base64::Engine;
    tauri::async_runtime::spawn_blocking(move || {
        if content.len() > (32 * 1024 * 1024usize).div_ceil(3) * 4 {
            return Err("单份登记表不能超过 32 MB".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(content)
            .map_err(|_| "登记表文件数据无效".to_string())?;
        sheet_sync::parse_register_bytes(&name, &bytes)
    })
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn wre_sheet_sync_pick_file(app: AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app
            .dialog()
            .file()
            .add_filter(
                "表格文件（Excel / CSV / TSV）",
                &["xlsx", "xls", "xlsm", "xlsb", "ods", "csv", "tsv"],
            );
        if let Some(win) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&win);
        }
        let Some(fp) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let path = fp.into_path().map_err(|e| format!("无法获取文件路径：{e}"))?;
        Ok(Some(path.to_string_lossy().to_string()))
    })
    .await
    .map_err(|e| format!("选择文件失败：{e}"))?
}

#[tauri::command]
async fn wre_sheet_sync_export_csv(
    app: AppHandle,
    preview_id: String,
    name_hint: Option<String>,
) -> Result<Option<String>, String> {
    let default_name = format!(
        "{}_{}.csv",
        name_hint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("总表B合并结果"),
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
        let Some(fp) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let target = fp
            .into_path()
            .map_err(|e| format!("无法获取保存路径：{e}"))?;
        let state = app.state::<AppState>();
        let _operation = state.begin_sheet_operation()?;
        let slot = state.preview_slot();
        let preview = slot
            .as_ref()
            .filter(|p| p.id == preview_id)
            .ok_or(EXPIRED_PREVIEW)?;
        let saved = sheet_sync::export_merged_csv(
            &preview.plan.merged_headers,
            &preview.plan.merged_rows,
            Some(&target),
            None,
        )?;
        Ok(Some(saved))
    })
    .await
    .map_err(|e| format!("导出合并 CSV 失败：{e}"))?
}

#[tauri::command]
async fn wre_sheet_sync_export_mappings_csv(
    app: AppHandle,
    mappings: Vec<sheet_sync::FieldMapping>,
) -> Result<Option<String>, String> {
    let default_name = format!(
        "字段映射_{}.csv",
        chrono::Local::now().format("%Y%m%d_%H%M%S")
    );
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app
            .dialog()
            .file()
            .set_file_name(&default_name)
            .add_filter("CSV 映射表", &["csv"]);
        if let Some(win) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&win);
        }
        let Some(fp) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let target = fp.into_path().map_err(|e| format!("无法获取保存路径：{e}"))?;
        sheet_sync::export_mappings_csv(&mappings, &target)?;
        Ok(Some(target.to_string_lossy().to_string()))
    })
    .await
    .map_err(|e| format!("导出映射 CSV 失败：{e}"))?
}

#[tauri::command]
async fn wre_sheet_sync_import_mappings_csv(
    app: AppHandle,
) -> Result<Option<Vec<sheet_sync::FieldMapping>>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app
            .dialog()
            .file()
            .add_filter("CSV / TSV 映射表", &["csv", "tsv", "txt"]);
        if let Some(win) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&win);
        }
        let Some(fp) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let path = fp.into_path().map_err(|e| format!("无法获取文件路径：{e}"))?;
        let mappings = sheet_sync::import_mappings_csv(&path)?;
        Ok(Some(mappings))
    })
    .await
    .map_err(|e| format!("导入映射 CSV 失败：{e}"))?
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
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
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

pub fn launch(collector_config_override: Option<PathBuf>, connector_only: bool) -> Result<(), String> {
    let mut context = tauri::generate_context!();
    if connector_only {
        let win = context.config_mut().app.windows.first_mut().ok_or("缺少主窗口配置")?;
        win.title = "腾讯文档连接 · 微信报活提取器".into();
        win.url = tauri::WebviewUrl::App("tencent-mcp.html".into());
        win.width = 650.0;
        win.height = 470.0;
        win.min_width = Some(410.0);
        win.min_height = Some(360.0);
        win.visible = true;
        return tauri::Builder::default()
            .invoke_handler(tauri::generate_handler![wre_tencent_mcp])
            .run(context)
            .map_err(|e| format!("打开腾讯文档连接窗口失败：{e}"));
    }
    toolbox_updater::ensure_linux_desktop_icon(
        "wechat-report-extractor",
        "微信报活提取器",
        include_bytes!("../icons/128x128@2x.png"),
    );
    let cancel_state = Arc::new(updater::UpdateCancelState::default());
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(cancel_state)
        .setup(move |app| {
            let state = AppState::init(app.handle(), collector_config_override.clone());
            app.manage(state);
            if let Some(window) = app.get_webview_window("main") {
                if let Some(icon) = app.default_window_icon() {
                    let _ = window.set_icon(icon.clone());
                }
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
            wre_qqdocs_config_get,
            wre_qqdocs_config_save,
            wre_qqdocs_oauth_start,
            wre_qqdocs_exchange_code,
            wre_qqdocs_refresh_token,
            wre_import_his_sim_config,
            wre_test_endpoint,
            wre_verify_locomotives,
            wre_search_loco_candidates,
            wre_clean_locos_local,
            wre_load_collector_setup,
            wre_save_collector_setup,
            wre_dry_run_collector,
            wre_run_collector_now,
            wre_tencent_mcp,
            wre_sheet_sync_list,
            wre_sheet_sync_save_task,
            wre_sheet_sync_delete_task,
            wre_sheet_sync_import_his_sim,
            wre_sheet_sync_preview,
            wre_sheet_sync_discard,
            wre_sheet_sync_execute,
            wre_sheet_sync_auto_map,
            wre_parse_register,
            wre_sheet_sync_pick_file,
            wre_sheet_sync_export_csv,
            wre_sheet_sync_export_mappings_csv,
            wre_sheet_sync_import_mappings_csv,
            wre_export_csv_file,
            wre_open_external_url,
            updater::check_updates,
            updater::download_update,
            updater::cancel_update,
            updater::install_update,
        ])
        .run(context)
        .map_err(|e| format!("启动桌面应用失败：{e}"))
}
