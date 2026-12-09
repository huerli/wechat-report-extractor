use crate::{models::FaultRecord, storage::default_local_data_dir};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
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

static ONLINE_SHEET_ACTIVITY_SEQ: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Schedule automatic disposal of the hidden `online-sheet` WebView after 90s of inactivity.
/// Tencent Docs keeps a ~700MB Canvas + WebSocket WebKitWebProcess alive while open; closing
/// it when hidden & idle reclaims RAM/CPU without touching persistent login cookies on disk.
fn schedule_online_sheet_idle_reclaim(app: &tauri::AppHandle) {
    use std::sync::atomic::Ordering;
    let seq = ONLINE_SHEET_ACTIVITY_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(90));
        if ONLINE_SHEET_ACTIVITY_SEQ.load(Ordering::SeqCst) != seq {
            return;
        }
        if let Some(win) = handle.get_webview_window("online-sheet") {
            if !win.is_visible().unwrap_or(true) {
                let _ = win.close();
            }
        }
    });
}

fn ensure_online_sheet_window(
    app: &tauri::AppHandle,
    parsed: url::Url,
    visible: bool,
) -> Result<(tauri::WebviewWindow, bool), String> {
    ONLINE_SHEET_ACTIVITY_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
    const EMPTY_STOP = 45;

    function textOf(val, depth = 0) {
      if (val === null || val === undefined || depth > 4) return '';
      if (typeof val === 'string') return val.trim();
      if (typeof val === 'number') return Number.isFinite(val) ? String(val) : '';
      if (typeof val === 'boolean') return val ? 'TRUE' : 'FALSE';
      if (Array.isArray(val)) return val.map(item => textOf(item, depth + 1)).filter(Boolean).join('');
      if (typeof val === 'object') {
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
        300;
      let cols =
        tryNum(() => sheet.getLastColumn?.()) ||
        tryNum(() => sheet.getMaxColumns?.()) ||
        tryNum(() => sheet.getMaxColumn?.()) ||
        tryNum(() => sheet.getColCount?.()) ||
        tryNum(() => sheet.getColumnCount?.()) ||
        tryNum(() => sheet.colCount) ||
        tryNum(() => sheet.columnCount) ||
        tryNum(() => sheet.maxCol) ||
        40;
      return {
        rows: Math.min(Math.max(rows, 1), MAX_ROWS),
        cols: Math.min(Math.max(cols, 1), MAX_COLS),
        truncated: rows > MAX_ROWS || cols > MAX_COLS,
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
        const bounds = getSheetBounds(sheet);
        const rows = [];
        let seenData = false;
        let firstRowIndex = 0;
        let emptyRun = 0;
        let maxColUsed = 0;
        for (let r = 0; r < bounds.rows; r++) {
          const row = [];
          let rowHasData = false;
          let lastNonEmpty = -1;
          for (let c = 0; c < bounds.cols; c++) {
            let cell = null;
            try { cell = readCell(sheet, r, c); } catch {}
            const s = textOf(cell);
            row.push(s);
            if (s !== '') {
              rowHasData = true;
              lastNonEmpty = c;
            }
          }
          if (rowHasData) {
            if (!seenData) firstRowIndex = r;
            seenData = true;
            emptyRun = 0;
            maxColUsed = Math.max(maxColUsed, lastNonEmpty + 1);
            rows.push(row);
          } else if (seenData) {
            rows.push(row);
            emptyRun++;
            if (emptyRun >= EMPTY_STOP) break;
          } else if (r >= 60) {
            break;
          }
        }
        while (rows.length && rows[rows.length - 1].every(v => v === '')) rows.pop();
        const trimmed = rows.map(r => r.slice(0, maxColUsed));
        const isActive = sheet === active;
        const partialChunk =
          bounds.rows > 260 &&
          trimmed.length > 0 &&
          trimmed.length < bounds.rows &&
          (trimmed.length % 256 === 0 || (trimmed.length >= 240 && trimmed.length <= 260));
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

    const domSheets = extractDomTables(wins);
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
    let mut partial_fallback: Option<Value> = None;
    let mut partial_deadline: Option<std::time::Instant> = None;
    let mut prev_total_rows: Option<usize> = None;
    let mut stable_hits: usize = 0;
    let mut tab_switch_tried = false;

    loop {
        match eval_extract_once(&window) {
            Ok(extracted) if extracted.get("ok").and_then(Value::as_bool) == Some(true) => {
                let cur_url = extracted["url"].as_str().unwrap_or("");
                if !url_matches_expected(cur_url, &expected_url) {
                    last_error = Some("正在打开目标在线文档，请稍候…".into());
                    prev_total_rows = None;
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
                        prev_total_rows = None;
                        stable_hits = 0;
                        std::thread::sleep(std::time::Duration::from_millis(900));
                        continue;
                    }
                }
                let has_partial = extracted["sheets"].as_array().is_some_and(|arr| {
                    arr.iter()
                        .any(|s| s.get("partial_chunk").and_then(Value::as_bool) == Some(true))
                });
                let cur_total_rows: usize = extracted["sheets"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .map(|s| s["rows"].as_array().map_or(0, Vec::len))
                            .sum()
                    })
                    .unwrap_or(0);
                let max_sheet_bounds: usize = extracted["sheets"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|s| s["sheet_row_count"].as_u64())
                            .max()
                            .unwrap_or(0) as usize
                    })
                    .unwrap_or(0);

                if prev_total_rows == Some(cur_total_rows) {
                    stable_hits += 1;
                } else {
                    prev_total_rows = Some(cur_total_rows);
                    stable_hits = 0;
                }

                let still_streaming =
                    has_partial || (max_sheet_bounds > 260 && stable_hits < 1);
                if still_streaming {
                    let p_dead = *partial_deadline.get_or_insert_with(|| {
                        std::time::Instant::now() + std::time::Duration::from_secs(18)
                    });
                    if std::time::Instant::now() < p_dead {
                        partial_fallback = Some(extracted);
                        std::thread::sleep(std::time::Duration::from_millis(650));
                        continue;
                    }
                }
                schedule_online_sheet_idle_reclaim(app);
                return pick_webview_sheet(&extracted, url, tab);
            }
            Ok(extracted) => {
                last_error = extracted
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            Err(err) => {
                last_error = Some(err);
            }
        }
        if std::time::Instant::now() >= deadline {
            if let Some(fb) = partial_fallback.take() {
                schedule_online_sheet_idle_reclaim(app);
                return pick_webview_sheet(&fb, url, tab);
            }
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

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

  function normText(s) {{
    return String(s ?? '').replace(/\r\n?/g, '\n').trim();
  }}

  function cellsMatch(actualRaw, expectedRaw) {{
    const a = normText(actualRaw);
    const e = normText(expectedRaw);
    if (a === e) return true;
    if (!a || !e) return false;
    // Handle Tencent Docs auto-formatting dates (e.g. "2026-11-20 22:31:00" -> "26/11/20 22:31:00" or "2026/11/20 22:31")
    const dtE = e.match(/^(\d{{4}})[-/](\d{{1,2}})[-/](\d{{1,2}})(?:[ T](\d{{1,2}}):(\d{{2}})(?::(\d{{2}}))?)?$/);
    const dtA = a.match(/^(\d{{2,4}})[-/](\d{{1,2}})[-/](\d{{1,2}})(?:[ T](\d{{1,2}}):(\d{{2}})(?::(\d{{2}}))?)?$/);
    if (dtE && dtA) {{
      const yOk = dtA[1] === dtE[1] || dtA[1] === dtE[1].slice(2);
      const mOk = Number(dtA[2]) === Number(dtE[2]);
      const dOk = Number(dtA[3]) === Number(dtE[3]);
      if (yOk && mOk && dOk) {{
        if (!dtE[4] || !dtA[4]) return true;
        return Number(dtA[4]) === Number(dtE[4]) && Number(dtA[5]) === Number(dtE[5]);
      }}
    }}
    return false;
  }}

  function cellTextOf(val, depth = 0) {{
    if (val === null || val === undefined || depth > 4) return '';
    if (typeof val === 'string') return normText(val);
    if (typeof val === 'number') return Number.isFinite(val) ? String(val) : '';
    if (typeof val === 'boolean') return val ? 'TRUE' : 'FALSE';
    if (Array.isArray(val)) return normText(val.map(item => cellTextOf(item, depth + 1)).filter(Boolean).join(''));
    if (typeof val === 'object') {{
      if (typeof val.getFormattedValue === 'function') {{
        try {{ const s = cellTextOf(val.getFormattedValue(), depth + 1); if (s) return s; }} catch {{}}
      }}
      for (const key of ['formattedValue', 'displayValue', 'text', 'm', 'value', 'v', 't']) {{
        if (val[key] !== undefined && val[key] !== null) {{
          const s = cellTextOf(val[key], depth + 1);
          if (s !== '') return s;
        }}
      }}
      if (typeof val.getValue === 'function') {{
        try {{ const s = cellTextOf(val.getValue(), depth + 1); if (s) return s; }} catch {{}}
      }}
      if (typeof val.getText === 'function') {{
        try {{ const s = cellTextOf(val.getText(), depth + 1); if (s) return s; }} catch {{}}
      }}
      if (val.effectiveValue && typeof val.effectiveValue === 'object') {{
        for (const k of ['stringValue', 'numberValue', 'boolValue', 'formulaValue']) {{
          if (val.effectiveValue[k] != null) return normText(val.effectiveValue[k]);
        }}
      }}
      if (val.userEnteredValue && typeof val.userEnteredValue === 'object') {{
        for (const k of ['stringValue', 'numberValue', 'boolValue', 'formulaValue']) {{
          if (val.userEnteredValue[k] != null) return normText(val.userEnteredValue[k]);
        }}
      }}
    }}
    return '';
  }}

  function readCellText(sheet, r, c) {{
    try {{
      let cell = null;
      if (typeof sheet.getCellDataAtPosition === 'function') cell = sheet.getCellDataAtPosition(r, c);
      else if (typeof sheet.getCellData === 'function') cell = sheet.getCellData(r, c);
      else if (typeof sheet.getCell === 'function') cell = sheet.getCell(r, c);
      else if (typeof sheet.getCellValue === 'function') cell = sheet.getCellValue(r, c);
      return cellTextOf(cell);
    }} catch {{
      return '';
    }}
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
          const target = list.find(s => ((s.getSheetName?.() || s.getName?.() || s.name || s.title || '').trim() === PAYLOAD.sheet_name.trim()));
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
            if (!inserted || normText(editor.innerText) !== expected) {{
              // In hidden/unfocused WebKitGTK windows, execCommand is ignored; trigger customPaste first.
              const dt = new DataTransfer();
              dt.setData('text/plain', text);
              editor.dispatchEvent(new ClipboardEvent('paste', {{ bubbles: true, cancelable: true, clipboardData: dt }}));
            }}
          }}
        }} catch {{}}
        await sleep(25);

        // If editor DOM still doesn't hold the new text (hidden WebView), update DOM directly so DeltaBasedEditor's MutationObserver syncs it.
        if (normText(editor.innerText) !== expected) {{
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

        let after = readCellText(sheet, r, c);
        if (!cellsMatch(after, expected)) {{
          await sleep(65);
          after = readCellText(sheet, r, c);
        }}
        return cellsMatch(after, expected);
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
        if (readCellText(sheet, r, c) === expected) {{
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
            const actual = readCellText(sheet, c.row, c.col);
            if (cellsMatch(actual, c.value)) okCount++;
            else sampleFail = {{ row: c.row, col: c.col, expected: normText(c.value), actual }};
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
        const pasteWorked = probeCol < 0 || readCellText(sheet, startRow, probeCol) === probeExpected;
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

fn verify_write_samples(window: &tauri::WebviewWindow, payload: &Value) -> (bool, usize, usize) {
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
        return (false, 0, 0);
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
    if (!sheet) return {{ checked: 0, matched: 0 }};
    function normText(s) {{
      return String(s ?? '').replace(/\r\n?/g, '\n').trim();
    }}
    function cellsMatch(actualRaw, expectedRaw) {{
      const a = normText(actualRaw);
      const e = normText(expectedRaw);
      if (a === e) return true;
      if (!a || !e) return false;
      const dtE = e.match(/^(\d{{4}})[-/](\d{{1,2}})[-/](\d{{1,2}})(?:[ T](\d{{1,2}}):(\d{{2}})(?::(\d{{2}}))?)?$/);
      const dtA = a.match(/^(\d{{2,4}})[-/](\d{{1,2}})[-/](\d{{1,2}})(?:[ T](\d{{1,2}}):(\d{{2}})(?::(\d{{2}}))?)?$/);
      if (dtE && dtA) {{
        const yOk = dtA[1] === dtE[1] || dtA[1] === dtE[1].slice(2);
        const mOk = Number(dtA[2]) === Number(dtE[2]);
        const dOk = Number(dtA[3]) === Number(dtE[3]);
        if (yOk && mOk && dOk) {{
          if (!dtE[4] || !dtA[4]) return true;
          return Number(dtA[4]) === Number(dtE[4]) && Number(dtA[5]) === Number(dtE[5]);
        }}
      }}
      return false;
    }}
    function textOf(val, depth = 0) {{
      if (val === null || val === undefined || depth > 4) return '';
      if (typeof val === 'string') return normText(val);
      if (typeof val === 'number') return Number.isFinite(val) ? String(val) : '';
      if (typeof val === 'boolean') return val ? 'TRUE' : 'FALSE';
      if (Array.isArray(val)) return normText(val.map(item => textOf(item, depth + 1)).filter(Boolean).join(''));
      if (typeof val === 'object') {{
        if (typeof val.getFormattedValue === 'function') {{
          try {{ const s = textOf(val.getFormattedValue(), depth + 1); if (s) return s; }} catch {{}}
        }}
        for (const key of ['formattedValue', 'displayValue', 'text', 'm', 'value', 'v', 't']) {{
          if (val[key] !== undefined && val[key] !== null) {{
            const s = textOf(val[key], depth + 1);
            if (s !== '') return s;
          }}
        }}
        if (typeof val.getValue === 'function') {{
          try {{ const s = textOf(val.getValue(), depth + 1); if (s) return s; }} catch {{}}
        }}
        if (typeof val.getText === 'function') {{
          try {{ const s = textOf(val.getText(), depth + 1); if (s) return s; }} catch {{}}
        }}
        if (val.effectiveValue && typeof val.effectiveValue === 'object') {{
          for (const k of ['stringValue', 'numberValue', 'boolValue', 'formulaValue']) {{
            if (val.effectiveValue[k] != null) return normText(val.effectiveValue[k]);
          }}
        }}
        if (val.userEnteredValue && typeof val.userEnteredValue === 'object') {{
          for (const k of ['stringValue', 'numberValue', 'boolValue', 'formulaValue']) {{
            if (val.userEnteredValue[k] != null) return normText(val.userEnteredValue[k]);
          }}
        }}
      }}
      return '';
    }}
    let matched = 0;
    for (const s of SAMPLES) {{
      let cell = null;
      if (typeof sheet.getCellDataAtPosition === 'function') cell = sheet.getCellDataAtPosition(s.row, s.col);
      else if (typeof sheet.getCellData === 'function') cell = sheet.getCellData(s.row, s.col);
      else if (typeof sheet.getCell === 'function') cell = sheet.getCell(s.row, s.col);
      else if (typeof sheet.getCellValue === 'function') cell = sheet.getCellValue(s.row, s.col);
      if (cellsMatch(textOf(cell), s.expected)) matched++;
    }}
    return {{ checked: SAMPLES.length, matched }};
  }} catch {{
    return {{ checked: 0, matched: 0 }};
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
        return (false, 0, 0);
    }
    if let Ok(raw) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
        if let Ok(v) = parse_eval_json(&raw) {
            let checked = v["checked"].as_u64().unwrap_or(0) as usize;
            let matched = v["matched"].as_u64().unwrap_or(0) as usize;
            return (checked > 0 && matched == checked, checked, matched);
        }
    }
    (false, 0, 0)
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
    let expected_url = parsed.clone();
    let (window, navigated) = ensure_online_sheet_window(app, parsed, false)?;
    let was_hidden = !window.is_visible().unwrap_or(true);
    let payload = json!({
        "sheet_name": sheet_name,
        "new_headers": new_headers,
        "patch_cells": patch_cells,
        "append_rows": append_rows,
    });

    let deadline = std::time::Instant::now()
        + std::time::Duration::from_secs(if navigated { 24 } else { 6 });
    if navigated {
        std::thread::sleep(std::time::Duration::from_millis(1200));
    }
    let mut prev_rows: Option<usize> = None;
    let mut stable: usize = 0;
    loop {
        if let Ok(ex) = eval_extract_once(&window) {
            if ex.get("ok").and_then(Value::as_bool) == Some(true)
                && url_matches_expected(ex["url"].as_str().unwrap_or(""), &expected_url)
            {
                let has_partial = ex["sheets"].as_array().is_some_and(|arr| {
                    arr.iter()
                        .any(|s| s.get("partial_chunk").and_then(Value::as_bool) == Some(true))
                });
                let cur_rows: usize = ex["sheets"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .map(|s| s["rows"].as_array().map_or(0, Vec::len))
                            .sum()
                    })
                    .unwrap_or(0);
                let max_bounds: usize = ex["sheets"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|s| s["sheet_row_count"].as_u64())
                            .max()
                            .unwrap_or(0) as usize
                    })
                    .unwrap_or(0);
                if prev_rows == Some(cur_rows) {
                    stable += 1;
                } else {
                    prev_rows = Some(cur_rows);
                    stable = 0;
                }
                if !has_partial && (max_bounds <= 260 || stable >= 1) {
                    break;
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(600));
    }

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
    let (mut verified, mut checked, mut matched) = verify_write_samples(&window, &payload);

    if !verified && allow_reveal {
        reveal_online_sheet_window(&window);
        std::thread::sleep(std::time::Duration::from_millis(600));
        if let Ok(retry_res) = run_write_job_once(&window, &payload, &format!("w-{stamp}-2")) {
            write_res = retry_res;
            if write_res.get("ok").and_then(Value::as_bool) == Some(true) {
                std::thread::sleep(std::time::Duration::from_millis(600));
                let (v2, c2, m2) = verify_write_samples(&window, &payload);
                verified = v2;
                checked = c2;
                matched = m2;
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
        return Err(format!(
            "在线表格前端未确认写入生效（校验 {matched}/{checked}，方式 {}），请确认已在内置窗口登录目标文档且拥有编辑权限。",
            write_res["method"].as_str().unwrap_or("none")
        ));
    }

    schedule_online_sheet_idle_reclaim(app);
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
    let headers = sheet
        .rows
        .first()
        .ok_or("目标工作表第一行缺少表头，请先填写报活台账表头。")?;

    let cols = crate::qqdocs::resolve_ledger_columns(headers)?;
    let id_col = cols.id_col;
    let seq_col = cols.seq_col;
    let combined_vehicle = cols.combined_vehicle;
    let fields = cols.fields;
    let width = cols.width;

    let mut known_ids: HashSet<String> = if let Some(ic) = id_col {
        sheet
            .rows
            .iter()
            .skip(1)
            .filter_map(|r| r.get(ic))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        HashSet::new()
    };

    let last_content_offset: usize = sheet
        .rows
        .iter()
        .enumerate()
        .skip(1)
        .rev()
        .find(|(_, row)| {
            row.iter()
                .enumerate()
                .any(|(ci, cell)| Some(ci) != seq_col && !cell.trim().is_empty())
        })
        .map(|(idx, _)| idx)
        .unwrap_or(0);

    let mut next_seq: i64 = if let Some(sc) = seq_col {
        sheet
            .rows
            .iter()
            .take(last_content_offset + 1)
            .skip(1)
            .filter_map(|r| r.get(sc))
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .max()
            .unwrap_or(0)
            + 1
    } else {
        1
    };

    let mut rows_to_append: Vec<Vec<String>> = Vec::new();
    let mut deduplicated = 0usize;

    for rec in records {
        let rec_id = format!("wre-{}", rec.id.trim());
        if id_col.is_some() && !known_ids.insert(rec_id.clone()) {
            deduplicated += 1;
            continue;
        }
        let values = rec.to_tencent_cells();
        let mut row = vec![String::new(); width];
        if let Some(ic) = id_col {
            row[ic] = rec_id;
        }
        if let Some(sc) = seq_col {
            row[sc] = next_seq.to_string();
            next_seq += 1;
        }
        if let Some(cv) = combined_vehicle {
            row[cv] = if values[2].is_empty() {
                values[0].clone()
            } else {
                format!("{} / {}", values[0], values[2])
            };
        }
        for (idx_opt, val) in fields.iter().zip(values) {
            if let Some(idx) = idx_opt {
                row[*idx] = val;
            }
        }
        rows_to_append.push(row);
    }

    let pending = rows_to_append.len();
    let mut written = 0usize;
    if !dry_run && pending > 0 {
        let start_row = sheet.header_row + last_content_offset + 1;
        append_rows_blocking(
            app,
            url,
            &sheet.sheet_name,
            start_row,
            &rows_to_append,
            allow_reveal,
        )?;
        written = pending;
    }

    Ok(json!({
        "sheetName": sheet.sheet_name,
        "method": "webview",
        "inputCount": records.len(),
        "deduplicated": deduplicated,
        "wouldAppend": pending,
        "written": written,
        "dryRun": dry_run,
        "message": if dry_run {
            format!("试运行完成（内置网页模式）：目标表「{}」预计新增 {} 条，去重 {} 条。", sheet.sheet_name, pending, deduplicated)
        } else {
            format!("已通过内置网页成功写入「{}」{} 条记录（去重 {} 条）。", sheet.sheet_name, written, deduplicated)
        }
    }))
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
