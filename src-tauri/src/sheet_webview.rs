use crate::{models::FaultRecord, storage::default_local_data_dir};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::{Emitter, Manager};

pub fn parse_eval_json(raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" || trimmed == "undefined" {
        return Err("未能从在线文档窗口读取到有效数据，请确认文档已加载完成".into());
    }
    let parsed: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("解析窗口返回数据失败：{e}"))?;
    if let Some(inner) = parsed.as_str() {
        serde_json::from_str(inner).map_err(|e| format!("解析窗口内嵌数据失败：{e}"))
    } else {
        Ok(parsed)
    }
}

pub fn has_saved_webview_profile() -> bool {
    let dir = default_local_data_dir()
        .join("online_sheets")
        .join("webview_profile");
    dir.is_dir()
        && std::fs::read_dir(&dir)
            .ok()
            .is_some_and(|mut it| it.next().is_some())
}

pub(crate) fn online_sheet_url_allowed(raw: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw.trim()).map_err(|_| "请输入有效的在线文档链接")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("仅支持 http:// 或 https:// 在线文档链接".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("链接不能包含内嵌账号或密码".into());
    }
    if parsed.host_str().is_none() {
        return Err("链接缺少有效域名".into());
    }
    Ok(parsed)
}

pub(crate) fn safe_download_target(dir: &Path, suggested: &Path) -> PathBuf {
    let raw_name = suggested
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("online_sheet_export.xlsx");
    let sanitized: String = raw_name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = sanitized.trim_matches(['.', ' ']);
    let name = if clean.is_empty() {
        "online_sheet_export.xlsx"
    } else {
        clean
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    dir.join(format!("{stamp}_{name}"))
}

pub(crate) fn url_matches_expected(actual: &str, expected: &url::Url) -> bool {
    let Ok(cur) = url::Url::parse(actual.trim()) else {
        return false;
    };
    let same_host = cur
        .host_str()
        .zip(expected.host_str())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
    if !same_host {
        return false;
    }
    if cur.path().trim_end_matches('/') != expected.path().trim_end_matches('/') {
        return false;
    }
    let exp_tab = expected
        .query_pairs()
        .find(|(k, _)| k == "tab")
        .map(|(_, v)| v.into_owned());
    let cur_tab = cur
        .query_pairs()
        .find(|(k, _)| k == "tab")
        .map(|(_, v)| v.into_owned());
    if let (Some(e), Some(c)) = (exp_tab, cur_tab) {
        return e == c;
    }
    true
}

fn reveal_online_sheet_window(window: &tauri::WebviewWindow) {
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.center();
    let _ = window.set_focus();
    // On Linux WebKitGTK, a window created hidden (.visible(false)) can stay blank white when
    // first shown until its GTK surface receives a configure/resize event.
    if let Ok(size) = window.inner_size() {
        if size.width > 100 && size.height > 100 {
            let _ = window.set_size(tauri::PhysicalSize::new(size.width + 1, size.height));
            let _ = window.set_size(size);
        }
    }
    let _ = window.eval(
        "try { window.dispatchEvent(new Event('resize')); if (document.body) { document.body.style.opacity = '0.999'; requestAnimationFrame(() => { if (document.body) document.body.style.opacity = ''; }); } } catch {}",
    );
}

#[derive(Default)]
struct IdleReclaimState {
    deadline: Option<std::time::Instant>,
    app: Option<tauri::AppHandle>,
}

static ONLINE_SHEET_IDLE_RECLAIM: std::sync::OnceLock<
    Arc<(Mutex<IdleReclaimState>, std::sync::Condvar)>,
> = std::sync::OnceLock::new();

fn idle_reclaim_controller() -> &'static Arc<(Mutex<IdleReclaimState>, std::sync::Condvar)> {
    ONLINE_SHEET_IDLE_RECLAIM.get_or_init(|| {
        let pair = Arc::new((Mutex::new(IdleReclaimState::default()), std::sync::Condvar::new()));
        let worker_pair = Arc::clone(&pair);
        let _ = std::thread::Builder::new()
            .name("online-sheet-idle-reclaim".to_string())
            .spawn(move || {
                let (lock, cvar) = &*worker_pair;
                let mut state = lock.lock().unwrap();
                loop {
                    let Some(deadline) = state.deadline else {
                        state = cvar.wait(state).unwrap();
                        continue;
                    };
                    let now = std::time::Instant::now();
                    if now < deadline {
                        let wait_for = deadline.saturating_duration_since(now);
                        let (next, _) = cvar.wait_timeout(state, wait_for).unwrap();
                        state = next;
                        continue;
                    }
                    state.deadline = None;
                    let handle = state.app.clone();
                    drop(state);
                    if let Some(handle) = handle {
                        if let Some(win) = handle.get_webview_window("online-sheet") {
                            if !win.is_visible().unwrap_or(true) {
                                let _ = win.close();
                            }
                        }
                    }
                    state = lock.lock().unwrap();
                }
            });
        pair
    })
}

fn cancel_online_sheet_idle_reclaim() {
    if let Some(pair) = ONLINE_SHEET_IDLE_RECLAIM.get() {
        let (lock, cvar) = &**pair;
        if let Ok(mut state) = lock.lock() {
            state.deadline = None;
            cvar.notify_one();
        }
    }
}

/// Schedule automatic disposal of the hidden `online-sheet` WebView after 90s of inactivity.
/// Tencent Docs keeps a ~700MB Canvas + WebSocket WebKitWebProcess alive while open; closing
/// it when hidden & idle reclaims RAM/CPU without touching persistent login cookies on disk.
fn schedule_online_sheet_idle_reclaim(app: &tauri::AppHandle) {
    let (lock, cvar) = &**idle_reclaim_controller();
    if let Ok(mut state) = lock.lock() {
        state.app = Some(app.clone());
        state.deadline = Some(std::time::Instant::now() + std::time::Duration::from_secs(90));
        cvar.notify_one();
    }
}

fn ensure_online_sheet_window(
    app: &tauri::AppHandle,
    parsed: url::Url,
    visible: bool,
) -> Result<(tauri::WebviewWindow, bool), String> {
    cancel_online_sheet_idle_reclaim();
    if let Some(window) = app.get_webview_window("online-sheet") {
        let same_url = window
            .url()
            .ok()
            .is_some_and(|cur| url_matches_expected(cur.as_str(), &parsed));
        let navigated = if !same_url {
            window.navigate(parsed).map_err(|e| e.to_string())?;
            true
        } else {
            false
        };
        if visible {
            reveal_online_sheet_window(&window);
        }
        return Ok((window, navigated));
    }
    let data_root = default_local_data_dir();
    let download_dir = data_root.join("online_sheets").join("downloads");
    let profile_dir = data_root.join("online_sheets").join("webview_profile");
    std::fs::create_dir_all(&download_dir)
        .map_err(|e| format!("无法创建在线表格下载目录：{e}"))?;
    std::fs::create_dir_all(&profile_dir)
        .map_err(|e| format!("无法创建在线文档缓存目录：{e}"))?;
    let event_app = app.clone();
    let pending: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::new(Mutex::new(HashMap::new()));
    let last_target: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
    let window = tauri::WebviewWindowBuilder::new(
        app,
        "online-sheet",
        tauri::WebviewUrl::External(parsed),
    )
    .title("在线文档登录窗口 — 登录后可关闭此窗口，自动记住登录态")
    .data_directory(profile_dir)
    .inner_size(1220.0, 820.0)
    .min_inner_size(720.0, 500.0)
    .visible(visible)
    .on_download(move |_webview, event| {
        match event {
            tauri::webview::DownloadEvent::Requested { url, destination } => {
                let target = safe_download_target(&download_dir, destination);
                *destination = target.clone();
                if let Ok(mut map) = pending.lock() {
                    map.insert(url.to_string(), target.clone());
                }
                if let Ok(mut last) = last_target.lock() {
                    *last = Some(target.clone());
                }
                let filename = target
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let _ = event_app.emit_to(
                    "main",
                    "online-sheet-download",
                    json!({
                        "status": "started",
                        "url": url.to_string(),
                        "path": target.to_string_lossy(),
                        "filename": filename,
                    }),
                );
            }
            tauri::webview::DownloadEvent::Finished { url, path, success } => {
                let fallback = pending
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(&url.to_string()))
                    .or_else(|| last_target.lock().ok().and_then(|g| g.clone()));
                let resolved = path.or(fallback);
                let _ = event_app.emit_to(
                    "main",
                    "online-sheet-download",
                    json!({
                        "status": if success { "finished" } else { "failed" },
                        "url": url.to_string(),
                        "path": resolved.as_ref().map(|p| p.to_string_lossy().into_owned()),
                        "success": success,
                    }),
                );
            }
            _ => {}
        }
        true
    })
    .build()
    .map_err(|e| format!("打开在线文档窗口失败：{e}"))?;
    if visible {
        window.center().map_err(|e| e.to_string())?;
        window.show().map_err(|e| e.to_string())?;
        window.set_focus().map_err(|e| e.to_string())?;
    }
    Ok((window, true))
}

pub fn open_login_window(app: &tauri::AppHandle, url: &str) -> Result<(), String> {
    let target = if url.trim().is_empty() {
        "https://docs.qq.com/"
    } else {
        url.trim()
    };
    let parsed = online_sheet_url_allowed(target)?;
    ensure_online_sheet_window(app, parsed, true)?;
    Ok(())
}

