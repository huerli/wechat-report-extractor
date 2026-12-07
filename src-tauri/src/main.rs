#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard_watch;
mod extractor;
mod image_slice;
mod models;
mod storage;
mod tencent_docs;
mod updater;
mod window_capture;

use clipboard_watch::ClipboardMonitor;
use models::{
    AppSettings, CodexStatus, ExtractionResult, FaultRecord, ImageInput, ImageInspectResult,
    WindowEntry,
};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use storage::Storage;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use updater::UpdateCancelState;

struct AppState {
    storage: Storage,
    records: Mutex<Vec<FaultRecord>>,
    settings: Arc<Mutex<AppSettings>>,
    clipboard_monitor: ClipboardMonitor,
}

#[tauri::command]
fn get_app_info(app: AppHandle) -> serde_json::Value {
    serde_json::json!({
        "name": app.package_info().name,
        "version": app.package_info().version.to_string()
    })
}

#[tauri::command]
fn list_records(state: State<'_, AppState>) -> Vec<FaultRecord> {
    state.records.lock().unwrap().clone()
}

#[tauri::command]
fn save_records(state: State<'_, AppState>, records: Vec<FaultRecord>) -> Result<(), String> {
    state.storage.save_records(&records)?;
    *state.records.lock().unwrap() = records;
    Ok(())
}

#[tauri::command]
fn append_records(
    state: State<'_, AppState>,
    new_records: Vec<FaultRecord>,
) -> Result<Vec<FaultRecord>, String> {
    let mut guard = state.records.lock().unwrap();
    let mut updated = new_records;
    updated.extend(guard.iter().cloned());
    state.storage.save_records(&updated)?;
    *guard = updated.clone();
    Ok(updated)
}