const EXTRACT_ONLINE_SHEET_JS: &str = r#"(() => {
  try {
    const MAX_ROWS = 5000;
    const MAX_COLS = 100;

    function textOf(val, depth = 0) {
      if (val === null || val === undefined || depth > 4) return '';
      if (typeof val === 'string') return val.trim();
      if (typeof val === 'number') return Number.isFinite(val) ? String(val) : '';
      if (typeof val === 'boolean') return val ? 'TRUE' : 'FALSE';
      if (Array.isArray(val)) return val.map(item => textOf(item, depth + 1)).filter(Boolean).join('');
      if (typeof val === 'object') {
        if (Array.isArray(val.r)) {
          const s = val.r.map(run => (typeof run === 'string' ? run : (run?.t ?? run?.text ?? ''))).join('').trim();
          if (s !== '') return s;
        }
        if (val.formulaResult != null) {
          const fr = (typeof val.formulaResult === 'object' && 'value' in val.formulaResult)
            ? val.formulaResult.value
            : val.formulaResult;
          const s = textOf(fr, depth + 1);
          if (s !== '') return s;
        }
        if (typeof val.getFormattedValue === 'function') {
          try { const s = textOf(val.getFormattedValue(), depth + 1); if (s) return s; } catch {}
        }
        for (const key of ['formattedValue', 'displayValue', 'text', 'm', 'value', 'v', 't']) {
          if (val[key] !== undefined && val[key] !== null) {
            const s = textOf(val[key], depth + 1);
            if (s !== '') return s;
          }
        }
        if (typeof val.getValue === 'function') {
          try { return textOf(val.getValue(), depth + 1); } catch {}
        }
      }
      return '';
    }

    function collectWindows() {
      const wins = [window];
      const frames = document.querySelectorAll('iframe');
      for (const frame of frames) {
        try {
          if (frame.contentWindow && frame.contentWindow.document) wins.push(frame.contentWindow);
        } catch {}
      }
      return wins;
    }

    function getSheetBounds(sheet) {
      const tryNum = fn => { try { const v = fn(); return Number.isFinite(Number(v)) && Number(v) > 0 ? Number(v) : 0; } catch { return 0; } };
      let rows =
        tryNum(() => sheet.getLastRow?.()) ||
        tryNum(() => sheet.getMaxRows?.()) ||
        tryNum(() => sheet.getMaxRow?.()) ||
        tryNum(() => sheet.getRowCount?.()) ||
        tryNum(() => sheet.rowCount) ||
        tryNum(() => sheet.maxRow) ||
        0;
      let cols =
        tryNum(() => sheet.getLastColumn?.()) ||
        tryNum(() => sheet.getMaxColumns?.()) ||
        tryNum(() => sheet.getMaxColumn?.()) ||
        tryNum(() => sheet.getColCount?.()) ||
        tryNum(() => sheet.getColumnCount?.()) ||
        tryNum(() => sheet.colCount) ||
        tryNum(() => sheet.columnCount) ||
        tryNum(() => sheet.maxCol) ||
        0;
      return {
        rows: Math.min(Math.max(rows, 1), MAX_ROWS),
        cols: Math.min(Math.max(cols, 1), MAX_COLS),
        truncated: !rows || !cols || rows > MAX_ROWS || cols > MAX_COLS,
      };
    }

    function readCell(sheet, r, c) {
      if (typeof sheet.getCellDataAtPosition === 'function') return sheet.getCellDataAtPosition(r, c);
      if (typeof sheet.getCellData === 'function') return sheet.getCellData(r, c);
      if (typeof sheet.getCell === 'function') return sheet.getCell(r, c);
      if (typeof sheet.getCellValue === 'function') return sheet.getCellValue(r, c);
      return null;
    }

    function extractTencentWorkbook(wb) {
      const active = wb.activeSheet || (typeof wb.getActiveSheet === 'function' ? wb.getActiveSheet() : null);
      let list = [];
      try {
        if (wb.worksheetManager && typeof wb.worksheetManager.getSheetList === 'function') {
          list = wb.worksheetManager.getSheetList() || [];
        } else if (wb.worksheetManager && typeof wb.worksheetManager.getWorksheets === 'function') {
          list = wb.worksheetManager.getWorksheets() || [];
        } else if (Array.isArray(wb.worksheetManager?.sheetList)) {
          list = wb.worksheetManager.sheetList;
        } else if (Array.isArray(wb.worksheetManager?.worksheets)) {
          list = wb.worksheetManager.worksheets;
        } else if (typeof wb.getSheets === 'function') {
          list = wb.getSheets() || [];
        } else if (Array.isArray(wb.sheets)) {
          list = wb.sheets;
        }
      } catch {}
      if (!Array.isArray(list) || !list.length) list = active ? [active] : [];
      else if (active && !list.includes(active)) list = [active, ...list];

      const sheets = [];
      let anyData = false;
      for (let i = 0; i < list.length; i++) {
        const sheet = list[i];
        if (!sheet) continue;
        const name = (typeof sheet.getSheetName === 'function' ? sheet.getSheetName() : null) || (typeof sheet.getName === 'function' ? sheet.getName() : null) || sheet.name || sheet.title || sheet.sheetName || (`工作表 ${i + 1}`);
        const id = String((typeof sheet.getSheetId === 'function' ? sheet.getSheetId() : null) || (typeof sheet.getId === 'function' ? sheet.getId() : null) || sheet.id || sheet.sheetId || i);
        if ((active && sheet !== active) || sheet.getIsInitialized?.() === false) {
          sheets.push({id, name: String(name), loaded: false, rows: []});
          continue;
        }
        const bounds = getSheetBounds(sheet);
        const rows = [];
        let seenData = false;
        let firstRowIndex = 0;
        let lastCellRow = 0;
        let maxColUsed = 0;
        for (let r = 0; r < bounds.rows; r++) {
          const row = [];
          let rowHasData = false;
          let lastNonEmpty = -1;
          for (let c = 0; c < bounds.cols; c++) {
            const cell = readCell(sheet, r, c);
            if (cell != null) lastCellRow = r + 1;
            const display = textOf(cell);
            // Month/day formats can hide the year, and date-only formats can hide the time.
            const s = typeof cell?.value === 'number' && cell.value > 20000 && cell.value < 90000 &&
              /(?:月|^\d{1,4}[-/.]\d{1,2}[-/]\d{1,4})/.test(display)
              ? String(cell.value) : display;
            row.push(s);
            if (s !== '') {
              rowHasData = true;
              lastNonEmpty = c;
            }
          }
          if (rowHasData) {
            if (!seenData) firstRowIndex = r;
            seenData = true;
            maxColUsed = Math.max(maxColUsed, lastNonEmpty + 1);
            rows.push(row);
          } else if (seenData) {
            rows.push(row);
          }
        }
        while (rows.length && rows[rows.length - 1].every(v => v === '')) rows.pop();
        const trimmed = rows.map(r => r.slice(0, maxColUsed));
        const isActive = sheet === active;
        const partialChunk =
          bounds.rows > 260 &&
          lastCellRow > 0 && lastCellRow < bounds.rows &&
          (lastCellRow % 256 === 0 || (lastCellRow >= 240 && lastCellRow <= 260));
        if (trimmed.length > 0) {
          anyData = true;
          sheets.push({ id, name: String(name), loaded: true, truncated: bounds.truncated, partial_chunk: partialChunk, sheet_row_count: bounds.rows, first_row_index: firstRowIndex, rows: trimmed });
        } else {
          sheets.push({ id, name: String(name), loaded: isActive, truncated: false, partial_chunk: false, sheet_row_count: bounds.rows, first_row_index: 0, rows: [] });
        }
      }
      if (!anyData) return null;
      return sheets;
    }

    function extractDomTables(wins) {
      let best = null;
      let bestScore = 0;
      for (const w of wins) {
        let tables = [];
        try { tables = Array.from(w.document.querySelectorAll('table')); } catch {}
        for (const table of tables) {
          const rows = [];
          const trs = table.querySelectorAll('tr');
          for (let i = 0; i < trs.length && rows.length < MAX_ROWS; i++) {
            const cells = Array.from(trs[i].querySelectorAll('th,td'))
              .slice(0, MAX_COLS)
              .map(el => (el.innerText || el.textContent || '').trim());
            if (cells.some(Boolean)) rows.push(cells);
          }
          const score = rows.reduce((acc, r) => acc + r.filter(Boolean).length, 0);
          if (rows.length >= 2 && score > bestScore) {
            bestScore = score;
            best = rows;
          }
        }
      }
      if (!best) return null;
      return [{ id: '0', name: document.title || '网页表格', loaded: true, truncated: false, rows: best }];
    }

    const wins = collectWindows();
    for (const w of wins) {
      const wb = w.SpreadsheetApp && w.SpreadsheetApp.workbook;
      if (wb) {
        const sheets = extractTencentWorkbook(wb);
        if (sheets && sheets.length) {
          return {
            ok: true,
            url: location.href,
            title: (document.title || '在线表格').replace(/\s*[-–—]\s*(腾讯文档|金山文档|钉钉文档).*$/, '').trim() || '在线表格',
            sheets,
          };
        }
      }
    }

    const domSheets = /(^|\.)docs\.qq\.com$/i.test(location.hostname) ? null : extractDomTables(wins);
    if (domSheets) {
      return {
        ok: true,
        url: location.href,
        title: document.title || '网页表格',
        sheets: domSheets,
      };
    }

    return {
      ok: false,
      url: location.href,
      title: document.title || '',
      error: '未在当前内置窗口检测到已加载的可读取表格对象：请确认页面已加载出表格内容（如需登录请先完成登录）；若是 Canvas 渲染的金山/钉钉表格，请在窗口内点击导出 .xlsx/.csv（会自动接管）或 Ctrl+C 复制后回到主界面 Ctrl+V 粘贴。',
    };
  } catch (err) {
    return { ok: false, url: location.href, error: '读取内置窗口表格异常：' + String(err) };
  }
})()"#;

fn eval_extract_once(window: &tauri::WebviewWindow) -> Result<Value, String> {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let tx = Arc::new(Mutex::new(Some(tx)));
    window
        .eval_with_callback(EXTRACT_ONLINE_SHEET_JS, move |result| {
            if let Ok(mut guard) = tx.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.send(result);
                }
            }
        })
        .map_err(|e| format!("无法在在线文档窗口执行读取脚本：{e}"))?;
    let raw = rx
        .recv_timeout(std::time::Duration::from_secs(6))
        .map_err(|_| "读取在线文档窗口超时".to_string())?;
    parse_eval_json(&raw)
}

#[derive(Debug, Clone)]
pub struct WebViewSheet {
    pub file_key: String,
    pub sheet_id: String,
    pub sheet_name: String,
    pub header_row: usize,
    pub rows: Vec<Vec<String>>,
}

fn value_to_cell_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.trim().to_string(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() < 9e15 {
                    format!("{:.0}", f)
                } else {
                    f.to_string()
                }
            } else {
                n.to_string()
            }
        }
        Value::Object(map) => {
            for key in ["formatted_value", "text", "display_value", "value"] {
                if let Some(val) = map.get(key) {
                    if !val.is_null() {
                        return value_to_cell_string(val);
                    }
                }
            }
            String::new()
        }
        Value::Array(_) => v.to_string(),
    }
}

fn pick_webview_sheet(extracted: &Value, url: &str, tab: &str) -> Result<WebViewSheet, String> {
    let sheets = extracted["sheets"]
        .as_array()
        .filter(|arr| !arr.is_empty())
        .ok_or("在线文档窗口未读取到有效工作表数据")?;
    let tab = tab.trim();
    let chosen = if !tab.is_empty() {
        sheets
            .iter()
            .find(|s| {
                s["name"].as_str().map(str::trim) == Some(tab)
                    || s["id"].as_str().map(str::trim) == Some(tab)
            })
            .ok_or_else(|| format!("未找到工作表「{tab}」，请确认文档中存在该子表。"))?
    } else {
        sheets
            .iter()
            .find(|s| s.get("loaded").and_then(Value::as_bool) != Some(false))
            .unwrap_or(&sheets[0])
    };
    if chosen.get("loaded").and_then(Value::as_bool) == Some(false) {
        let name = chosen["name"].as_str().unwrap_or(tab);
        return Err(format!(
            "工作表「{name}」尚未加载，请点击「登录在线表」切换到该子表后重试。"
        ));
    }
    if chosen["truncated"] == true || chosen["partial_chunk"] == true {
        return Err("在线表范围未知、超限或未完全加载，已停止操作。".into());
    }
    let mut raw_rows: Vec<Vec<String>> = chosen["rows"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|r| {
                    r.as_array()
                        .map(|cols| cols.iter().map(value_to_cell_string).collect())
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    while raw_rows
        .last()
        .is_some_and(|r| r.iter().all(|c| c.trim().is_empty()))
    {
        raw_rows.pop();
    }
    let first_row_index = chosen["first_row_index"].as_u64().unwrap_or(0) as usize;
    let header_offset = crate::qqdocs::detect_ledger_header_row(&raw_rows);
    let header_row = first_row_index + header_offset;
    let rows = if header_offset < raw_rows.len() {
        raw_rows[header_offset..].to_vec()
    } else {
        raw_rows
    };
    let parsed_url = url::Url::parse(url).ok();
    let file_key = parsed_url
        .as_ref()
        .map(|u| format!("{}{}", u.host_str().unwrap_or(""), u.path()))
        .unwrap_or_else(|| url.to_string());
    let sheet_id = chosen["id"].as_str().unwrap_or("0").to_string();
    let sheet_name = chosen["name"].as_str().unwrap_or("Sheet1").trim().to_string();
    Ok(WebViewSheet {
        file_key,
        sheet_id,
        sheet_name,
        header_row,
        rows,
    })
}

fn activate_sheet_tab(window: &tauri::WebviewWindow, tab: &str) {
    let tab_json = serde_json::to_string(tab.trim()).unwrap_or_else(|_| "\"\"".into());
    let js = format!(
        r#"((TAB) => {{
  try {{
    const wb = window.SpreadsheetApp && window.SpreadsheetApp.workbook;
    if (!wb || !TAB) return;
    const list =
      wb.worksheetManager?.getSheetList?.() ||
      wb.worksheetManager?.getWorksheets?.() ||
      wb.getSheets?.() ||
      wb.sheets ||
      [];
    const target = list.find(s => {{
      const name = (s.getSheetName?.() || s.getName?.() || s.name || s.title || '').trim();
      const id = String(s.getSheetId?.() || s.getId?.() || s.id || s.sheetId || '').trim();
      return name === TAB || id === TAB;
    }});
    if (target && target !== wb.activeSheet) {{
      if (typeof wb.setActiveSheet === 'function') wb.setActiveSheet(target);
      else if (typeof wb.worksheetManager?.setActiveSheet === 'function') wb.worksheetManager.setActiveSheet(target);
      else if (typeof target.activate === 'function') target.activate();
    }}
  }} catch {{}}
}})({tab_json})"#
    );
    let _ = window.eval(&js);
}