#[tauri::command]
fn add_empty_record(state: State<'_, AppState>) -> Result<FaultRecord, String> {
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
    guard.insert(0, rec.clone());
    state.storage.save_records(&guard)?;
    Ok(rec)
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> AppSettings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn save_settings(state: State<'_, AppState>, settings: AppSettings) -> Result<(), String> {
    state.storage.save_settings(&settings)?;
    *state.settings.lock().unwrap() = settings;
    Ok(())
}

#[tauri::command]
fn inspect_image(
    state: State<'_, AppState>,
    name: String,
    data_url: String,
) -> Result<ImageInspectResult, String> {
    let (max_h, overlap) = {
        let s = state.settings.lock().unwrap();
        (s.ai.max_slice_height, s.ai.slice_overlap)
    };
    let bytes = image_slice::decode_data_url(&data_url)?;
    let (width, height, slice_count, hash) =
        image_slice::inspect_image_bytes(&bytes, max_h, overlap)?;
    Ok(ImageInspectResult {
        name,
        width,
        height,
        slice_count,
        hash,
        data_url,
    })
}

#[tauri::command]
fn read_clipboard_image(state: State<'_, AppState>) -> Result<ImageInspectResult, String> {
    let (max_h, overlap) = {
        let s = state.settings.lock().unwrap();
        (s.ai.max_slice_height, s.ai.slice_overlap)
    };
    clipboard_watch::read_clipboard_image(max_h, overlap)
}

#[tauri::command]
fn read_clipboard_text() -> Result<String, String> {
    clipboard_watch::read_clipboard_text()
}

#[tauri::command]
fn set_clipboard_watch(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> bool {
    state
        .clipboard_monitor
        .set_enabled(enabled, app, state.settings.clone())
}

#[tauri::command]
fn get_clipboard_watch(state: State<'_, AppState>) -> bool {
    state.clipboard_monitor.is_enabled()
}

#[tauri::command]
async fn test_ai_connection(state: State<'_, AppState>) -> Result<String, String> {
    let ai = state.settings.lock().unwrap().ai.clone();
    extractor::test_ai_connection(&ai).await
}

#[tauri::command]
async fn check_codex_status(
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
fn launch_codex_login(
    state: State<'_, AppState>,
    codex_bin: Option<String>,
) -> Result<String, String> {
    let bin = codex_bin
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.settings.lock().unwrap().ai.codex_bin.clone());
    extractor::launch_codex_login(&bin)
}

#[tauri::command]
async fn list_capture_windows() -> Result<Vec<WindowEntry>, String> {
    tauri::async_runtime::spawn_blocking(window_capture::list_windows)
        .await
        .map_err(|e| format!("获取窗口列表失败：{e}"))?
}

#[tauri::command]
async fn capture_window_once(
    state: State<'_, AppState>,
    window_id: Option<u64>,
    target_chat: Option<String>,
) -> Result<ImageInspectResult, String> {
    let (max_h, overlap) = {
        let s = state.settings.lock().unwrap();
        (s.ai.max_slice_height, s.ai.slice_overlap)
    };
    tauri::async_runtime::spawn_blocking(move || {
        window_capture::capture_window_once(window_id, target_chat, max_h, overlap)
    })
    .await
    .map_err(|e| format!("抓取窗口失败：{e}"))?
}

#[tauri::command]
async fn capture_window_scroll(
    state: State<'_, AppState>,
    window_id: Option<u64>,
    target_chat: Option<String>,
    pages: u32,
    scroll_ticks: Option<i32>,
    delay_ms: Option<u64>,
) -> Result<Vec<ImageInspectResult>, String> {
    let (max_h, overlap) = {
        let s = state.settings.lock().unwrap();
        (s.ai.max_slice_height, s.ai.slice_overlap)
    };
    let ticks = scroll_ticks.unwrap_or(5);
    let delay = delay_ms.unwrap_or(550);
    tauri::async_runtime::spawn_blocking(move || {
        window_capture::capture_window_scroll(
            window_id,
            target_chat,
            pages,
            ticks,
            delay,
            max_h,
            overlap,
        )
    })
    .await
    .map_err(|e| format!("滚动抓取窗口失败：{e}"))?
}

#[tauri::command]
async fn extract_from_images(
    state: State<'_, AppState>,
    images: Vec<ImageInput>,
) -> Result<ExtractionResult, String> {
    let (ai, rules) = {
        let s = state.settings.lock().unwrap();
        (s.ai.clone(), s.rules.clone())
    };
    extractor::extract_from_images_ai(&ai, &rules, &images).await
}

#[tauri::command]
async fn extract_from_text(
    state: State<'_, AppState>,
    text: String,
    use_ai: bool,
) -> Result<ExtractionResult, String> {
    let (ai, rules) = {
        let s = state.settings.lock().unwrap();
        (s.ai.clone(), s.rules.clone())
    };
    if use_ai {
        extractor::extract_from_text_ai(&ai, &rules, &text).await
    } else {
        extractor::extract_from_text_local(&text, &rules)
    }
}

#[tauri::command]
fn copy_for_tencent_docs(
    state: State<'_, AppState>,
    record_ids: Vec<String>,
) -> Result<serde_json::Value, String> {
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

    Ok(serde_json::json!({
        "count": selected.len(),
        "autoMarkedSynced": td_cfg.auto_mark_synced_on_copy,
        "records": guard.clone()
    }))
}

#[tauri::command]
async fn push_to_tencent_docs_api(
    state: State<'_, AppState>,
    record_ids: Vec<String>,
) -> Result<serde_json::Value, String> {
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

    Ok(serde_json::json!({
        "message": message,
        "count": selected.len(),
        "records": updated
    }))
}

#[tauri::command]
async fn export_csv_file(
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
    let path = app
        .dialog()
        .file()
        .set_file_name(&default_name)
        .add_filter("CSV 表格（UTF-8）", &["csv"])
        .blocking_save_file();

    let Some(file_path) = path else {
        return Ok(None);
    };
    let target = file_path
        .into_path()
        .map_err(|e| format!("无法获取保存路径：{e}"))?;
    let csv = tencent_docs::format_csv_utf8_bom(&selected);
    fs::write(&target, csv).map_err(|e| format!("写入 CSV 文件失败：{e}"))?;
    Ok(Some(target.to_string_lossy().to_string()))
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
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

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir: PathBuf = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("wechat-report-extractor"));
            let storage = Storage::new(data_dir);
            let records = storage.load_records();
            let settings = storage.load_settings();

            app.manage(AppState {
                storage,
                records: Mutex::new(records),
                settings: Arc::new(Mutex::new(settings)),
                clipboard_monitor: ClipboardMonitor::default(),
            });
            app.manage(Arc::new(UpdateCancelState::default()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            list_records,
            save_records,
            append_records,
            add_empty_record,
            get_settings,
            save_settings,
            inspect_image,
            read_clipboard_image,
            read_clipboard_text,
            set_clipboard_watch,
            get_clipboard_watch,
            test_ai_connection,
            check_codex_status,
            launch_codex_login,
            list_capture_windows,
            capture_window_once,
            capture_window_scroll,
            extract_from_images,
            extract_from_text,
            copy_for_tencent_docs,
            push_to_tencent_docs_api,
            export_csv_file,
            open_external_url,
            updater::check_updates,
            updater::download_update,
            updater::cancel_update,
            updater::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("启动微信报活提取器失败");
}