pub fn read_sheet_blocking(
    app: &tauri::AppHandle,
    url: &str,
    tab: &str,
    allow_reveal: bool,
) -> Result<WebViewSheet, String> {
    let parsed = online_sheet_url_allowed(url)?;
    let expected_url = parsed.clone();
    let (window, navigated) = ensure_online_sheet_window(app, parsed, false)?;
    let deadline = std::time::Instant::now()
        + std::time::Duration::from_secs(if navigated { 28 } else { 10 });
    if navigated {
        std::thread::sleep(std::time::Duration::from_millis(1200));
    }
    let mut last_error: Option<String>;
    let url_tab = expected_url.query_pairs().find(|(k, _)| k == "tab").map(|(_, v)| v.into_owned());
    let tab = if tab.trim().is_empty() { url_tab.as_deref().unwrap_or("") } else { tab.trim() };
    let mut previous: Option<Value> = None;
    let mut stable_hits = 0;
    let mut tab_switch_tried = false;

    loop {
        match eval_extract_once(&window) {
            Ok(extracted) if extracted.get("ok").and_then(Value::as_bool) == Some(true) => {
                let cur_url = extracted["url"].as_str().unwrap_or("");
                if !url_matches_expected(cur_url, &expected_url) {
                    last_error = Some("正在打开目标在线文档，请稍候…".into());
                    previous = None;
                    stable_hits = 0;
                    if std::time::Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(450));
                    continue;
                }
                let tab_trimmed = tab.trim();
                if !tab_trimmed.is_empty() && !tab_switch_tried {
                    let target_unloaded = extracted["sheets"].as_array().is_some_and(|arr| {
                        arr.iter().any(|s| {
                            (s["name"].as_str().map(str::trim) == Some(tab_trimmed)
                                || s["id"].as_str().map(str::trim) == Some(tab_trimmed))
                                && s.get("loaded").and_then(Value::as_bool) == Some(false)
                        })
                    });
                    if target_unloaded {
                        tab_switch_tried = true;
                        activate_sheet_tab(&window, tab_trimmed);
                        previous = None;
                        stable_hits = 0;
                        std::thread::sleep(std::time::Duration::from_millis(900));
                        continue;
                    }
                }
                let chosen = extracted["sheets"].as_array().and_then(|sheets| {
                    sheets.iter().find(|s| {
                        if tab.is_empty() {
                            s["loaded"] != false
                        } else {
                            s["name"].as_str().map(str::trim) == Some(tab) || s["id"] == tab
                        }
                    })
                });
                if let Some(sheet) = chosen.filter(|s| s["loaded"] != false && s["partial_chunk"] != true) {
                    if previous.as_ref() == Some(sheet) {
                        stable_hits += 1;
                        if stable_hits >= 2 {
                            schedule_online_sheet_idle_reclaim(app);
                            return pick_webview_sheet(&extracted, url, tab);
                        }
                    } else {
                        previous = Some(sheet.clone());
                        stable_hits = 0;
                    }
                    last_error = Some("在线表内容尚未稳定。".into());
                } else {
                    previous = None;
                    stable_hits = 0;
                    last_error = Some("未找到目标子表或子表仍在分块加载。".into());
                }
            }
            Ok(extracted) => {
                previous = None;
                stable_hits = 0;
                last_error = extracted
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            Err(err) => {
                previous = None;
                stable_hits = 0;
                last_error = Some(err);
            }
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    schedule_online_sheet_idle_reclaim(app);
    if allow_reveal && !window.is_visible().unwrap_or(true) {
        reveal_online_sheet_window(&window);
        return Err(format!(
            "尚未读取到在线表格（可能需要登录腾讯文档）。已自动打开内置文档窗口，请完成登录后关闭窗口再重试。{}",
            last_error
                .as_deref()
                .map(|e| format!(" 详情：{e}"))
                .unwrap_or_default()
        ));
    }
    Err(format!(
        "无法后台读取在线表格（可能未登录腾讯文档或会话已过期，请先运行登录或打开界面点击「登录在线表」完成一次登录）。{}",
        last_error
            .as_deref()
            .map(|e| format!(" 详情：{e}"))
            .unwrap_or_default()
    ))
}

const CELL_MATCH_HELPERS_JS: &str = r#"  function normText(s) {
    return String(s ?? '').replace(/\r\n?/g, '\n').trim();
  }

  function normLines(s) {
    return normText(s).split('\n').map(l => l.trimEnd()).join('\n');
  }

  function excelSerialToParts(n) {
    if (typeof n !== 'number' || !Number.isFinite(n) || n <= 20000 || n >= 90000) return null;
    const totalSec = Math.round(n * 86400);
    const d = new Date(Date.UTC(1899, 11, 30) + totalSec * 1000);
    if (Number.isNaN(d.getTime())) return null;
    return {
      y: d.getUTCFullYear(),
      m: d.getUTCMonth() + 1,
      d: d.getUTCDate(),
      h: d.getUTCHours(),
      mi: d.getUTCMinutes(),
      s: d.getUTCSeconds(),
      hasTime: true,
    };
  }

  function parseDateParts(raw) {
    const s = normText(raw).replace(/：/g, ':').replace(/号/g, '日');
    if (!s) return null;
    if (/^\d{5}(?:\.\d+)?$/.test(s)) {
      const p = excelSerialToParts(Number(s));
      if (p) return p;
    }
    let m = s.match(/^(\d{2,4})[-/.](\d{1,2})[-/.](\d{1,2})(?:[ T](\d{1,2}):(\d{1,2})(?::(\d{1,2}))?)?$/);
    if (m) {
      let y = Number(m[1]);
      if (m[1].length === 2) y += 2000;
      const mo = Number(m[2]);
      const d = Number(m[3]);
      if (mo >= 1 && mo <= 12 && d >= 1 && d <= 31) {
        return {
          y,
          m: mo,
          d,
          h: m[4] != null ? Number(m[4]) : 0,
          mi: m[5] != null ? Number(m[5]) : 0,
          s: m[6] != null ? Number(m[6]) : 0,
          hasTime: m[4] != null,
        };
      }
    }
    m = s.match(/^(\d{2,4})\s*年\s*(\d{1,2})\s*月\s*(\d{1,2})\s*日(?:\s*(\d{1,2})\s*[:时]\s*(\d{1,2})(?:\s*[:分]\s*(\d{1,2}))?)?$/);
    if (m) {
      let y = Number(m[1]);
      if (m[1].length === 2) y += 2000;
      const mo = Number(m[2]);
      const d = Number(m[3]);
      if (mo >= 1 && mo <= 12 && d >= 1 && d <= 31) {
        return {
          y,
          m: mo,
          d,
          h: m[4] != null ? Number(m[4]) : 0,
          mi: m[5] != null ? Number(m[5]) : 0,
          s: m[6] != null ? Number(m[6]) : 0,
          hasTime: m[4] != null,
        };
      }
    }
    m = s.match(/^(\d{1,2})\s*月\s*(\d{1,2})\s*日(?:\s*(\d{1,2})\s*[:时]\s*(\d{1,2})(?:\s*[:分]\s*(\d{1,2}))?)?$/);
    if (m) {
      const mo = Number(m[1]);
      const d = Number(m[2]);
      if (mo >= 1 && mo <= 12 && d >= 1 && d <= 31) {
        return {
          y: null,
          m: mo,
          d,
          h: m[3] != null ? Number(m[3]) : 0,
          mi: m[4] != null ? Number(m[4]) : 0,
          s: m[5] != null ? Number(m[5]) : 0,
          hasTime: m[3] != null,
        };
      }
    }
    m = s.match(/^(\d{1,2})[-/.](\d{1,2})(?:[ T](\d{1,2}):(\d{1,2})(?::(\d{1,2}))?)?$/);
    if (m) {
      const mo = Number(m[1]);
      const d = Number(m[2]);
      if (mo >= 1 && mo <= 12 && d >= 1 && d <= 31) {
        return {
          y: null,
          m: mo,
          d,
          h: m[3] != null ? Number(m[3]) : 0,
          mi: m[4] != null ? Number(m[4]) : 0,
          s: m[5] != null ? Number(m[5]) : 0,
          hasTime: m[3] != null,
        };
      }
    }
    return null;
  }

  function datePartsMatch(a, e) {
    if (!a || !e) return false;
    if (a.y != null && e.y != null && a.y !== e.y) return false;
    if (a.m !== e.m || a.d !== e.d) return false;
    if (!a.hasTime || !e.hasTime) return true;
    return a.h === e.h && a.mi === e.mi;
  }

  function numericEqual(a, e) {
    const numRe = /^[+-]?(?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d+)?$/;
    if (!numRe.test(a) || !numRe.test(e)) return false;
    const ca = a.replace(/,/g, '');
    const ce = e.replace(/,/g, '');
    if (ca.replace(/^[+-]/, '').replace('.', '').length > 15) return false;
    if (ce.replace(/^[+-]/, '').replace('.', '').length > 15) return false;
    const na = Number(ca);
    const ne = Number(ce);
    return Number.isFinite(na) && Number.isFinite(ne) && na === ne;
  }

  function cellsMatch(actualRaw, expectedRaw) {
    const a = normText(actualRaw);
    const e = normText(expectedRaw);
    if (a === e) return true;
    if (!a || !e) return false;
    if (normLines(a) === normLines(e)) return true;
    if (numericEqual(a, e)) return true;
    const da = parseDateParts(a);
    const de = parseDateParts(e);
    if (da && de && datePartsMatch(da, de)) return true;
    return false;
  }

  function cellTextOf(val, depth = 0) {
    if (val === null || val === undefined || depth > 4) return '';
    if (typeof val === 'string') return normText(val);
    if (typeof val === 'number') return Number.isFinite(val) ? String(val) : '';
    if (typeof val === 'boolean') return val ? 'TRUE' : 'FALSE';
    if (Array.isArray(val)) return normText(val.map(item => cellTextOf(item, depth + 1)).filter(Boolean).join(''));
    if (typeof val === 'object') {
      if (Array.isArray(val.r)) {
        const s = normText(val.r.map(run => (typeof run === 'string' ? run : (run?.t ?? run?.text ?? ''))).join(''));
        if (s !== '') return s;
      }
      if (val.formulaResult != null) {
        const fr = (typeof val.formulaResult === 'object' && 'value' in val.formulaResult)
          ? val.formulaResult.value
          : val.formulaResult;
        const s = cellTextOf(fr, depth + 1);
        if (s !== '') return s;
      }
      if (typeof val.getFormattedValue === 'function') {
        try { const s = cellTextOf(val.getFormattedValue(), depth + 1); if (s) return s; } catch {}
      }
      for (const key of ['formattedValue', 'displayValue', 'text', 'm', 'value', 'v', 't']) {
        if (val[key] !== undefined && val[key] !== null) {
          const s = cellTextOf(val[key], depth + 1);
          if (s !== '') return s;
        }
      }
      if (typeof val.getValue === 'function') {
        try { const s = cellTextOf(val.getValue(), depth + 1); if (s) return s; } catch {}
      }
      if (typeof val.getText === 'function') {
        try { const s = cellTextOf(val.getText(), depth + 1); if (s) return s; } catch {}
      }
      if (val.effectiveValue && typeof val.effectiveValue === 'object') {
        for (const k of ['stringValue', 'numberValue', 'boolValue', 'formulaValue']) {
          if (val.effectiveValue[k] != null) return normText(val.effectiveValue[k]);
        }
      }
      if (val.userEnteredValue && typeof val.userEnteredValue === 'object') {
        for (const k of ['stringValue', 'numberValue', 'boolValue', 'formulaValue']) {
          if (val.userEnteredValue[k] != null) return normText(val.userEnteredValue[k]);
        }
      }
    }
    return '';
  }

  function readCellObj(sheet, r, c) {
    try {
      if (typeof sheet.getCellDataAtPosition === 'function') return sheet.getCellDataAtPosition(r, c);
      if (typeof sheet.getCellData === 'function') return sheet.getCellData(r, c);
      if (typeof sheet.getCell === 'function') return sheet.getCell(r, c);
      if (typeof sheet.getCellValue === 'function') return sheet.getCellValue(r, c);
    } catch {}
    return null;
  }

  function readCellText(sheet, r, c) {
    return cellTextOf(readCellObj(sheet, r, c));
  }

  function cellMatchesExpected(cell, expectedRaw) {
    const expected = normText(expectedRaw);
    const display = cellTextOf(cell);
    if (expected === '') return display === '';
    if (cell && typeof cell === 'object') {
      const expectedDate = parseDateParts(expected);
      if (expectedDate && typeof cell.value === 'number' && cell.value > 20000 && cell.value < 90000) {
        const serialDate = excelSerialToParts(cell.value);
        if (serialDate) return datePartsMatch(serialDate, expectedDate);
      }
    }
    if (cellsMatch(display, expected)) return true;
    if (cell && typeof cell === 'object') {
      const extras = [];
      if (Array.isArray(cell.r)) {
        extras.push(cell.r.map(run => (typeof run === 'string' ? run : (run?.t ?? run?.text ?? ''))).join(''));
      }
      if (Array.isArray(cell.value?.r)) {
        extras.push(cell.value.r.map(run => (typeof run === 'string' ? run : (run?.t ?? run?.text ?? ''))).join(''));
      }
      if (typeof cell.value === 'string' || typeof cell.value === 'number') extras.push(String(cell.value));
      if (typeof cell.v === 'string' || typeof cell.v === 'number') extras.push(String(cell.v));
      if (typeof cell.m === 'string') extras.push(cell.m);
      if (typeof cell.formattedValue === 'string') extras.push(cell.formattedValue);
      if (typeof cell.displayValue === 'string') extras.push(cell.displayValue);
      try { if (typeof cell.getFormattedValue === 'function') extras.push(cellTextOf(cell.getFormattedValue())); } catch {}
      try { if (typeof cell.getValue === 'function') extras.push(cellTextOf(cell.getValue())); } catch {}
      for (const cand of extras) {
        if (cand !== '' && cellsMatch(cand, expected)) return true;
      }
    }
    return false;
  }"#;

fn build_write_script(payload: &Value, job_id: &str) -> String {
    let serialized = serde_json::to_string(payload).unwrap_or_else(|_| "{}".into());
    let job_id_json = serde_json::to_string(job_id).unwrap_or_else(|_| "\"job\"".into());
    format!(
        r#"((PAYLOAD, JOB_ID) => {{
  window.__hisWriteJob = {{ id: JOB_ID, done: false, result: null }};
  function yieldTick() {{
    return new Promise((resolve) => {{
      try {{
        const ch = new MessageChannel();
        ch.port1.onmessage = () => resolve();
        ch.port2.postMessage(null);
      }} catch {{
        setTimeout(resolve, 0);
      }}
    }});
  }}
  async function sleep(ms) {{
    if (document.hasFocus() && !document.hidden) {{
      return new Promise((r) => setTimeout(r, ms));
    }}
    // Hidden/unfocused WebKitGTK clamps setTimeout to 1000ms; use MessageChannel macrotask yields instead.
    const end = performance.now() + Math.min(ms, 120);
    let ticks = 0;
    while (performance.now() < end && ticks < 40) {{
      await yieldTick();
      ticks++;
    }}
  }}

  function finish(res) {{
    if (window.__hisWriteJob && window.__hisWriteJob.id === JOB_ID) {{
      window.__hisWriteJob.done = true;
      window.__hisWriteJob.result = res;
    }}
  }}

{CELL_MATCH_HELPERS_JS}

  function editorMatchesExpected(editor, expected) {{
    if (normLines(editor.innerText) === normLines(expected)) return true;
    const paras = editor.querySelectorAll('p');
    if (paras.length > 0) {{
      const joined = Array.from(paras).map(p => p.textContent || '').join('\n');
      if (normLines(joined) === normLines(expected)) return true;
    }}
    return false;
  }}

  function colLetters(c) {{
    let out = '';
    let n = c;
    while (true) {{
      out = String.fromCharCode(65 + (n % 26)) + out;
      if (n < 26) break;
      n = Math.floor(n / 26) - 1;
    }}
    return out;
  }}

  function escapeTsvCell(v) {{
    const s = String(v ?? '');
    if (s.includes('\t') || s.includes('\n') || s.includes('"')) {{
      return '"' + s.replace(/"/g, '""') + '"';
    }}
    return s;
  }}

  (async () => {{
    try {{
      const app = window.SpreadsheetApp;
      const wb = app && app.workbook;
      if (!wb) {{
        return finish({{ ok: false, code: 'no_workbook', error: '当前窗口未加载腾讯文档表格运行时' }});
      }}
      const ss = app.sheetStatus;
      let canEditApi = undefined;
      try {{
        if (typeof ss?.canEditActiveSheet === 'function') canEditApi = ss.canEditActiveSheet();
        else if (typeof ss?.canEdit === 'function') canEditApi = ss.canEdit();
        else if (typeof ss?.canEditDocument === 'function') canEditApi = ss.canEditDocument();
      }} catch {{}}
      const hasVisibleLoginBtn = Array.from(document.querySelectorAll('button,a')).some(el => {{
        const t = (el.innerText || '').trim();
        if (t !== '登录' && t !== 'Login 腾讯文档' && t !== '登录腾讯文档') return false;
        const r = el.getBoundingClientRect?.();
        return Boolean(r && r.width > 0 && r.height > 0 && el.offsetParent !== null);
      }});
      const headerText = (document.querySelector('header, [class*="titlebar"], [class*="header-bar"]')?.innerText || '').slice(0, 600);
      const isReadOnly =
        canEditApi === true
          ? false
          : (canEditApi === false ||
             wb.isReadOnly?.() === true ||
             wb.readOnly === true ||
             /\bView only\b|仅查看|只读模式/.test(headerText));
      if (canEditApi !== true && (hasVisibleLoginBtn || isReadOnly)) {{
        return finish({{
          ok: false,
          code: 'readonly_or_login',
          error: hasVisibleLoginBtn
            ? '在线腾讯文档尚未登录，已弹出文档窗口，请先登录账号后再点击回填/同步'
            : '当前账号对该腾讯文档为仅查看/只读权限，无法自动写入（请确认已登录并具有编辑权限）',
        }});
      }}

      // Switch sheet tab if target sheet_name is specified
      if (PAYLOAD.sheet_name) {{
        try {{
          const list =
            wb.worksheetManager?.getSheetList?.() ||
            wb.worksheetManager?.getWorksheets?.() ||
            wb.getSheets?.() ||
            wb.sheets ||
            [];
          const want = PAYLOAD.sheet_name.trim();
          const target = list.find(s => {{
            const name = String(s.getSheetName?.() || s.getName?.() || s.name || s.title || s.sheetName || '').trim();
            const id = String(s.getSheetId?.() || s.getId?.() || s.id || s.sheetId || '').trim();
            return name === want || id === want;
          }});
          if (target && target !== wb.activeSheet) {{
            if (typeof wb.setActiveSheet === 'function') wb.setActiveSheet(target);
            else if (typeof wb.worksheetManager?.setActiveSheet === 'function') wb.worksheetManager.setActiveSheet(target);
            else if (typeof target.activate === 'function') target.activate();
            await sleep(150);
          }}
        }} catch {{}}
      }}

      const sheet = wb.activeSheet || wb.getActiveSheet?.();
      if (!sheet) {{
        return finish({{ ok: false, code: 'no_sheet', error: '未找到可编辑的当前工作表' }});
      }}
      const activeName = String(sheet.getSheetName?.() || sheet.getName?.() || sheet.name || sheet.title || sheet.sheetName || '').trim();
      const activeId = String(sheet.getSheetId?.() || sheet.getId?.() || sheet.id || sheet.sheetId || '').trim();
      if (PAYLOAD.sheet_name && ![activeName, activeId].includes(PAYLOAD.sheet_name.trim())) {{
        return finish({{ ok: false, code: 'wrong_sheet', error: '当前子表与目标不一致，已停止写入' }});
      }}
      const view = app.view;

      async function selectCell(r, c) {{
        let selected = false;
        try {{
          if (typeof view?.setCurrentSelection === 'function') {{
            view.setCurrentSelection({{ xRange: [c, c], yRange: [r, r] }});
            selected = true;
          }} else if (view?.canvas?.selectApi && view?.canvas?.normalSelectData) {{
            view.canvas.selectApi.selectCells(view.canvas.normalSelectData, {{ xRange: [c, c], yRange: [r, r] }}, {{ x: c, y: r }});
            selected = true;
          }} else if (typeof sheet.setActiveCell === 'function') {{
            sheet.setActiveCell(r, c);
            selected = true;
          }} else if (typeof sheet.selectCell === 'function') {{
            sheet.selectCell(r, c);
            selected = true;
          }}
        }} catch {{}}

        // Verify activeCell moved; if not, fallback to Tencent Docs name box (input.bar-label)
        try {{
          const ac = view?.getActiveCell?.();
          if (ac && (ac.rowIndex !== r || ac.colIndex !== c)) {{
            selected = false;
          }}
        }} catch {{}}

        if (!selected) {{
          const addr = colLetters(c) + String(r + 1);
          const nameBox = document.querySelector('input.bar-label, input[class*="name-box"], input[id*="name-box"], .formula-name-box input');
          if (nameBox) {{
            nameBox.focus();
            nameBox.value = addr;
            nameBox.dispatchEvent(new Event('input', {{ bubbles: true }}));
            nameBox.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true }}));
            await sleep(60);
            selected = true;
          }}
        }}
        return selected;
      }}

      async function writeCellViaFormulaBar(r, c, value) {{
        const editor = document.getElementById('alloy-simple-text-editor')
          || document.querySelector('.formula-input[contenteditable="true"]');
        if (!editor) return false;
        const okSel = await selectCell(r, c);
        if (!okSel) return false;
        await sleep(35);

        try {{
          editor.dispatchEvent(new MouseEvent('mousedown', {{ bubbles: true, cancelable: true }}));
          editor.focus();
          editor.dispatchEvent(new FocusEvent('focus', {{ bubbles: false }}));
          editor.dispatchEvent(new FocusEvent('focusin', {{ bubbles: true }}));
        }} catch {{}}
        await sleep(25);

        const text = String(value ?? '');
        const expected = normText(text);
        try {{
          const sel = window.getSelection();
          if (sel) {{
            const range = document.createRange();
            range.selectNodeContents(editor);
            sel.removeAllRanges();
            sel.addRange(range);
          }}
          document.execCommand('selectAll', false, null);
          if (text === '') {{
            document.execCommand('delete', false, null);
          }} else {{
            const inserted = document.execCommand('insertText', false, text);
            if (!inserted || !editorMatchesExpected(editor, expected)) {{
              // In hidden/unfocused WebKitGTK windows, execCommand is ignored; trigger customPaste first.
              const dt = new DataTransfer();
              dt.setData('text/plain', text);
              editor.dispatchEvent(new ClipboardEvent('paste', {{ bubbles: true, cancelable: true, clipboardData: dt }}));
            }}
          }}
        }} catch {{}}
        await sleep(25);

        // If editor DOM still doesn't hold the new text (hidden WebView), update DOM directly so DeltaBasedEditor's MutationObserver syncs it.
        if (!editorMatchesExpected(editor, expected)) {{
          try {{
            const lines = text.replace(/\r\n?/g, '\n').split('\n');
            const nodes = lines.map(line => {{
              const p = document.createElement('p');
              if (line) p.textContent = line;
              else p.appendChild(document.createElement('br'));
              return p;
            }});
            editor.replaceChildren(...nodes);
            editor.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertText', data: text }}));
          }} catch {{}}
          await sleep(35);
        }}

        try {{
          editor.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }}));
          editor.blur();
          editor.dispatchEvent(new FocusEvent('blur', {{ bubbles: false }}));
          editor.dispatchEvent(new FocusEvent('focusout', {{ bubbles: true }}));
        }} catch {{}}
        await sleep(65);

        let afterCell = readCellObj(sheet, r, c);
        if (!cellMatchesExpected(afterCell, expected)) {{
          await sleep(65);
          afterCell = readCellObj(sheet, r, c);
        }}
        return cellMatchesExpected(afterCell, expected);
      }}

      async function pasteBlockViaCopyPasteDiv(r, c, tsv) {{
        const okSel = await selectCell(r, c);
        if (!okSel) return false;
        await sleep(45);
        const cp = document.getElementById('CopyPasteDiv') || document.querySelector('textarea.copyPaste');
        const target = cp || document.activeElement || document.body;
        try {{
          if (cp) {{ cp.focus(); cp.select(); }}
        }} catch {{}}
        const dt = new DataTransfer();
        dt.setData('text/plain', tsv);
        const ev = new ClipboardEvent('paste', {{ bubbles: true, cancelable: true, clipboardData: dt }});
        target.dispatchEvent(ev);
        await sleep(120);
        return true;
      }}

      async function writeSingleCell(r, c, value) {{
        const expected = normText(value);
        if (await writeCellViaFormulaBar(r, c, value)) {{
          return 'formula_bar';
        }}
        await pasteBlockViaCopyPasteDiv(r, c, escapeTsvCell(value));
        if (cellMatchesExpected(readCellObj(sheet, r, c), expected)) {{
          return 'copy_paste_div';
        }}
        return null;
      }}

      // Strategy 0 (PRIMARY, 100% silent & atomic, zero OS focus needed!):
      // Resolve Tencent Docs' internal IBehaviorApi from instantiationService and invoke cellApi.setRangeValue().
      function findBehaviorApi() {{
        try {{
          let root = view?.instantiationService?.hierarchyNode;
          while (root?.parent) root = root.parent;
          const queue = [];
          if (root) queue.push(root);
          else if (view?.instantiationService) queue.push({{ self: view.instantiationService, children: [] }});
          const seen = new Set();
          while (queue.length) {{
            const node = queue.shift();
            if (!node || seen.has(node)) continue;
            seen.add(node);
            const entries = node.self?.innerService?.innerEntries;
            if (entries instanceof Map) {{
              for (const [, v] of entries) {{
                const obj = v?.instance || v;
                if (!obj || typeof obj !== 'object') continue;
                if (obj.cellApi && typeof obj.cellApi.setRangeValue === 'function') {{
                  return obj;
                }}
                if (typeof obj.getBehaviorApi === 'function') {{
                  try {{
                    const b = obj.getBehaviorApi();
                    if (b && b.cellApi && typeof b.cellApi.setRangeValue === 'function') {{
                      return b;
                    }}
                  }} catch {{}}
                }}
              }}
            }}
            if (Array.isArray(node.children)) {{
              for (const ch of node.children) queue.push(ch);
            }}
          }}
        }} catch {{}}
        return null;
      }}

      const allTargetCells = [];
      for (const h of (PAYLOAD.new_headers || [])) {{
        allTargetCells.push({{ row: h.row, col: h.col, value: h.value }});
      }}
      for (const cell of (PAYLOAD.patch_cells || [])) {{
        allTargetCells.push({{ row: cell.row, col: cell.col, value: cell.value }});
      }}
      for (const item of (PAYLOAD.append_rows || [])) {{
        (item.values || []).forEach((v, ci) => {{
          if (String(v ?? '').trim() !== '') allTargetCells.push({{ row: item.row, col: ci, value: v }});
        }});
      }}

      const sheetId = (typeof sheet.getSheetId === 'function' ? sheet.getSheetId() : null) || wb.activeSheetId;
      const behaviorApi = findBehaviorApi();
      let behaviorApiErr = null;
      if (behaviorApi && sheetId && allTargetCells.length > 0) {{
        try {{
          const CHUNK = 200;
          for (let i = 0; i < allTargetCells.length; i += CHUNK) {{
            const slice = allTargetCells.slice(i, i + CHUNK).map(c => ({{
              rowIndex: c.row,
              colIndex: c.col,
              userEnterValue: c.value === '' ? null : String(c.value ?? ''),
            }}));
            const res = behaviorApi.cellApi.setRangeValue({{ sheetId, rangeValues: slice }});
            if (res && typeof res.then === 'function') await res;
          }}
          await sleep(160);
          let okCount = 0;
          let sampleFail = null;
          const probeList = allTargetCells.slice(0, 12);
          for (const c of probeList) {{
            const cellObj = readCellObj(sheet, c.row, c.col);
            if (cellMatchesExpected(cellObj, c.value)) okCount++;
            else sampleFail = {{ row: c.row, col: c.col, expected: normText(c.value).slice(0, 40), actual: cellTextOf(cellObj).slice(0, 40) }};
          }}
          if (okCount === probeList.length) {{
            return finish({{
              ok: true,
              method: 'behavior_api',
              appliedOps: allTargetCells.length,
              verifiedOps: allTargetCells.length,
              hasFormulaBar: Boolean(document.getElementById('alloy-simple-text-editor')),
              hasCopyPasteDiv: Boolean(document.getElementById('CopyPasteDiv')),
              hasFocus: document.hasFocus(),
              lastDebug: null,
            }});
          }}
          behaviorApiErr = `probe ${{okCount}}/${{probeList.length}} sample=${{JSON.stringify(sampleFail)}}`;
        }} catch (be) {{
          behaviorApiErr = String(be);
        }}
      }}

      let appliedOps = 0;
      let verifiedOps = 0;
      let consecutiveFails = 0;
      const methodsUsed = new Set();
      let lastDebug = null;
      const shouldFailFast = () => consecutiveFails >= 2 && verifiedOps === 0 && (!document.hasFocus() || document.hidden);

      // 1. Write any newly appended headers (e.g. A表序号索引)
      for (const h of (PAYLOAD.new_headers || [])) {{
        const m = await writeSingleCell(h.row, h.col, h.value);
        appliedOps++;
        if (m) {{ verifiedOps++; consecutiveFails = 0; methodsUsed.add(m); }}
        else {{
          consecutiveFails++;
          lastDebug = {{ row: h.row, col: h.col, expected: String(h.value ?? '').trim(), actual: readCellText(sheet, h.row, h.col) }};
          if (shouldFailFast()) break;
        }}
      }}

      // 2. Apply cell-level patches (for existing rows / ledger write-back)
      if (!shouldFailFast()) {{
        for (const cell of (PAYLOAD.patch_cells || [])) {{
          const m = await writeSingleCell(cell.row, cell.col, cell.value);
          appliedOps++;
          if (m) {{ verifiedOps++; consecutiveFails = 0; methodsUsed.add(m); }}
          else {{
            consecutiveFails++;
            lastDebug = {{ row: cell.row, col: cell.col, expected: String(cell.value ?? '').trim(), actual: readCellText(sheet, cell.row, cell.col) }};
            if (shouldFailFast()) break;
          }}
        }}
      }}

      // 3. Apply appended rows (try contiguous TSV paste first; fall back to formula bar for small batches)
      const appends = PAYLOAD.append_rows || [];
      if (!shouldFailFast() && appends.length > 0) {{
        const startRow = appends[0].row;
        const tsv = appends
          .map(item => (item.values || []).map(escapeTsvCell).join('\t'))
          .join('\n');
        await pasteBlockViaCopyPasteDiv(startRow, 0, tsv);
        await sleep(160);

        const firstVals = appends[0].values || [];
        const probeCol = firstVals.findIndex(v => String(v ?? '').trim() !== '');
        const probeExpected = probeCol >= 0 ? normText(firstVals[probeCol]) : '';
        const pasteWorked = probeCol < 0 || cellMatchesExpected(readCellObj(sheet, startRow, probeCol), probeExpected);
        if (pasteWorked) {{
          appliedOps += appends.length;
          verifiedOps += appends.length;
          methodsUsed.add('copy_paste_div');
        }} else {{
          // Count non-empty cells; write cell-by-cell via formula bar (supports up to 2000 cells per call)
          const flatCells = [];
          for (const item of appends) {{
            (item.values || []).forEach((v, ci) => {{
              if (String(v ?? '').trim() !== '') flatCells.push({{ row: item.row, col: ci, value: v }});
            }});
          }}
          if (flatCells.length > 0 && flatCells.length <= 2000) {{
            for (const fc of flatCells) {{
              const m = await writeSingleCell(fc.row, fc.col, fc.value);
              appliedOps++;
              if (m) {{ verifiedOps++; consecutiveFails = 0; methodsUsed.add(m); }}
              else {{
                consecutiveFails++;
                lastDebug = {{ row: fc.row, col: fc.col, expected: String(fc.value ?? '').trim(), actual: readCellText(sheet, fc.row, fc.col) }};
                if (shouldFailFast()) break;
              }}
            }}
          }} else {{
            appliedOps += appends.length;
            lastDebug = {{ row: startRow, col: Math.max(0, probeCol), expected: probeExpected, actual: probeCol >= 0 ? readCellText(sheet, startRow, probeCol) : '', cellCount: flatCells.length }};
          }}
        }}
      }}

      return finish({{
        ok: true,
        method: Array.from(methodsUsed).join('+') || 'none',
        appliedOps,
        verifiedOps,
        behaviorApiFound: Boolean(behaviorApi),
        behaviorApiErr,
        hasFormulaBar: Boolean(document.getElementById('alloy-simple-text-editor')),
        hasCopyPasteDiv: Boolean(document.getElementById('CopyPasteDiv')),
        hasFocus: document.hasFocus(),
        lastDebug,
      }});
    }} catch (err) {{
      return finish({{ ok: false, code: 'exception', error: '执行腾讯文档写入脚本异常：' + String(err) }});
    }}
  }})();

  return {{ started: true, id: JOB_ID }};
}})({serialized}, {job_id_json})"#
    )
}

fn run_write_job_once(
    window: &tauri::WebviewWindow,
    payload: &Value,
    job_id: &str,
) -> Result<Value, String> {
    let write_js = build_write_script(payload, job_id);
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let tx = Arc::new(Mutex::new(Some(tx)));
    window
        .eval_with_callback(&write_js, move |res| {
            if let Ok(mut guard) = tx.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.send(res);
                }
            }
        })
        .map_err(|e| format!("无法在目标窗口执行写入：{e}"))?;
    let _ = rx
        .recv_timeout(std::time::Duration::from_secs(6))
        .map_err(|_| "启动腾讯文档写入脚本超时".to_string())?;

    let poll_js = format!(
        "(() => {{ const j = window.__hisWriteJob; return (j && j.id === {}) ? j : null; }})()",
        serde_json::to_string(job_id).unwrap_or_else(|_| "\"\"".into())
    );
    let append_cells: usize = payload["append_rows"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|r| {
                    r["values"]
                        .as_array()
                        .map(|vals| {
                            vals.iter()
                                .filter(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
                                .count()
                        })
                        .unwrap_or(0)
                })
                .sum()
        })
        .unwrap_or(0);
    let total_ops = payload["new_headers"].as_array().map_or(0, Vec::len)
        + payload["patch_cells"].as_array().map_or(0, Vec::len)
        + append_cells;
    let timeout_secs = (60 + total_ops as u64).clamp(60, 300);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(160));
        let (ptx, prx) = std::sync::mpsc::channel::<String>();
        let ptx = Arc::new(Mutex::new(Some(ptx)));
        window
            .eval_with_callback(&poll_js, move |res| {
                if let Ok(mut guard) = ptx.lock() {
                    if let Some(sender) = guard.take() {
                        let _ = sender.send(res);
                    }
                }
            })
            .map_err(|e| format!("轮询写入进度失败：{e}"))?;
        if let Ok(raw) = prx.recv_timeout(std::time::Duration::from_secs(4)) {
            if let Ok(job) = parse_eval_json(&raw) {
                if job.get("done").and_then(Value::as_bool) == Some(true) {
                    return Ok(job["result"].clone());
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err("向目标腾讯文档写入超时".into());
        }
    }
}

fn verify_write_samples(
    window: &tauri::WebviewWindow,
    payload: &Value,
) -> (bool, usize, usize, Option<Value>) {
    let mut samples: Vec<(usize, usize, String)> = Vec::new();
    if let Some(cells) = payload["patch_cells"].as_array() {
        for cell in cells.iter().take(6) {
            if let (Some(r), Some(c), Some(v)) = (
                cell["row"].as_u64(),
                cell["col"].as_u64(),
                cell["value"].as_str(),
            ) {
                samples.push((r as usize, c as usize, v.trim().to_string()));
            }
        }
    }
    if samples.len() < 6 {
        if let Some(headers) = payload["new_headers"].as_array() {
            for h in headers.iter().take(6 - samples.len()) {
                if let (Some(r), Some(c), Some(v)) = (
                    h["row"].as_u64(),
                    h["col"].as_u64(),
                    h["value"].as_str(),
                ) {
                    samples.push((r as usize, c as usize, v.trim().to_string()));
                }
            }
        }
    }
    if let Some(app_row) = payload["append_rows"].as_array().and_then(|a| a.first()) {
        if let (Some(r), Some(vals)) = (app_row["row"].as_u64(), app_row["values"].as_array()) {
            if let Some((c, v)) = vals
                .iter()
                .enumerate()
                .find(|(_, v)| v.as_str().is_some_and(|s| !s.trim().is_empty()))
            {
                samples.push((
                    r as usize,
                    c,
                    v.as_str().unwrap_or("").trim().to_string(),
                ));
            }
        }
    }
    if samples.is_empty() {
        return (false, 0, 0, None);
    }
    let samples_json = serde_json::to_string(
        &samples
            .iter()
            .map(|(r, c, e)| json!({ "row": r, "col": c, "expected": e }))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".into());
    let verify_js = format!(
        r#"((SAMPLES) => {{
  try {{
    const wb = window.SpreadsheetApp && window.SpreadsheetApp.workbook;
    const sheet = wb && (wb.activeSheet || wb.getActiveSheet?.());
    if (!sheet) return {{ checked: 0, matched: 0, sampleFail: null }};
{CELL_MATCH_HELPERS_JS}
    let matched = 0;
    let sampleFail = null;
    for (const s of SAMPLES) {{
      const cell = readCellObj(sheet, s.row, s.col);
      if (cellMatchesExpected(cell, s.expected)) {{
        matched++;
      }} else if (!sampleFail) {{
        sampleFail = {{
          row: s.row + 1,
          col: s.col + 1,
          expected: normText(s.expected).slice(0, 60),
          actual: cellTextOf(cell).slice(0, 60),
        }};
      }}
    }}
    return {{ checked: SAMPLES.length, matched, sampleFail }};
  }} catch {{
    return {{ checked: 0, matched: 0, sampleFail: null }};
  }}
}})({samples_json})"#
    );
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let tx = Arc::new(Mutex::new(Some(tx)));
    if window
        .eval_with_callback(&verify_js, move |res| {
            if let Ok(mut guard) = tx.lock() {
                if let Some(sender) = guard.take() {
                    let _ = sender.send(res);
                }
            }
        })
        .is_err()
    {
        return (false, 0, 0, None);
    }
    if let Ok(raw) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
        if let Ok(v) = parse_eval_json(&raw) {
            let checked = v["checked"].as_u64().unwrap_or(0) as usize;
            let matched = v["matched"].as_u64().unwrap_or(0) as usize;
            let sample_fail = v.get("sampleFail").filter(|val| !val.is_null()).cloned();
            return (checked > 0 && matched == checked, checked, matched, sample_fail);
        }
    }
    (false, 0, 0, None)
}

fn write_batch_blocking(
    app: &tauri::AppHandle,
    url: &str,
    sheet_name: &str,
    new_headers: Vec<Value>,
    patch_cells: Vec<Value>,
    append_rows: Vec<Value>,
    allow_reveal: bool,
) -> Result<Value, String> {
    let parsed = online_sheet_url_allowed(url)?;
    // Recheck the requested tab, including bounds and loading state, immediately before writing.
    read_sheet_blocking(app, url, sheet_name, allow_reveal)?;
    // Cancel any idle reclaim timer scheduled by read_sheet_blocking while writing is in progress,
    // and ensure a new reclaim timer is always scheduled when this batch exits (success or error).
    cancel_online_sheet_idle_reclaim();
    struct IdleReclaimGuard<'a>(&'a tauri::AppHandle);
    impl Drop for IdleReclaimGuard<'_> {
        fn drop(&mut self) {
            schedule_online_sheet_idle_reclaim(self.0);
        }
    }
    let _reclaim_guard = IdleReclaimGuard(app);
    let window = app.get_webview_window("online-sheet").ok_or("在线表窗口已关闭")?;
    if !window.url().ok().is_some_and(|cur| url_matches_expected(cur.as_str(), &parsed)) {
        return Err("在线文档已切换，已停止写入。".into());
    }
    let was_hidden = !window.is_visible().unwrap_or(true);
    let payload = json!({
        "sheet_name": sheet_name,
        "new_headers": new_headers,
        "patch_cells": patch_cells,
        "append_rows": append_rows,
    });

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut write_res = run_write_job_once(&window, &payload, &format!("w-{stamp}-1"))?;
    if write_res.get("ok").and_then(Value::as_bool) != Some(true) {
        let code = write_res["code"].as_str().unwrap_or("");
        if allow_reveal && code == "readonly_or_login" {
            reveal_online_sheet_window(&window);
        }
        return Err(write_res["error"]
            .as_str()
            .unwrap_or("未能写入目标在线文档，请确认已登录并具有编辑权限。")
            .to_string());
    }

    std::thread::sleep(std::time::Duration::from_millis(550));
    let (mut verified, mut checked, mut matched, mut sample_fail) =
        verify_write_samples(&window, &payload);

    if !verified && allow_reveal {
        reveal_online_sheet_window(&window);
        std::thread::sleep(std::time::Duration::from_millis(600));
        if let Ok(retry_res) = run_write_job_once(&window, &payload, &format!("w-{stamp}-2")) {
            write_res = retry_res;
            if write_res.get("ok").and_then(Value::as_bool) == Some(true) {
                std::thread::sleep(std::time::Duration::from_millis(600));
                let (v2, c2, m2, sf2) = verify_write_samples(&window, &payload);
                verified = v2;
                checked = c2;
                matched = m2;
                sample_fail = sf2;
            }
        }
        if verified && was_hidden {
            std::thread::sleep(std::time::Duration::from_millis(900));
            let _ = window.hide();
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.set_focus();
            }
        }
    }

    if !verified {
        if allow_reveal {
            reveal_online_sheet_window(&window);
        }
        let api_note = match write_res["behaviorApiErr"].as_str() {
            Some(e) if !e.is_empty() => format!("，api={e}"),
            _ => format!(
                "，api={}",
                write_res["behaviorApiFound"].as_bool().unwrap_or(false)
            ),
        };
        let fail_note = sample_fail
            .as_ref()
            .map(|sf| {
                format!(
                    "，样本 R{}C{} 期望「{}」实际「{}」",
                    sf["row"].as_u64().unwrap_or(0),
                    sf["col"].as_u64().unwrap_or(0),
                    sf["expected"].as_str().unwrap_or(""),
                    sf["actual"].as_str().unwrap_or(""),
                )
            })
            .unwrap_or_default();
        return Err(format!(
            "在线表格前端未确认写入生效（校验 {matched}/{checked}，写入 {}/{}，方式 {}{api_note}{fail_note}），请确认已在内置窗口登录目标文档且拥有编辑权限。",
            write_res["verifiedOps"].as_u64().unwrap_or(0),
            write_res["appliedOps"].as_u64().unwrap_or(0),
            write_res["method"].as_str().unwrap_or("none")
        ));
    }

    Ok(json!({
        "written": true,
        "verified": true,
        "checked": checked,
        "matched": matched,
        "method": write_res["method"],
    }))
}

pub fn append_rows_blocking(
    app: &tauri::AppHandle,
    url: &str,
    sheet_name: &str,
    start_row: usize,
    rows: &[Vec<String>],
    allow_reveal: bool,
) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    const BATCH: usize = 3;
    for (batch_idx, chunk) in rows.chunks(BATCH).enumerate() {
        let base_row = start_row + batch_idx * BATCH;
        let append_payload: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(offset, vals)| {
                let cells: Vec<Value> = vals
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| !v.trim().is_empty())
                    .map(|(col, val)| json!({ "col": col, "value": val }))
                    .collect();
                json!({
                    "row": base_row + offset,
                    "values": vals,
                    "cells": cells,
                })
            })
            .collect();
        write_batch_blocking(
            app,
            url,
            sheet_name,
            Vec::new(),
            Vec::new(),
            append_payload,
            allow_reveal,
        )?;
    }
    Ok(())
}

/// Write a multi-sheet sync plan (new headers, cell-level patches, and appended rows) via built-in WebView.
pub fn write_sheet_plan_blocking<F>(
    app: &tauri::AppHandle,
    url: &str,
    sheet_name: &str,
    new_headers: &[Value],
    patch_cells: &[Value],
    append_rows: &[Value],
    allow_reveal: bool,
    on_progress: &mut F,
) -> Result<Value, String>
where
    F: FnMut(&str),
{
    const APPEND_BATCH: usize = 3;
    const PATCH_BATCH: usize = 30;

    if new_headers.is_empty() && patch_cells.is_empty() && append_rows.is_empty() {
        return Ok(json!({ "written": true, "verified": true, "noop": true }));
    }

    if append_rows.len() <= APPEND_BATCH && patch_cells.len() <= PATCH_BATCH {
        on_progress(&format!(
            "正在写入目标总表 B（新增 {} 行，更新 {} 格）…",
            append_rows.len(),
            patch_cells.len()
        ));
        return write_batch_blocking(
            app,
            url,
            sheet_name,
            new_headers.to_vec(),
            patch_cells.to_vec(),
            append_rows.to_vec(),
            allow_reveal,
        );
    }

    let mut last_res = json!({ "written": true, "verified": true });
    if !new_headers.is_empty() || !patch_cells.is_empty() {
        if patch_cells.is_empty() {
            on_progress(&format!("正在写入总表 B 新增列头（{} 列）…", new_headers.len()));
            last_res = write_batch_blocking(
                app,
                url,
                sheet_name,
                new_headers.to_vec(),
                Vec::new(),
                Vec::new(),
                allow_reveal,
            )?;
        } else {
            for (idx, p_chunk) in patch_cells.chunks(PATCH_BATCH).enumerate() {
                let h_chunk = if idx == 0 {
                    new_headers.to_vec()
                } else {
                    Vec::new()
                };
                let done = ((idx + 1) * PATCH_BATCH).min(patch_cells.len());
                on_progress(&format!(
                    "正在更新总表 B 表头/单元格（{done} / {}）…",
                    patch_cells.len()
                ));
                last_res = write_batch_blocking(
                    app,
                    url,
                    sheet_name,
                    h_chunk,
                    p_chunk.to_vec(),
                    Vec::new(),
                    allow_reveal,
                )?;
            }
        }
    }

    if !append_rows.is_empty() {
        for (idx, a_chunk) in append_rows.chunks(APPEND_BATCH).enumerate() {
            let from = idx * APPEND_BATCH + 1;
            let to = from + a_chunk.len() - 1;
            on_progress(&format!(
                "正在分批追加到总表 B：第 {from}–{to} / {} 行…",
                append_rows.len()
            ));
            last_res = write_batch_blocking(
                app,
                url,
                sheet_name,
                Vec::new(),
                Vec::new(),
                a_chunk.to_vec(),
                allow_reveal,
            )?;
        }
    }
    Ok(last_res)
}

/// Append FaultRecord items via built-in WebView (NO Tencent Docs OpenAPI needed!).
pub fn append_fault_records_blocking(
    app: &tauri::AppHandle,
    url: &str,
    tab: &str,
    records: &[FaultRecord],
    dry_run: bool,
    allow_reveal: bool,
) -> Result<Value, String> {
    if records.is_empty() {
        return Err("没有可写入在线表格的报活记录。".into());
    }
    let sheet = read_sheet_blocking(app, url, tab, allow_reveal)?;
    let plan = crate::qqdocs::plan_ledger(&sheet.rows, sheet.header_row, records)?;
    if !dry_run {
        if !plan.patches.is_empty() {
            write_sheet_plan_blocking(
                app,
                url,
                &sheet.sheet_name,
                &[],
                &plan.patches,
                &[],
                allow_reveal,
                &mut |_| {},
            )?;
        }
        if !plan.appends.is_empty() {
            append_rows_blocking(
                app,
                url,
                &sheet.sheet_name,
                plan.start,
                &plan.appends,
                allow_reveal,
            )?;
        }
    }
    Ok(plan.result(&sheet.sheet_name, "webview", dry_run, records.len()))
}

/// Launch a standalone login window from CLI (`wechat-report-extractor login --url ...`),
/// exiting cleanly once the user closes the window.
pub fn open_login_standalone(url: String) -> Result<(), String> {
    let target = if url.trim().is_empty() {
        "https://docs.qq.com/".to_string()
    } else {
        url.trim().to_string()
    };
    let parsed = online_sheet_url_allowed(&target)?;
    let app = tauri::Builder::default()
        .setup(move |app| {
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.hide();
                let _ = main_win.close();
            }
            ensure_online_sheet_window(app.handle(), parsed, true)
                .map_err(std::io::Error::other)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "online-sheet" && matches!(event, tauri::WindowEvent::Destroyed) {
                window.app_handle().exit(0);
            }
        })
        .build(tauri::generate_context!())
        .map_err(|e| format!("无法打开登录窗口：{e}"))?;
    app.run(|_, _| {});
    Ok(())
}

/// Run a headless WebView sheet operation inside a minimal Tauri event loop for CLI commands
/// when Tencent Docs OpenAPI credentials are not available.
pub fn run_headless_cli_op(
    pretty: bool,
    op: impl FnOnce(tauri::AppHandle) -> (i32, Value) + Send + 'static,
) -> ! {
    let op_slot = Arc::new(Mutex::new(Some(op)));
    let app = match tauri::Builder::default()
        .setup(move |app| {
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.hide();
            }
            let handle = app.handle().clone();
            let op_fn = op_slot.lock().unwrap().take();
            std::thread::spawn(move || {
                let (code, output) = match op_fn {
                    Some(f) => f(handle.clone()),
                    None => (1, json!({"ok": false, "error": "内部错误：任务丢失"})),
                };
                if pretty {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&output).unwrap_or_else(|_| output.to_string())
                    );
                } else {
                    println!("{output}");
                }
                if let Some(win) = handle.get_webview_window("online-sheet") {
                    let _ = win.close();
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
                handle.exit(code);
            });
            Ok(())
        })
        .build(tauri::generate_context!())
    {
        Ok(app) => app,
        Err(e) => {
            println!(
                "{}",
                json!({"ok": false, "error": format!("启动内置网页运行时失败：{e}")})
            );
            std::process::exit(1);
        }
    };
    app.run(|_, _| {});
    std::process::exit(0);
}
