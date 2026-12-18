use crate::{
    platform_client, qqdocs, sheet_webview,
    storage::{default_local_data_dir, write_json_value},
};
use calamine::{open_workbook_auto_from_rs, Data, ExcelDateTime, ExcelDateTimeType, Reader};
use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use regex::Regex;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use url::Url;

const SYNC_CONFIG_FILE: &str = "sheet_sync_config.json";
const SYNC_LOGS_FILE: &str = "sheet_sync_logs.json";
const MAX_SYNC_LOGS: usize = 100;
pub(crate) const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_ROWS_PER_SHEET: usize = 50_000;
pub(crate) const MAX_COLS_PER_SHEET: usize = 512;

fn re_cached(slot: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    slot.get_or_init(|| Regex::new(pattern).unwrap())
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FieldMapping {
    pub source_col: String,
    pub target_col: String,
    #[serde(default)]
    pub transform: String, // "none" | "clean_loco" | "clean_time" | "constant"
    #[serde(default)]
    pub default_value: String,
    #[serde(default)]
    pub protect_non_empty: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceTableConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub source_kind: String, // "url" | "file"
    pub url: String,
    #[serde(default)]
    pub sheet_name: String,
    #[serde(default)]
    pub index_col: String,
    #[serde(default)]
    pub time_col: String,
    #[serde(default)]
    pub desc_col: String,
    #[serde(default)]
    pub index_prefix: String,
    #[serde(default)]
    pub filter_col: String,
    #[serde(default)]
    pub filter_value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub mappings: Vec<FieldMapping>,
}

impl Default for SourceTableConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            source_kind: String::new(),
            url: String::new(),
            sheet_name: String::new(),
            index_col: String::new(),
            time_col: String::new(),
            desc_col: String::new(),
            index_prefix: String::new(),
            filter_col: String::new(),
            filter_value: String::new(),
            enabled: true,
            mappings: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct TargetTableConfig {
    #[serde(default)]
    pub source_kind: String, // "url" | "file"
    pub url: String,
    #[serde(default)]
    pub sheet_name: String,
    #[serde(default)]
    pub index_col: String, // B 表中的「A 表序号索引列」
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ScheduleConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub daily_time: String, // "HH:MM"
    #[serde(default)]
    pub last_run_date: String, // "YYYY-MM-DD"
    #[serde(default)]
    pub last_run_at: String,
    #[serde(default)]
    pub last_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SyncTaskConfig {
    #[serde(default)]
    pub use_tencent_mcp: bool,
    #[serde(default)]
    pub notify_chat: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub baseline_time: String, // "YYYY-MM-DD HH:MM:SS" or "YYYY-MM-DD"
    #[serde(default)]
    pub advance_baseline: bool,
    #[serde(default = "default_true")]
    pub protect_non_empty: bool,
    #[serde(default)]
    pub filtered_only: bool,
    #[serde(default)]
    pub sources: Vec<SourceTableConfig>,
    #[serde(default)]
    pub target: TargetTableConfig,
    #[serde(default)]
    pub schedule: ScheduleConfig,
}

impl Default for SyncTaskConfig {
    fn default() -> Self {
        Self {
            use_tencent_mcp: false,
            notify_chat: String::new(),
            id: String::new(),
            name: String::new(),
            baseline_time: String::new(),
            advance_baseline: false,
            protect_non_empty: true,
            filtered_only: false,
            sources: Vec::new(),
            target: TargetTableConfig {
                source_kind: String::new(),
                url: String::new(),
                sheet_name: String::new(),
                index_col: "A表序号索引".into(),
            },
            schedule: ScheduleConfig {
                enabled: false,
                daily_time: "08:45".into(),
                last_run_date: String::new(),
                last_run_at: String::new(),
                last_status: String::new(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SheetSnapshot {
    #[serde(skip)]
    pub mcp_identity: Option<[u8; 32]>,
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub rows: Vec<Vec<String>>,
    #[serde(default)]
    pub header_row: usize,
    #[serde(default)]
    pub orig_row_indices: Vec<usize>,
    #[serde(default)]
    pub sheet_name: String,
}

#[derive(Debug, Clone)]
pub struct SourceInput {
    pub source_id: String,
    pub sheet: SheetSnapshot,
}

fn config_path() -> PathBuf {
    default_local_data_dir().join(SYNC_CONFIG_FILE)
}

fn logs_path() -> PathBuf {
    default_local_data_dir().join(SYNC_LOGS_FILE)
}

fn read_json_file(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_else(|| json!({}))
}

pub fn load_tasks() -> Vec<SyncTaskConfig> {
    let val = read_json_file(&config_path());
    val.get("tasks")
        .and_then(|v| serde_json::from_value::<Vec<SyncTaskConfig>>(v.clone()).ok())
        .unwrap_or_default()
}

pub fn save_tasks(tasks: &[SyncTaskConfig]) -> Result<(), String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建同步配置目录：{e}"))?;
    }
    write_json_value(&path, &json!({ "tasks": tasks }))
        .map_err(|e| format!("保存多表同步配置失败：{e}"))
}

pub fn load_logs() -> Vec<Value> {
    let val = read_json_file(&logs_path());
    val.get("logs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn append_log(entry: Value) -> Result<Vec<Value>, String> {
    let mut logs = load_logs();
    logs.insert(0, entry);
    logs.truncate(MAX_SYNC_LOGS);
    let path = logs_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建同步日志目录：{e}"))?;
    }
    write_json_value(&path, &json!({ "logs": logs }))
        .map_err(|e| format!("保存多表同步日志失败：{e}"))?;
    Ok(logs)
}

pub fn save_task(mut task: SyncTaskConfig) -> Result<(SyncTaskConfig, Vec<SyncTaskConfig>), String> {
    if task.id.trim().is_empty() {
        task.id = format!("sync-{}", Local::now().timestamp_millis());
    }
    if task.target.index_col.trim().is_empty() {
        task.target.index_col = "A表序号索引".into();
    }
    validate_task(&task)?;
    let mut tasks = load_tasks();
    if let Some(slot) = tasks.iter_mut().find(|t| t.id == task.id) {
        *slot = task.clone();
    } else {
        tasks.push(task.clone());
    }
    save_tasks(&tasks)?;
    Ok((task, tasks))
}

pub fn delete_task(id: &str) -> Result<Vec<SyncTaskConfig>, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("缺少任务 ID".into());
    }
    let mut tasks = load_tasks();
    tasks.retain(|t| t.id != id);
    save_tasks(&tasks)?;
    Ok(tasks)
}

pub fn mark_task_run(
    id: &str,
    status: &str,
    new_baseline: Option<&str>,
) -> Result<Vec<SyncTaskConfig>, String> {
    let mut tasks = load_tasks();
    if let Some(task) = tasks.iter_mut().find(|t| t.id == id) {
        let now = Local::now();
        task.schedule.last_run_date = now.format("%Y-%m-%d").to_string();
        task.schedule.last_run_at = now.format("%Y-%m-%d %H:%M:%S").to_string();
        task.schedule.last_status = status.to_string();
        if let Some(bl) = new_baseline.map(str::trim).filter(|s| !s.is_empty()) {
            if task.advance_baseline {
                task.baseline_time = bl.to_string();
            }
        }
        save_tasks(&tasks)?;
    }
    Ok(tasks)
}

fn is_valid_hhmm(raw: &str) -> bool {
    let parts: Vec<&str> = raw.trim().split(':').collect();
    if parts.len() != 2 {
        return false;
    }
    matches!(
        (parts[0].parse::<u32>(), parts[1].parse::<u32>()),
        (Ok(h), Ok(m)) if h < 24 && m < 60
    )
}

pub fn validate_task(task: &SyncTaskConfig) -> Result<(), String> {
    if task.id.trim().is_empty() {
        return Err("同步任务缺少有效 ID".into());
    }
    if task.name.trim().is_empty() {
        return Err("请输入同步任务名称".into());
    }
    if task.target.index_col.trim().is_empty() {
        return Err("请指定 B 表的「A 表序号索引列」名称".into());
    }
    if !task.baseline_time.trim().is_empty() && parse_baseline_dt(&task.baseline_time).is_none() {
        return Err("时间基线格式无效，请使用 YYYY-MM-DD HH:MM:SS 或 YYYY-MM-DD".into());
    }
    if task.schedule.enabled && !is_valid_hhmm(&task.schedule.daily_time) {
        return Err("每日定时时间格式无效，请使用 HH:MM（例如 08:45）".into());
    }
    Ok(())
}

// ===== Time & Locomotive Cleaning Helpers =====

pub(crate) fn normalize_sheet_time(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Excel serial datetime
    if let Ok(serial) = trimmed.parse::<f64>() {
        if serial > 20_000.0 && serial < 90_000.0 {
            if let Some(dt) =
                ExcelDateTime::new(serial, ExcelDateTimeType::DateTime, false).as_datetime()
            {
                return Some(dt.format("%Y-%m-%d %H:%M:%S").to_string());
            }
        }
    }
    // Compact 14-digit timestamp YYYYMMDDHHMMSS
    if trimmed.len() == 14 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, "%Y%m%d%H%M%S") {
            return Some(dt.format("%Y-%m-%d %H:%M:%S").to_string());
        }
    }
    // Chinese date with optional time
    static CN_COLON: OnceLock<Regex> = OnceLock::new();
    let cn_colon = re_cached(
        &CN_COLON,
        r"^(\d{4})年(\d{1,2})月(\d{1,2})日(?:\s+(\d{1,2}):(\d{1,2})(?::(\d{1,2}))?)?$",
    );
    if let Some(c) = cn_colon.captures(trimmed) {
        let y: i32 = c[1].parse().ok()?;
        let m: u32 = c[2].parse().ok()?;
        let d: u32 = c[3].parse().ok()?;
        let hh: u32 = c.get(4).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let mm: u32 = c.get(5).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let ss: u32 = c.get(6).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let date = NaiveDate::from_ymd_opt(y, m, d)?;
        let time = NaiveTime::from_hms_opt(hh, mm, ss)?;
        return Some(
            NaiveDateTime::new(date, time)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        );
    }
    // Flexible Y/M/D or Y-M-D with optional H:M(:S)
    static YMD: OnceLock<Regex> = OnceLock::new();
    let ymd = re_cached(
        &YMD,
        r"^(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})(?:[T\s]+(\d{1,2}):(\d{1,2})(?::(\d{1,2}))?(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?$",
    );
    if let Some(c) = ymd.captures(trimmed) {
        let y: i32 = c[1].parse().ok()?;
        let m: u32 = c[2].parse().ok()?;
        let d: u32 = c[3].parse().ok()?;
        let hh: u32 = c.get(4).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let mm: u32 = c.get(5).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let ss: u32 = c.get(6).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let date = NaiveDate::from_ymd_opt(y, m, d)?;
        let time = NaiveTime::from_hms_opt(hh, mm, ss)?;
        return Some(
            NaiveDateTime::new(date, time)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        );
    }
    // 2-digit year YY/M/D H:M(:S)
    static YY_MD: OnceLock<Regex> = OnceLock::new();
    let yy_md = re_cached(
        &YY_MD,
        r"^(\d{2})[-/.](\d{1,2})[-/.](\d{1,2})(?:[T\s]+(\d{1,2}):(\d{1,2})(?::(\d{1,2}))?)?$",
    );
    if let Some(c) = yy_md.captures(trimmed) {
        let yy: i32 = c[1].parse().ok()?;
        let m: u32 = c[2].parse().ok()?;
        let d: u32 = c[3].parse().ok()?;
        let hh: u32 = c.get(4).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let mm: u32 = c.get(5).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let ss: u32 = c.get(6).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        let date = NaiveDate::from_ymd_opt(2000 + yy, m, d)?;
        let time = NaiveTime::from_hms_opt(hh, mm, ss)?;
        return Some(
            NaiveDateTime::new(date, time)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        );
    }
    None
}

fn extract_hms_from_text(text: &str) -> Option<(u32, u32, u32)> {
    static CN_HMS_RE: OnceLock<Regex> = OnceLock::new();
    let cn_re = re_cached(
        &CN_HMS_RE,
        r"(\d{1,2})\s*时\s*(\d{1,2})\s*分(?:\s*(\d{1,2})\s*秒)?",
    );
    if let Some(c) = cn_re.captures(text) {
        let hh: u32 = c[1].parse().ok()?;
        let mm: u32 = c[2].parse().ok()?;
        let ss: u32 = c.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
        if hh <= 23 && mm <= 59 && ss <= 59 {
            return Some((hh, mm, ss));
        }
    }
    static COLON_HMS_RE: OnceLock<Regex> = OnceLock::new();
    let colon_re = re_cached(
        &COLON_HMS_RE,
        r"(?:^|[^\d])(\d{1,2})\s*[:：]\s*(\d{2})(?:\s*[:：]\s*(\d{2}))?",
    );
    for c in colon_re.captures_iter(text) {
        let Ok(hh) = c[1].parse::<u32>() else {
            continue;
        };
        let Ok(mm) = c[2].parse::<u32>() else {
            continue;
        };
        let ss: u32 = c.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
        if hh <= 23 && mm <= 59 && ss <= 59 {
            return Some((hh, mm, ss));
        }
    }
    None
}

pub fn clean_sheet_time(raw: &str, desc: Option<&str>, fallback_year: i32) -> Option<String> {
    let trimmed = raw.trim().replace('：', ":").replace('号', "日");
    let desc_text = desc.unwrap_or("");
    let fmt = |y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32| -> Option<String> {
        let date = NaiveDate::from_ymd_opt(y, m, d)?;
        let time = NaiveTime::from_hms_opt(hh, mm, ss)?;
        Some(
            NaiveDateTime::new(date, time)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        )
    };

    if trimmed.is_empty() {
        static DESC_FULL_YMD_RE: OnceLock<Regex> = OnceLock::new();
        let full_ymd = re_cached(
            &DESC_FULL_YMD_RE,
            r"(20\d{2})[-/.](\d{1,2})[-/.](\d{1,2})\s+(\d{1,2})\s*[:：]\s*(\d{2})(?:\s*[:：]\s*(\d{2}))?",
        );
        if let Some(c) = full_ymd.captures(desc_text) {
            let y: i32 = c[1].parse().ok()?;
            let m: u32 = c[2].parse().ok()?;
            let d: u32 = c[3].parse().ok()?;
            let hh: u32 = c[4].parse().ok()?;
            let mm: u32 = c[5].parse().ok()?;
            let ss: u32 = c.get(6).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
            if let Some(res) = fmt(y, m, d, hh, mm, ss) {
                return Some(res);
            }
        }
        static DESC_MD_HMS_RE: OnceLock<Regex> = OnceLock::new();
        let md_hms = re_cached(
            &DESC_MD_HMS_RE,
            r"(?:^|[^\d-])(\d{1,2})[-/](\d{1,2})\s+(\d{1,2})\s*[:：]\s*(\d{2})(?:\s*[:：]\s*(\d{2}))?",
        );
        if let Some(c) = md_hms.captures(desc_text) {
            let m: u32 = c[1].parse().ok()?;
            let d: u32 = c[2].parse().ok()?;
            let hh: u32 = c[3].parse().ok()?;
            let mm: u32 = c[4].parse().ok()?;
            let ss: u32 = c.get(5).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
            if let Some(res) = fmt(fallback_year, m, d, hh, mm, ss) {
                return Some(res);
            }
        }
        static DESC_MD_RE: OnceLock<Regex> = OnceLock::new();
        let md_re = re_cached(
            &DESC_MD_RE,
            r"(?:(20\d{2})\s*年\s*)?(\d{1,2})\s*月\s*(\d{1,2})\s*[日号]",
        );
        if let Some(c) = md_re.captures(desc_text) {
            let y: i32 = c
                .get(1)
                .and_then(|v| v.as_str().parse().ok())
                .unwrap_or(fallback_year);
            let m: u32 = c[2].parse().ok()?;
            let d: u32 = c[3].parse().ok()?;
            let (hh, mm, ss) = extract_hms_from_text(desc_text).unwrap_or((0, 0, 0));
            return fmt(y, m, d, hh, mm, ss);
        }
        return None;
    }

    static CN_FULL_RE: OnceLock<Regex> = OnceLock::new();
    let cn_full = re_cached(
        &CN_FULL_RE,
        r"^(\d{4})\s*年\s*(\d{1,2})\s*月\s*(\d{1,2})\s*日(?:\s*(\d{1,2})\s*(?:[:时])\s*(\d{1,2})(?:\s*(?:[:分])\s*(\d{1,2}))?)?$",
    );
    if let Some(c) = cn_full.captures(&trimmed) {
        let y: i32 = c[1].parse().ok()?;
        let m: u32 = c[2].parse().ok()?;
        let d: u32 = c[3].parse().ok()?;
        let (hh, mm, ss) = if let (Some(h), Some(mi)) = (c.get(4), c.get(5)) {
            (
                h.as_str().parse().ok()?,
                mi.as_str().parse().ok()?,
                c.get(6).and_then(|v| v.as_str().parse().ok()).unwrap_or(0),
            )
        } else {
            extract_hms_from_text(desc_text).unwrap_or((0, 0, 0))
        };
        return fmt(y, m, d, hh, mm, ss);
    }

    static CN_MD_RE: OnceLock<Regex> = OnceLock::new();
    let cn_md = re_cached(
        &CN_MD_RE,
        r"^(\d{1,2})\s*月\s*(\d{1,2})\s*日(?:\s*(\d{1,2})\s*(?:[:时])\s*(\d{1,2})(?:\s*(?:[:分])\s*(\d{1,2}))?)?$",
    );
    if let Some(c) = cn_md.captures(&trimmed) {
        let m: u32 = c[1].parse().ok()?;
        let d: u32 = c[2].parse().ok()?;
        let (hh, mm, ss) = if let (Some(h), Some(mi)) = (c.get(3), c.get(4)) {
            (
                h.as_str().parse().ok()?,
                mi.as_str().parse().ok()?,
                c.get(5).and_then(|v| v.as_str().parse().ok()).unwrap_or(0),
            )
        } else {
            extract_hms_from_text(desc_text).unwrap_or((0, 0, 0))
        };
        return fmt(fallback_year, m, d, hh, mm, ss);
    }

    static YMD_ONLY_RE: OnceLock<Regex> = OnceLock::new();
    let ymd_only = re_cached(&YMD_ONLY_RE, r"^(\d{4})[-/.](\d{1,2})[-/.](\d{1,2})$");
    if let Some(c) = ymd_only.captures(&trimmed) {
        let y: i32 = c[1].parse().ok()?;
        let m: u32 = c[2].parse().ok()?;
        let d: u32 = c[3].parse().ok()?;
        let (hh, mm, ss) = extract_hms_from_text(desc_text).unwrap_or((0, 0, 0));
        return fmt(y, m, d, hh, mm, ss);
    }

    normalize_sheet_time(&trimmed)
}

fn extract_loco_from_text(text: &str) -> Option<String> {
    static TEXT_LOCO_RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cached(
        &TEXT_LOCO_RE,
        r"(?i)([A-Za-z]{2,4}\d{1,2}[A-Za-z]{0,2})\s*[-—–－_]+\s*(\d{2,5})([A-Za-z]?)",
    );
    re.captures(text).map(|c| {
        let candidate = format!("{}-{}{}", &c[1], &c[2], &c[3]);
        platform_client::clean_loco_code(&candidate)
    })
}

fn parse_baseline_dt(raw: &str) -> Option<NaiveDateTime> {
    let fallback_year = Local::now().format("%Y").to_string().parse().unwrap_or(2026);
    let cleaned = clean_sheet_time(raw, None, fallback_year)?;
    NaiveDateTime::parse_from_str(&cleaned, "%Y-%m-%d %H:%M:%S").ok()
}

// ===== Local Excel / CSV / Direct URL Reader =====

fn format_naive_datetime(dt: NaiveDateTime) -> String {
    if dt.hour() == 0 && dt.minute() == 0 && dt.second() == 0 {
        dt.format("%Y-%m-%d").to_string()
    } else {
        dt.format("%Y-%m-%d %H:%M:%S").to_string()
    }
}

fn format_float(v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    if v.fract() == 0.0 && v.abs() < 9e15 {
        return format!("{:.0}", v);
    }
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn format_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.trim().to_string(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => format_float(*f),
        Data::Bool(b) => {
            if *b {
                "TRUE".into()
            } else {
                "FALSE".into()
            }
        }
        Data::DateTime(dt) => dt
            .as_datetime()
            .map(format_naive_datetime)
            .unwrap_or_else(|| format_float(dt.as_f64())),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.trim().to_string(),
        Data::Error(e) => format!("{e}"),
    }
}

pub(crate) fn raw_rows_to_snapshot(
    mut raw_rows: Vec<Vec<String>>,
    sheet_name: String,
) -> SheetSnapshot {
    while raw_rows
        .last()
        .is_some_and(|r| r.iter().all(|c| c.trim().is_empty()))
    {
        raw_rows.pop();
    }
    if raw_rows.is_empty() {
        return SheetSnapshot {
            mcp_identity: None,
            headers: Vec::new(),
            rows: Vec::new(),
            header_row: 0,
            orig_row_indices: Vec::new(),
            sheet_name,
        };
    }
    let header_row = qqdocs::detect_ledger_header_row(&raw_rows);
    let headers = raw_rows.get(header_row).cloned().unwrap_or_default();
    let data_rows = raw_rows.split_off((header_row + 1).min(raw_rows.len()));
    let orig_row_indices = (0..data_rows.len()).collect();
    SheetSnapshot {
        mcp_identity: None,
        headers,
        rows: data_rows,
        header_row,
        orig_row_indices,
        sheet_name,
    }
}

fn parse_csv_bytes(bytes: &[u8], default_name: &str, force_tsv: bool) -> Result<SheetSnapshot, String> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned(),
    };
    let delim = if force_tsv || text.lines().next().is_some_and(|l| l.contains('\t')) {
        b'\t'
    } else {
        b','
    };
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delim)
        .from_reader(text.as_bytes());
    let mut raw_rows = Vec::new();
    for rec in reader.records().take(MAX_ROWS_PER_SHEET) {
        let rec = rec.map_err(|e| format!("解析 CSV/TSV 失败：{e}"))?;
        let row: Vec<String> = rec
            .iter()
            .take(MAX_COLS_PER_SHEET)
            .map(|s| s.trim().to_string())
            .collect();
        raw_rows.push(row);
    }
    Ok(raw_rows_to_snapshot(raw_rows, default_name.to_string()))
}

fn parse_excel_bytes(bytes: &[u8], preferred_sheet: &str) -> Result<SheetSnapshot, String> {
    let cursor = Cursor::new(bytes);
    let mut wb = open_workbook_auto_from_rs(cursor)
        .map_err(|e| format!("解析本地表格文件失败（支持 xlsx/xls/xlsm/xlsb/ods）：{e}"))?;
    let names = wb.sheet_names();
    if names.is_empty() {
        return Err("表格文件中不包含任何工作表".into());
    }
    let chosen_name = if !preferred_sheet.trim().is_empty() {
        names
            .iter()
            .find(|n| n.trim() == preferred_sheet.trim())
            .cloned()
            .ok_or_else(|| format!("未在工作簿中找到工作表「{}」", preferred_sheet.trim()))?
    } else {
        names[0].clone()
    };
    let range = wb
        .worksheet_range(&chosen_name)
        .map_err(|e| format!("读取工作表「{chosen_name}」失败：{e}"))?;
    let mut raw_rows = Vec::new();
    for row in range.rows().take(MAX_ROWS_PER_SHEET) {
        let vals: Vec<String> = row.iter().take(MAX_COLS_PER_SHEET).map(format_cell).collect();
        raw_rows.push(vals);
    }
    Ok(raw_rows_to_snapshot(raw_rows, chosen_name))
}

fn parse_file_bytes(bytes: &[u8], file_hint: &str, preferred_sheet: &str) -> Result<SheetSnapshot, String> {
    let lower = file_hint.to_ascii_lowercase();
    if lower.ends_with(".csv") || lower.ends_with(".tsv") || lower.ends_with(".txt") {
        let stem = Path::new(file_hint)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Sheet1");
        parse_csv_bytes(bytes, stem, lower.ends_with(".tsv"))
    } else {
        parse_excel_bytes(bytes, preferred_sheet)
    }
}

fn read_local_snapshot(target: &str, sheet_name: &str) -> Result<SheetSnapshot, String> {
    let path = Path::new(target);
    let meta = fs::metadata(path)
        .map_err(|e| format!("无法访问本地表格文件「{target}」：{e}"))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!("文件过大（超过 {} MB 上限）", MAX_FILE_BYTES / (1024 * 1024)));
    }
    let bytes = fs::read(path).map_err(|e| format!("读取本地表格文件失败：{e}"))?;
    parse_file_bytes(&bytes, target, sheet_name)
}

pub fn parse_register(path: &str) -> Result<Vec<crate::models::FaultRecord>, String> {
    register_records(path, read_local_snapshot(path, "")?)
}

pub fn parse_register_bytes(name: &str, bytes: &[u8]) -> Result<Vec<crate::models::FaultRecord>, String> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("单份登记表不能超过 32 MB".into());
    }
    register_records(name, parse_file_bytes(bytes, name, "")?)
}

fn register_records(path: &str, sheet: SheetSnapshot) -> Result<Vec<crate::models::FaultRecord>, String> {
    use crate::models::FaultRecord;
    use sha2::{Digest, Sha256};
    for required in ["机车号", "发生时间", "操作", "详情"] {
        if !sheet.headers.iter().any(|h| h.trim() == required) {
            return Err(format!("工作表「{}」缺少登记表列「{required}」", sheet.sheet_name));
        }
    }
    let file = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
    let acquired_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut records = Vec::new();
    for row in &sheet.rows {
        if row.iter().all(|s| s.trim().is_empty()) { continue; }
        let fields: std::collections::BTreeMap<_, _> = sheet.headers.iter().zip(row).map(|(k,v)| (k.trim(), v.trim())).collect();
        let get = |k: &str| fields.get(k).copied().unwrap_or("");
        let number = get("机车号");
        let model = get("机车型号");
        let code = if !model.is_empty() && !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit()) {
            format!("{model}-{number}")
        } else { number.to_owned() };
        let mut rec = FaultRecord::empty();
        rec.created_at = acquired_at.clone();
        rec.locomotive_no = platform_client::clean_loco_code(&code);
        rec.occurred_at = get("发生时间").into();
        rec.device_version = get("调防版本").into();
        rec.location = get("防控点").into();
        rec.train_no = get("车次").into();
        rec.problem_type = get("操作").into();
        rec.problem_description = get("详情").into();
        rec.source_type = "register".into();
        rec.source_name = file.to_string();
        rec.raw_excerpt = serde_json::to_string(&fields).map_err(|e| e.to_string())?;
        rec.id = format!("register-{:x}", Sha256::digest(rec.raw_excerpt.as_bytes()));
        records.push(rec);
    }
    Ok(records)
}

fn is_direct_file_url(url: &str) -> bool {
    Url::parse(url.trim()).ok().is_some_and(|u| {
        let path = u.path().to_ascii_lowercase();
        [".xlsx", ".xls", ".xlsm", ".xlsb", ".ods", ".csv", ".tsv"]
            .iter()
            .any(|ext| path.ends_with(ext))
    })
}

pub fn read_sheet_snapshot(
    app: &tauri::AppHandle,
    qqdocs_creds_path: &Path,
    url_or_path: &str,
    sheet_name: &str,
    use_tencent_mcp: bool,
    allow_reveal: bool,
) -> Result<SheetSnapshot, String> {
    let target = url_or_path.trim();
    if target.is_empty() {
        return Err("表格链接或本地文件路径不能为空".into());
    }
    let is_http = target.starts_with("http://") || target.starts_with("https://");
    if !is_http {
        return read_local_snapshot(target, sheet_name);
    }

    if use_tencent_mcp && qqdocs::is_qqdocs_sheet_url(target) {
        return crate::tencent_mcp::sheets::read(target, sheet_name);
    }

    if is_direct_file_url(target) {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;
        let resp = client
            .get(target)
            .send()
            .map_err(|e| format!("下载表格链接失败：{e}"))?;
        if !resp.status().is_success() {
            return Err(format!("下载表格链接返回状态码：{}", resp.status()));
        }
        let mut bytes = Vec::new();
        resp.take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("读取下载内容失败：{e}"))?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err("远程表格文件超过 32 MB 限制".into());
        }
        return parse_file_bytes(&bytes, target, sheet_name);
    }

    // Prefer Tencent Docs OpenAPI if configured & ready, with seamless fallback to built-in WebView
    if qqdocs::is_qqdocs_sheet_url(target) {
        if let Ok(creds) = qqdocs::Credentials::open(qqdocs_creds_path.to_path_buf()) {
            if let Ok(sheet) = qqdocs::CollectorSheet::read(&creds, target, sheet_name) {
                return Ok(raw_rows_to_snapshot(sheet.rows, sheet.sheet_title));
            }
        }
    }

    let ws = sheet_webview::read_sheet_blocking(app, target, sheet_name, allow_reveal)?;
    let mut rows = ws.rows.into_iter();
    let headers = rows.next().unwrap_or_default();
    let data_rows: Vec<_> = rows.collect();
    let orig_row_indices = (0..data_rows.len()).collect();
    Ok(SheetSnapshot {
        mcp_identity: None,
        headers,
        rows: data_rows,
        header_row: ws.header_row,
        orig_row_indices,
        sheet_name: ws.sheet_name,
    })
}

// ===== Row Filter & Header Auto-Mapping =====

fn normalize_col_key(name: &str) -> String {
    let mut s = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        if matches!(
            ch,
            ' ' | '\t' | '\n' | '\r' | '_' | '-' | '（' | '）' | '(' | ')' | ':' | '：' | '/' | '\\'
        ) {
            continue;
        }
        s.push(ch.to_ascii_lowercase());
    }
    s
}

fn strip_header_note(name: &str) -> String {
    let trimmed = name.trim();
    match trimmed.find(['(', '（']) {
        Some(pos) if pos > 0 => trimmed[..pos].trim().to_string(),
        _ => trimmed.to_string(),
    }
}

fn find_col_index(headers: &[String], name: &str) -> Option<usize> {
    let target = name.trim();
    if target.is_empty() {
        return None;
    }
    if let Some(idx) = headers.iter().position(|h| h.trim() == target) {
        return Some(idx);
    }
    let stripped = strip_header_note(target).to_ascii_lowercase();
    if let Some(idx) = headers
        .iter()
        .position(|h| strip_header_note(h).to_ascii_lowercase() == stripped)
    {
        return Some(idx);
    }
    let norm = normalize_col_key(target);
    headers
        .iter()
        .position(|h| normalize_col_key(h) == norm)
}

fn find_filter_col_index(headers: &[String], filter_col: &str) -> Option<usize> {
    let target = filter_col.trim();
    if target.is_empty() {
        return None;
    }
    find_col_index(headers, target).or_else(|| headers.iter().position(|h| h.trim().contains(target)))
}

fn match_filter_value(cell_text: &str, wanted: &[&str]) -> bool {
    let val = cell_text.trim();
    for &w in wanted {
        if val == w {
            return true;
        }
        if w == "是" {
            let low = val.to_ascii_uppercase();
            if matches!(
                low.as_str(),
                "是" | "需要" | "Y" | "YES" | "TRUE" | "1" | "✓" | "√"
            ) {
                return true;
            }
        }
        if w.chars().count() >= 2 && val.contains(w) {
            return true;
        }
    }
    false
}

fn apply_source_filter(
    snap: SheetSnapshot,
    src: &SourceTableConfig,
    filtered_only: bool,
) -> Result<SheetSnapshot, String> {
    if !filtered_only || (src.filter_col.trim().is_empty() && src.filter_value.trim().is_empty()) {
        return Ok(snap);
    }
    let wanted: Vec<_> = src
        .filter_value
        .split(['，', ',', '、', '|', ';', '；', '/'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if src.filter_col.trim().is_empty() || wanted.is_empty() {
        return Err(format!(
            "源表「{}」请同时填写筛选列和筛选值，或将两项都留空",
            src.name
        ));
    }
    let f_idx = find_filter_col_index(&snap.headers, &src.filter_col).ok_or_else(|| {
        format!(
            "源表「{}」找不到筛选列「{}」，已停止同步",
            src.name, src.filter_col
        )
    })?;
    let mut kept_rows = Vec::new();
    let mut kept_orig = Vec::new();
    for (r_idx, row) in snap.rows.into_iter().enumerate() {
        let cell = row.get(f_idx).map(String::as_str).unwrap_or("");
        if match_filter_value(cell, &wanted) {
            let orig = snap.orig_row_indices.get(r_idx).copied().unwrap_or(r_idx);
            kept_rows.push(row);
            kept_orig.push(orig);
        }
    }
    Ok(SheetSnapshot {
        mcp_identity: snap.mcp_identity,
        headers: snap.headers,
        rows: kept_rows,
        header_row: snap.header_row,
        orig_row_indices: kept_orig,
        sheet_name: snap.sheet_name,
    })
}

pub fn auto_map_headers(
    source_headers: &[String],
    target_headers: &[String],
    exclude_target: Option<&str>,
) -> Vec<FieldMapping> {
    let mut target_exact: HashMap<String, String> = HashMap::new();
    let mut target_stripped: HashMap<String, String> = HashMap::new();
    let mut target_norm: HashMap<String, String> = HashMap::new();

    for th in target_headers {
        let trimmed = th.trim();
        if trimmed.is_empty() || exclude_target.is_some_and(|ex| ex.trim() == trimmed) {
            continue;
        }
        target_exact
            .entry(trimmed.to_string())
            .or_insert_with(|| trimmed.to_string());
        let stripped = strip_header_note(trimmed);
        if !stripped.is_empty() {
            target_stripped
                .entry(stripped.to_ascii_lowercase())
                .or_insert_with(|| trimmed.to_string());
        }
        let norm = normalize_col_key(trimmed);
        if !norm.is_empty() {
            target_norm
                .entry(norm)
                .or_insert_with(|| trimmed.to_string());
        }
    }

    let mut used_targets: HashSet<String> = HashSet::new();
    let mut mappings = Vec::new();

    for sh in source_headers {
        let src = sh.trim();
        if src.is_empty() {
            continue;
        }
        let matched = target_exact
            .get(src)
            .cloned()
            .or_else(|| {
                target_stripped
                    .get(&strip_header_note(src).to_ascii_lowercase())
                    .cloned()
            })
            .or_else(|| target_norm.get(&normalize_col_key(src)).cloned());

        if let Some(tgt) = matched {
            if used_targets.insert(tgt.clone()) {
                let low = src.to_ascii_lowercase();
                let transform = if (low.contains("车号") || low.contains("机车号"))
                    && !low.contains("车次")
                {
                    "clean_loco"
                } else if (low.contains("时间") || low.contains("日期"))
                    && !low.contains("范围")
                    && !low.contains("时长")
                {
                    "clean_time"
                } else {
                    "none"
                };
                mappings.push(FieldMapping {
                    source_col: src.to_string(),
                    target_col: tgt,
                    transform: transform.to_string(),
                    default_value: String::new(),
                    protect_non_empty: None,
                });
            }
        }
    }
    mappings
}

fn apply_transform(
    mapping: &FieldMapping,
    raw_value: &str,
    desc_hint: Option<&str>,
    fallback_year: i32,
) -> String {
    match mapping.transform.as_str() {
        "constant" => mapping.default_value.clone(),
        "clean_loco" => {
            let mut cleaned = platform_client::clean_loco_code(raw_value);
            if (cleaned.is_empty() || cleaned.chars().all(|c| c.is_ascii_digit()))
                && desc_hint.is_some_and(|d| !d.is_empty())
            {
                if let Some(found) = extract_loco_from_text(desc_hint.unwrap()) {
                    cleaned = found;
                }
            }
            if cleaned.is_empty() {
                mapping.default_value.clone()
            } else {
                cleaned
            }
        }
        "clean_time" => clean_sheet_time(raw_value, desc_hint, fallback_year).unwrap_or_else(|| {
            let t = raw_value.trim();
            if t.is_empty() {
                mapping.default_value.clone()
            } else {
                t.to_string()
            }
        }),
        _ => {
            let t = raw_value.trim();
            if t.is_empty() {
                mapping.default_value.clone()
            } else {
                t.to_string()
            }
        }
    }
}

fn is_blank_cell(cell: &str) -> bool {
    !cell.chars().any(|ch| {
        !ch.is_whitespace() && !matches!(ch, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}')
    })
}

fn is_blank_source_row(
    row: &[String],
    index_col: Option<usize>,
    time_col: Option<usize>,
    desc_col: Option<usize>,
) -> bool {
    if row.is_empty() {
        return true;
    }
    let skip_col = match index_col {
        Some(c) if row.len() > 1 => Some(c),
        None if row.len() > 1 && time_col != Some(0) && desc_col != Some(0) => {
            let first = row[0].trim();
            if !first.is_empty() && first.chars().all(|ch| ch.is_ascii_digit()) {
                Some(0)
            } else {
                None
            }
        }
        _ => None,
    };
    row.iter()
        .enumerate()
        .all(|(c, cell)| Some(c) == skip_col || is_blank_cell(cell))
}

fn find_col_candidates(
    headers: &[String],
    preferred: &str,
    fallbacks: &[&str],
    loose: &[&str],
) -> Option<usize> {
    if !preferred.trim().is_empty() {
        if let Some(idx) = find_col_index(headers, preferred) {
            return Some(idx);
        }
    }
    for cand in fallbacks {
        if let Some(idx) = find_col_index(headers, cand) {
            return Some(idx);
        }
    }
    for kw in loose {
        if let Some(idx) = headers.iter().position(|h| {
            let low = h.trim().to_ascii_lowercase();
            low.contains(kw) && !low.contains("范围") && !low.contains("时长")
        }) {
            return Some(idx);
        }
    }
    None
}

fn effective_index_prefix(src: &SourceTableConfig, idx: usize, total_sources: usize) -> String {
    if !src.index_prefix.is_empty() {
        return src.index_prefix.clone();
    }
    if total_sources <= 1 {
        return String::new();
    }
    let raw = src.name.trim();
    if raw.is_empty() {
        return format!("A{}-", idx + 1);
    }
    static PAREN_RE: OnceLock<Regex> = OnceLock::new();
    let paren = re_cached(&PAREN_RE, r"[（(].*?[)）]");
    let no_paren = paren.replace_all(raw, "");
    let short: String = no_paren
        .chars()
        .filter(|c| c.is_alphanumeric() || ('\u{4e00}'..='\u{9fa5}').contains(c))
        .take(6)
        .collect();
    if short.is_empty() {
        format!("A{}-", idx + 1)
    } else {
        format!("{short}-")
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum PreviewMode {
    Full,
    Desktop,
    None,
}

#[derive(Serialize)]
pub struct SyncPlan {
    summary: Value,
    target_sheet_name: String,
    target_header_row: usize,
    new_headers: Vec<Value>,
    inserts: Vec<Value>,
    updates: Vec<Value>,
    patch_cells: Vec<Value>,
    append_rows: Vec<Value>,
    pub merged_headers: Vec<String>,
    pub merged_rows: Vec<Vec<String>>,
    #[serde(skip)]
    target_digest: [u8; 32],
}

fn snapshot_digest(sheet: &SheetSnapshot) -> Result<[u8; 32], String> {
    let mut hash = Sha256::new();
    if let Some(id) = sheet.mcp_identity {
        hash.update(id);
    }
    serde_json::to_writer(&mut hash, sheet).map_err(|e| format!("计算总表摘要失败：{e}"))?;
    Ok(hash.finalize().into())
}

impl SyncPlan {
    fn needs_write(&self) -> bool {
        // Local exports keep the merged rows but omit the online patch lists.
        !self.new_headers.is_empty()
            || self.summary["insert_count"].as_u64().unwrap_or(0) > 0
            || self.summary["update_count"].as_u64().unwrap_or(0) > 0
    }

    pub fn writes_via_tencent_mcp(&self, task: &SyncTaskConfig) -> bool {
        task.use_tencent_mcp
            && self.needs_write()
            && qqdocs::is_qqdocs_sheet_url(task.target.url.trim())
    }

    pub fn preview(&self, id: &str, applied: bool) -> Value {
        json!({
            "id": id,
            "applied": applied,
            "summary": self.summary,
            "inserts": self.inserts,
            "updates": self.updates,
        })
    }

    pub fn release_operations(&mut self) {
        self.patch_cells = Vec::new();
        self.append_rows = Vec::new();
        self.inserts = Vec::new();
        self.updates = Vec::new();
    }

    pub fn verify_target(&self, current: &SheetSnapshot) -> Result<(), String> {
        if self.target_digest != snapshot_digest(current)? {
            return Err("预览后总表 B 已变更，本次未写入，请重新预览差异".into());
        }
        Ok(())
    }
}

/// Core multi-table (A1..An -> B) UPSERT diff & merge planner.
fn compute_sync_plan(
    mut task: SyncTaskConfig,
    target_snap: SheetSnapshot,
    source_inputs: &[SourceInput],
    preview: PreviewMode,
) -> Result<SyncPlan, String> {
    if task.target.index_col.trim().is_empty() {
        task.target.index_col = "A表序号索引".into();
    }
    validate_task(&task)?;

    let baseline_dt = if task.baseline_time.trim().is_empty() {
        None
    } else {
        Some(parse_baseline_dt(&task.baseline_time).ok_or("时间基线格式无效")?)
    };

    let src_map: HashMap<String, &SheetSnapshot> = source_inputs
        .iter()
        .map(|s| (s.source_id.clone(), &s.sheet))
        .collect();

    let target_digest = snapshot_digest(&target_snap)?;
    // CLI previews expose raw write operations. Local CSV exports only need the merged rows.
    let preview_limit = match preview {
        PreviewMode::Full => usize::MAX,
        PreviewMode::Desktop => 150,
        PreviewMode::None => 0,
    };
    let keep_operations = preview == PreviewMode::Full
        || task.target.url.trim().starts_with("https://")
        || task.target.url.trim().starts_with("http://");
    let target_started_empty = target_snap.headers.iter().all(|h| h.trim().is_empty());
    let mut merged_headers: Vec<String> = if target_started_empty {
        Vec::new()
    } else {
        target_snap.headers
    };
    let mut new_headers: Vec<(usize, String)> = Vec::new();
    let index_col_name = task.target.index_col.trim().to_string();

    if target_started_empty {
        for src_cfg in &task.sources {
            if !src_cfg.enabled {
                continue;
            }
            if let Some(snap) = src_map.get(&src_cfg.id) {
                for sh in &snap.headers {
                    let trimmed = sh.trim();
                    if !trimmed.is_empty()
                        && trimmed != index_col_name
                        && find_col_index(&merged_headers, trimmed).is_none()
                    {
                        let idx = merged_headers.len();
                        merged_headers.push(trimmed.to_string());
                        new_headers.push((idx, trimmed.to_string()));
                    }
                }
            }
        }
    }

    let target_index_col = match find_col_index(&merged_headers, &index_col_name) {
        Some(idx) => idx,
        None => {
            let idx = merged_headers.len();
            merged_headers.push(index_col_name.clone());
            new_headers.push((idx, index_col_name.clone()));
            idx
        }
    };

    for src_cfg in &mut task.sources {
        if !src_cfg.enabled {
            continue;
        }
        if src_cfg.mappings.is_empty() {
            if let Some(snap) = src_map.get(&src_cfg.id) {
                src_cfg.mappings = auto_map_headers(
                    &snap.headers,
                    &merged_headers,
                    Some(&merged_headers[target_index_col]),
                );
            }
        }
    }

    for src_cfg in &task.sources {
        if !src_cfg.enabled {
            continue;
        }
        for m in &src_cfg.mappings {
            let tc = m.target_col.trim();
            if tc.is_empty() {
                continue;
            }
            if find_col_index(&merged_headers, tc).is_none() {
                let idx = merged_headers.len();
                merged_headers.push(tc.to_string());
                new_headers.push((idx, tc.to_string()));
            }
        }
    }

    let col_count = merged_headers.len();
    let mut merged_rows = target_snap.rows;
    for row in &mut merged_rows {
        row.resize(col_count, String::new());
    }

    let mut b_index: HashMap<String, usize> = HashMap::new();
    for (r_idx, row) in merged_rows.iter().enumerate() {
        let key = row.get(target_index_col).map(|s| s.trim()).unwrap_or("");
        if !key.is_empty() {
            if let Some(prev) = b_index.insert(key.to_string(), r_idx) {
                let first = target_snap.header_row + prev + 2;
                let second = target_snap.header_row + r_idx + 2;
                return Err(format!(
                    "总表 B 第 {first}、{second} 行索引「{key}」重复，请核对后重试"
                ));
            }
        }
    }

    let fallback_year = Local::now()
        .format("%Y")
        .to_string()
        .parse()
        .unwrap_or(2026);
    let data_row_offset = target_snap.header_row + 1;

    let mut seen_keys = HashMap::new();
    let mut skipped_duplicate = 0usize;
    let mut duplicate_example = None;
    let mut insert_count = 0;
    let mut update_count = 0;
    let mut inserts_preview: Vec<Value> = Vec::new();
    let mut updates_preview: Vec<Value> = Vec::new();
    let mut patch_cell_count = 0;
    let mut patch_cells: Vec<Value> = Vec::new();
    let mut append_rows: Vec<Value> = Vec::new();
    let mut skipped_baseline = 0usize;
    let mut skipped_no_key = 0usize;
    let mut unchanged_count = 0usize;
    let mut total_source_rows = 0usize;
    let mut protected_cells = 0usize;
    let mut max_synced_dt: Option<NaiveDateTime> = None;

    let active_sources: Vec<&SourceTableConfig> = task
        .sources
        .iter()
        .filter(|s| s.enabled && !s.url.trim().is_empty())
        .collect();
    let total_active = active_sources.len();

    for (src_pos, src_cfg) in active_sources.iter().enumerate() {
        let Some(snap) = src_map.get(&src_cfg.id) else {
            continue;
        };
        let prefix = effective_index_prefix(src_cfg, src_pos, total_active);
        let src_index_col = find_col_candidates(
            &snap.headers,
            &src_cfg.index_col,
            &["序号", "编号", "ID", "No", "No.", "#"],
            &[],
        );
        let src_time_col = find_col_candidates(
            &snap.headers,
            &src_cfg.time_col,
            &[
                "报活时间",
                "问题发生时间",
                "发生时间",
                "故障时间",
                "轨迹时间",
                "时间",
                "日期",
            ],
            &["时间", "日期", "time", "date"],
        );
        let src_desc_col = find_col_candidates(
            &snap.headers,
            &src_cfg.desc_col,
            &[
                "问题详细描述",
                "问题描述",
                "故障详细描述",
                "故障描述",
                "故障现象",
                "异常描述",
                "详情",
            ],
            &["描述", "现象", "详情"],
        );

        if !src_cfg.index_col.trim().is_empty()
            && find_col_index(&snap.headers, &src_cfg.index_col).is_none()
        {
            return Err(format!(
                "源表「{}」找不到指定序号列「{}」",
                src_cfg.name, src_cfg.index_col
            ));
        }
        let mut mapped_cols = HashSet::new();
        let mut resolved_mappings: Vec<(Option<usize>, usize, &FieldMapping)> = Vec::new();
        for m in &src_cfg.mappings {
            let Some(t_idx) = find_col_index(&merged_headers, &m.target_col) else {
                continue;
            };
            let s_idx = if m.transform == "constant" {
                None
            } else {
                find_col_index(&snap.headers, &m.source_col)
            };
            if m.transform != "constant" && s_idx.is_none() {
                continue;
            }
            if t_idx == target_index_col {
                return Err(format!(
                    "源表「{}」的字段映射不能覆盖总表索引列「{index_col_name}」",
                    src_cfg.name
                ));
            }
            if !mapped_cols.insert(t_idx) {
                return Err(format!(
                    "源表「{}」重复映射到总表列「{}」",
                    src_cfg.name, merged_headers[t_idx]
                ));
            }
            resolved_mappings.push((s_idx, t_idx, m));
        }

        // Resolve duplicates within this source before creating patches or advancing
        // the baseline. Restore sheet order so interleaved keys keep their final positions.
        total_source_rows += snap.rows.len();
        let mut last_rows = HashMap::new();
        let mut retained = Vec::with_capacity(snap.rows.len());
        for (idx, row) in snap.rows.iter().enumerate().rev() {
            if is_blank_source_row(row, src_index_col, src_time_col, src_desc_col) {
                skipped_no_key += 1;
                continue;
            }
            let row_no = snap.orig_row_indices.get(idx).copied().unwrap_or(idx) + 1;
            let serial = if let Some(col) = src_index_col {
                let serial = row.get(col).map(|s| s.trim()).unwrap_or("");
                if serial.is_empty() {
                    skipped_no_key += 1;
                    continue;
                }
                let source_row = snap.header_row + 1 + row_no;
                if let Some(&kept_row) = last_rows.get(serial) {
                    skipped_duplicate += 1;
                    duplicate_example.get_or_insert_with(|| {
                        json!({
                            "source_name": src_cfg.name,
                            "key": format!("{prefix}{serial}"),
                            "skipped_row": source_row,
                            "kept_row": kept_row,
                        })
                    });
                    continue;
                }
                last_rows.insert(serial, source_row);
                Some(serial)
            } else {
                None
            };
            retained.push((row_no, serial, row));
        }
        drop(last_rows);

        for (row_no, serial, s_row) in retained.into_iter().rev() {
            let desc_hint = src_desc_col.and_then(|c| s_row.get(c)).map(|s| s.as_str());

            let row_dt = src_time_col
                .and_then(|c| s_row.get(c))
                .and_then(|raw| clean_sheet_time(raw, desc_hint, fallback_year))
                .and_then(|norm| NaiveDateTime::parse_from_str(&norm, "%Y-%m-%d %H:%M:%S").ok());

            if let Some(bl) = baseline_dt {
                match row_dt {
                    Some(dt) if dt >= bl => {}
                    _ => {
                        skipped_baseline += 1;
                        continue;
                    }
                }
            }
            if let Some(dt) = row_dt {
                if max_synced_dt.is_none_or(|cur| dt > cur) {
                    max_synced_dt = Some(dt);
                }
            }

            let source_row = snap.header_row + 1 + row_no;
            let key = match serial {
                Some(serial) => format!("{prefix}{serial}"),
                None => format!("{prefix}R{row_no}"),
            };
            if let Some((prev, row)) =
                seen_keys.insert(key.clone(), (src_cfg.name.as_str(), source_row))
            {
                return Err(format!(
                    "不同源表的索引「{key}」重复：「{prev}」第 {row} 行与「{}」第 {source_row} 行，请为两张源表设置不同的索引前缀",
                    src_cfg.name
                ));
            }
            if let Some(&b_row_idx) = b_index.get(&key) {
                let patch_start = patch_cell_count;
                let mut changes: Vec<Value> = Vec::new();
                for &(s_col, t_col, mapping) in &resolved_mappings {
                    let raw_val = s_col
                        .and_then(|c| s_row.get(c))
                        .map(|s| s.as_str())
                        .unwrap_or("");
                    let next_val = apply_transform(mapping, raw_val, desc_hint, fallback_year);
                    let old_val = merged_rows[b_row_idx][t_col].trim();
                    if old_val == next_val
                        || (mapping.transform == "clean_time"
                            && !old_val.is_empty()
                            && normalize_sheet_time(old_val).as_deref() == Some(next_val.as_str()))
                    {
                        continue;
                    }
                    let protect = mapping.protect_non_empty.unwrap_or(task.protect_non_empty);
                    if protect && !old_val.is_empty() {
                        protected_cells += 1;
                        continue;
                    }
                    if update_count < preview_limit
                        && (preview == PreviewMode::Full || changes.len() < 10)
                    {
                        changes.push(json!({
                            "col_name": merged_headers[t_col],
                            "old": old_val,
                            "new": next_val,
                        }));
                    }
                    patch_cell_count += 1;
                    if keep_operations {
                        patch_cells.push(json!({
                            "row": data_row_offset + b_row_idx,
                            "col": t_col,
                            "value": next_val,
                        }));
                    }
                    merged_rows[b_row_idx][t_col] = next_val;
                }
                if patch_cell_count == patch_start {
                    unchanged_count += 1;
                } else {
                    update_count += 1;
                    if update_count > preview_limit {
                        continue;
                    }
                    updates_preview.push(json!({
                        "source_name": src_cfg.name,
                        "source_row": source_row,
                        "target_row": data_row_offset + b_row_idx + 1,
                        "key": key,
                        "changes": changes,
                    }));
                }
            } else {
                let mut new_row = vec![String::new(); col_count];
                new_row[target_index_col] = key.clone();
                let mut preview_fields = Vec::new();
                for &(s_col, t_col, mapping) in &resolved_mappings {
                    let raw_val = s_col
                        .and_then(|c| s_row.get(c))
                        .map(|s| s.as_str())
                        .unwrap_or("");
                    let next_val = apply_transform(mapping, raw_val, desc_hint, fallback_year);
                    if insert_count < preview_limit
                        && !next_val.is_empty()
                        && preview_fields.len() < 8
                    {
                        preview_fields.push(json!({
                            "col_name": merged_headers[t_col],
                            "value": next_val,
                        }));
                    }
                    new_row[t_col] = next_val;
                }
                let b_row_idx = merged_rows.len();
                let sheet_row = data_row_offset + b_row_idx;
                if keep_operations {
                    append_rows.push(json!({
                        "row": sheet_row,
                        "values": new_row,
                    }));
                }
                merged_rows.push(new_row);
                insert_count += 1;
                if insert_count > preview_limit {
                    continue;
                }
                inserts_preview.push(json!({
                    "source_name": src_cfg.name,
                    "source_row": source_row,
                    "target_row": sheet_row + 1,
                    "key": key,
                    "fields": preview_fields,
                }));
            }
        }
    }

    let max_synced_time = max_synced_dt.map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string());
    let summary = json!({
        "total_source_rows": total_source_rows,
        "insert_count": insert_count,
        "update_count": update_count,
        "patch_cell_count": patch_cell_count,
        "unchanged_count": unchanged_count,
        "skipped_baseline": skipped_baseline,
        "skipped_no_key": skipped_no_key,
        "skipped_duplicate": skipped_duplicate,
        "duplicate_example": duplicate_example,
        "protected_cells": protected_cells,
        "new_header_count": new_headers.len(),
        "max_synced_time": max_synced_time,
    });
    Ok(SyncPlan {
        summary,
        target_digest,
        target_sheet_name: target_snap.sheet_name,
        target_header_row: target_snap.header_row,
        new_headers: new_headers
            .iter()
            .map(|(col, name)| json!({"row": target_snap.header_row, "col": col, "value": name}))
            .collect(),
        inserts: inserts_preview,
        updates: updates_preview,
        patch_cells,
        append_rows,
        merged_headers,
        merged_rows,
    })
}

pub fn build_plan_from_sources<F>(
    app: &tauri::AppHandle,
    qqdocs_creds_path: &Path,
    task: &SyncTaskConfig,
    allow_reveal: bool,
    preview: PreviewMode,
    mut on_progress: F,
) -> Result<SyncPlan, String>
where
    F: FnMut(&str),
{
    let target_url = task.target.url.trim();
    if target_url.is_empty() {
        return Err("请先填写「目标总表 B」的在线链接或本地文件路径".into());
    }
    let active_sources: Vec<&SourceTableConfig> = task
        .sources
        .iter()
        .filter(|s| s.enabled && !s.url.trim().is_empty())
        .collect();
    if active_sources.is_empty() {
        return Err("请至少启用一张已填写链接或路径的源表 A".into());
    }

    let mut ids = HashSet::new();
    for src in &active_sources {
        if src.id.trim().is_empty() || !ids.insert(&src.id) {
            return Err(format!("源表「{}」缺少唯一 ID，请重新添加该源表", src.name));
        }
    }

    on_progress("正在读取目标总表 B…");
    let target_snap = read_sheet_snapshot(
        app,
        qqdocs_creds_path,
        target_url,
        &task.target.sheet_name,
        task.use_tencent_mcp,
        allow_reveal,
    )?;

    let mut source_inputs = Vec::with_capacity(active_sources.len());
    for (idx, src) in active_sources.iter().enumerate() {
        on_progress(&format!(
            "正在读取源表 ({}/{})：{}…",
            idx + 1,
            active_sources.len(),
            if src.name.trim().is_empty() {
                src.url.trim()
            } else {
                src.name.trim()
            }
        ));
        let raw_snap = read_sheet_snapshot(
            app,
            qqdocs_creds_path,
            &src.url,
            &src.sheet_name,
            task.use_tencent_mcp,
            allow_reveal,
        )?;
        let filtered_snap = apply_source_filter(raw_snap, src, task.filtered_only)?;
        source_inputs.push(SourceInput {
            source_id: src.id.clone(),
            sheet: filtered_snap,
        });
    }

    on_progress("正在自动匹配列名并计算增量差异…");
    compute_sync_plan(task.clone(), target_snap, &source_inputs, preview)
}

pub fn apply_plan_to_target<F>(
    app: &tauri::AppHandle,
    qqdocs_creds_path: &Path,
    task: &SyncTaskConfig,
    plan: &SyncPlan,
    trigger: &str,
    allow_reveal: bool,
    mut on_progress: F,
) -> Result<Value, String>
where
    F: FnMut(&str),
{
    let SyncPlan {
        new_headers,
        patch_cells,
        append_rows,
        ..
    } = plan;
    let target_url = task.target.url.trim();
    let resolved_sheet = if !task.target.sheet_name.trim().is_empty() {
        task.target.sheet_name.trim().to_string()
    } else {
        plan.target_sheet_name.trim().to_string()
    };

    let s = &plan.summary;
    let insert_count = s["insert_count"].as_u64().unwrap_or(0);
    let update_count = s["update_count"].as_u64().unwrap_or(0);
    let need_write = plan.needs_write();
    let unchanged_count = s["unchanged_count"].as_u64().unwrap_or(0);
    let skipped_baseline = s["skipped_baseline"].as_u64().unwrap_or(0);
    let protected_cells = s["protected_cells"].as_u64().unwrap_or(0);

    let mut exported_path: Option<String> = None;
    let mut method = "noop".to_string();

    if need_write {
        let is_http = target_url.starts_with("http://") || target_url.starts_with("https://");
        if plan.writes_via_tencent_mcp(task) {
            on_progress("正在通过腾讯文档 MCP 复核总表、写入差异并回读校验…");
            crate::tencent_mcp::sheets::write(
                target_url,
                &task.target.sheet_name,
                plan,
                new_headers,
                patch_cells,
                append_rows,
            )?;
            method = "tencent_docs_mcp".into();
        } else if is_http {
            let mut written_via_openapi = false;
            if qqdocs::is_qqdocs_sheet_url(target_url) {
                if let Ok(creds) = qqdocs::Credentials::open(qqdocs_creds_path.to_path_buf()) {
                    on_progress(&format!(
                        "正在通过腾讯文档 OpenAPI 写入总表 B（新增 {insert_count} 条，更新 {update_count} 条）…"
                    ));
                    if qqdocs::write_sheet_plan(
                        &creds,
                        target_url,
                        &resolved_sheet,
                        new_headers,
                        patch_cells,
                        append_rows,
                    )
                    .is_ok()
                    {
                        written_via_openapi = true;
                        method = "qqdocs_openapi".into();
                    }
                }
            }
            if !written_via_openapi {
                sheet_webview::write_sheet_plan_blocking(
                    app,
                    target_url,
                    &resolved_sheet,
                    new_headers,
                    patch_cells,
                    append_rows,
                    allow_reveal,
                    &mut on_progress,
                )?;
                method = "webview".into();
            }
        } else {
            on_progress("正在导出合并后的总表 CSV…");
            let saved = export_merged_csv(
                &plan.merged_headers,
                &plan.merged_rows,
                None,
                Some(&task.name),
            )?;
            exported_path = Some(saved);
            method = "csv_export".into();
        }
    }

    let skipped_duplicate = s["skipped_duplicate"].as_u64().unwrap_or(0);
    let mut status_label = if !need_write {
        "总表 B 已是最新，无新增或变更".to_string()
    } else if let Some(ref p) = exported_path {
        format!("已导出总表 CSV（新增 {insert_count}，更新 {update_count}）：{p}")
    } else {
        format!("已同步到总表 B（新增 {insert_count}，更新 {update_count}）")
    };

    let now_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut summary = if !need_write {
        "总表已是最新".into()
    } else {
        format!(
            "{}，新增 {insert_count}，更新 {update_count}",
            if exported_path.is_some() {
                "已导出 CSV"
            } else {
                "已完成同步"
            }
        )
    };
    if skipped_duplicate > 0 {
        let note = format!("；同表同序号只取最后一行，已跳过 {skipped_duplicate} 行");
        status_label.push_str(&note);
        summary.push_str(&note);
    }
    if !task.notify_chat.trim().is_empty() {
        on_progress("正在通过微信发送同步结果通知…");
    }
    let notification = notify_result(task, &summary);
    let log_entry = json!({
        "notification": notification,
        "time": now_str,
        "task_id": task.id,
        "task_name": task.name,
        "trigger": trigger,
        "ok": true,
        "method": method,
        "insert_count": insert_count,
        "update_count": update_count,
        "unchanged_count": unchanged_count,
        "skipped_baseline": skipped_baseline,
        "skipped_duplicate": skipped_duplicate,
        "protected_cells": protected_cells,
        "message": status_label,
    });
    let logs = append_log(log_entry)?;
    let max_synced = s["max_synced_time"].as_str();
    let tasks = mark_task_run(&task.id, &status_label, max_synced)?;

    Ok(json!({
        "ok": true,
        "written": need_write,
        "method": method,
        "exportedPath": exported_path,
        "statusLabel": status_label,
        "notification": notification,
        "summary": s,
        "tasks": tasks,
        "logs": logs,
    }))
}

fn notify_result(task: &SyncTaskConfig, summary: &str) -> Option<String> {
    let chat = task.notify_chat.trim();
    if chat.is_empty() {
        return None;
    }
    let message = format!("多表同步 · {}\n{summary}", task.name);
    Some(match crate::wechatauto::send_sync_notification(chat, &message) {
        Ok(()) => "微信通知已发送".into(),
        Err(err) => format!("微信通知未确认：{err}"),
    })
}

pub fn record_failed_sync(task: &SyncTaskConfig, trigger: &str, err: &str) {
    let now_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let status = format!("同步失败：{}", err.chars().take(120).collect::<String>());
    let notification = notify_result(task, "同步失败，请查看提取器同步日志。");
    let _ = append_log(json!({
        "notification": notification,
        "time": now_str,
        "task_id": task.id,
        "task_name": task.name,
        "trigger": trigger,
        "ok": false,
        "insert_count": 0,
        "update_count": 0,
        "unchanged_count": 0,
        "skipped_baseline": 0,
        "protected_cells": 0,
        "message": status,
    }));
    let _ = mark_task_run(&task.id, &status, None);
}

// ===== CSV Export / Mapping CSV Import & Export =====

fn sanitize_stem(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(['.', ' ', '_']);
    if trimmed.is_empty() {
        "sheet_sync".into()
    } else {
        trimmed.chars().take(48).collect()
    }
}

pub fn export_merged_csv(
    headers: &[String],
    rows: &[Vec<String>],
    custom_path: Option<&Path>,
    name_hint: Option<&str>,
) -> Result<String, String> {
    let target = if let Some(p) = custom_path {
        p.to_path_buf()
    } else {
        let dir = default_local_data_dir().join("output").join("sheet_sync");
        fs::create_dir_all(&dir).map_err(|e| format!("创建导出目录失败：{e}"))?;
        let stem = sanitize_stem(name_hint.unwrap_or("总表B合并结果"));
        dir.join(format!(
            "{}_{}.csv",
            stem,
            Local::now().format("%Y%m%d%H%M%S")
        ))
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建导出目录失败：{e}"))?;
    }
    let mut file = fs::File::create(&target).map_err(|e| format!("创建 CSV 文件失败：{e}"))?;
    file.write_all(&[0xEF, 0xBB, 0xBF])
        .map_err(|e| format!("写入 CSV BOM 失败：{e}"))?;
    {
        let mut writer = csv::Writer::from_writer(&mut file);
        if !headers.is_empty() {
            writer
                .write_record(headers)
                .map_err(|e| format!("写入表头失败：{e}"))?;
        }
        for row in rows {
            writer
                .write_record(row)
                .map_err(|e| format!("写入数据行失败：{e}"))?;
        }
        writer.flush().map_err(|e| format!("保存 CSV 失败：{e}"))?;
    }
    Ok(target.to_string_lossy().into_owned())
}

pub fn export_mappings_csv(mappings: &[FieldMapping], target: &Path) -> Result<usize, String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut file = fs::File::create(target).map_err(|e| format!("创建映射 CSV 失败：{e}"))?;
    file.write_all(&[0xEF, 0xBB, 0xBF])
        .map_err(|e| e.to_string())?;
    {
        let mut w = csv::Writer::from_writer(&mut file);
        w.write_record([
            "source_col",
            "target_col",
            "transform",
            "default_value",
            "protect_non_empty",
        ])
        .map_err(|e| e.to_string())?;
        for m in mappings {
            let protect = match m.protect_non_empty {
                Some(true) => "true",
                Some(false) => "false",
                None => "",
            };
            w.write_record([
                m.source_col.as_str(),
                m.target_col.as_str(),
                m.transform.as_str(),
                m.default_value.as_str(),
                protect,
            ])
            .map_err(|e| e.to_string())?;
        }
        w.flush().map_err(|e| e.to_string())?;
    }
    Ok(mappings.len())
}

pub fn import_mappings_csv(path: &Path) -> Result<Vec<FieldMapping>, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取映射文件失败：{e}"))?;
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned(),
    };
    let delim = if text.lines().next().is_some_and(|l| l.contains('\t')) {
        b'\t'
    } else {
        b','
    };
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delim)
        .from_reader(text.as_bytes());
    let mut mappings = Vec::new();
    for (idx, rec) in reader.records().enumerate() {
        let rec = rec.map_err(|e| format!("解析映射 CSV 失败：{e}"))?;
        let s = rec.get(0).unwrap_or("").trim();
        let t = rec.get(1).unwrap_or("").trim();
        if idx == 0
            && matches!(
                s.to_ascii_lowercase().as_str(),
                "source_col" | "源列" | "a表列" | "源字段"
            )
        {
            continue;
        }
        if t.is_empty() {
            continue;
        }
        let transform = rec.get(2).unwrap_or("none").trim();
        let default_value = rec.get(3).unwrap_or("").trim().to_string();
        let protect_non_empty = match rec.get(4).unwrap_or("").trim().to_ascii_lowercase().as_str()
        {
            "true" | "1" | "是" => Some(true),
            "false" | "0" | "否" => Some(false),
            _ => None,
        };
        mappings.push(FieldMapping {
            source_col: s.to_string(),
            target_col: t.to_string(),
            transform: if transform.is_empty() {
                "none".into()
            } else {
                transform.into()
            },
            default_value,
            protect_non_empty,
        });
    }
    Ok(mappings)
}

// ===== One-Click Import from Local his-sim-tools =====

pub fn import_from_his_sim_tools() -> Result<Value, String> {
    let dirs = platform_client::candidate_his_sim_dirs();
    if dirs.is_empty() {
        return Err("未在本机发现 his-sim-tools 数据目录。".into());
    }
    let mut tasks = load_tasks();
    let mut existing_keys: HashSet<String> = tasks
        .iter()
        .map(|t| format!("{}|{}", t.target.url.trim(), t.target.sheet_name.trim()))
        .collect();
    let mut imported_tasks = 0usize;
    let mut imported_logs = 0usize;
    let mut source_dirs = Vec::new();

    for dir in dirs {
        let mut hit = false;

        // 1) Import unified rollup task from online_sheet_ledger.json
        let ledger_path = dir.join("online_sheet_ledger.json");
        if ledger_path.is_file() {
            let val = read_json_file(&ledger_path);
            let settings = &val["ledger_sync_settings"];
            let target_url = settings["rollup_target_url"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string();
            let sources_arr = val["ledger_sources"].as_array();
            let has_sources = sources_arr.is_some_and(|a| {
                a.iter()
                    .any(|s| !s["url"].as_str().unwrap_or("").trim().is_empty())
            });
            if !target_url.is_empty() || has_sources {
                let target_sheet = settings["rollup_target_sheet"]
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let key = format!("{target_url}|{target_sheet}");
                if !target_url.is_empty() && existing_keys.insert(key) {
                    let mut sources = Vec::new();
                    if let Some(arr) = sources_arr {
                        for (idx, s) in arr.iter().enumerate() {
                            let url = s["url"].as_str().unwrap_or("").trim().to_string();
                            if url.is_empty() {
                                continue;
                            }
                            let source_kind = if url.starts_with("http://") || url.starts_with("https://") {
                                "url"
                            } else {
                                "file"
                            };
                            sources.push(SourceTableConfig {
                                id: s["id"]
                                    .as_str()
                                    .filter(|v| !v.trim().is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("his-src-{}", idx + 1)),
                                name: s["name"]
                                    .as_str()
                                    .filter(|v| !v.trim().is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("源表 {}", idx + 1)),
                                source_kind: source_kind.into(),
                                url,
                                sheet_name: s["sheet_name"].as_str().unwrap_or("").trim().to_string(),
                                index_col: s["index_col"].as_str().unwrap_or("").trim().to_string(),
                                time_col: s["time_col"].as_str().unwrap_or("").trim().to_string(),
                                desc_col: s["desc_col"].as_str().unwrap_or("").trim().to_string(),
                                index_prefix: s["index_prefix"].as_str().unwrap_or("").to_string(),
                                filter_col: s["filter_col"].as_str().unwrap_or("").trim().to_string(),
                                filter_value: s["filter_value"].as_str().unwrap_or("").trim().to_string(),
                                enabled: s["enabled"].as_bool().unwrap_or(true),
                                mappings: serde_json::from_value(s["mappings"].clone()).unwrap_or_default(),
                            });
                        }
                    }
                    let task = SyncTaskConfig {
                        use_tencent_mcp: false,
                        notify_chat: String::new(),
                        id: format!("his-rollup-{}", Local::now().timestamp_millis() + imported_tasks as i64),
                        name: "从 his-sim-tools 导入 · 多表汇总".into(),
                        baseline_time: settings["rollup_baseline_time"].as_str().unwrap_or("").trim().to_string(),
                        advance_baseline: false,
                        protect_non_empty: settings["rollup_protect_non_empty"].as_bool().unwrap_or(true),
                        filtered_only: settings["rollup_filtered_only"].as_bool().unwrap_or(false),
                        sources,
                        target: TargetTableConfig {
                            source_kind: if target_url.starts_with("http://") || target_url.starts_with("https://") {
                                "url".into()
                            } else {
                                "file".into()
                            },
                            url: target_url,
                            sheet_name: target_sheet,
                            index_col: settings["rollup_index_col"]
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("A表序号索引")
                                .to_string(),
                        },
                        schedule: ScheduleConfig {
                            enabled: settings["pull_schedule_enabled"].as_bool().unwrap_or(false)
                                && settings["rollup_with_schedule"].as_bool().unwrap_or(true),
                            daily_time: settings["pull_daily_time"]
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("08:45")
                                .to_string(),
                            last_run_date: String::new(),
                            last_run_at: settings["rollup_last_run_at"].as_str().unwrap_or("").to_string(),
                            last_status: settings["rollup_last_status"].as_str().unwrap_or("").to_string(),
                        },
                    };
                    tasks.push(task);
                    imported_tasks += 1;
                    hit = true;
                }
            }
        }

        // 2) Import legacy sheet_sync_config.json tasks
        let cfg_path = dir.join(SYNC_CONFIG_FILE);
        if cfg_path.is_file() {
            let val = read_json_file(&cfg_path);
            if let Ok(legacy_tasks) =
                serde_json::from_value::<Vec<SyncTaskConfig>>(val["tasks"].clone())
            {
                for mut lt in legacy_tasks {
                    let key = format!("{}|{}", lt.target.url.trim(), lt.target.sheet_name.trim());
                    if !lt.target.url.trim().is_empty() && existing_keys.insert(key) {
                        if lt.id.trim().is_empty() || tasks.iter().any(|t| t.id == lt.id) {
                            lt.id = format!(
                                "his-sync-{}-{}",
                                Local::now().timestamp_millis(),
                                imported_tasks + 1
                            );
                        }
                        if lt.target.index_col.trim().is_empty() {
                            lt.target.index_col = "A表序号索引".into();
                        }
                        tasks.push(lt);
                        imported_tasks += 1;
                        hit = true;
                    }
                }
            }
        }

        // 3) Import historical sync logs if local logs are empty
        if imported_logs == 0 && load_logs().is_empty() {
            let his_logs_path = dir.join(SYNC_LOGS_FILE);
            if his_logs_path.is_file() {
                let val = read_json_file(&his_logs_path);
                if let Some(arr) = val["logs"].as_array() {
                    if !arr.is_empty() {
                        let clipped: Vec<Value> = arr.iter().take(MAX_SYNC_LOGS).cloned().collect();
                        let path = logs_path();
                        if let Some(parent) = path.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        if write_json_value(&path, &json!({ "logs": clipped })).is_ok() {
                            imported_logs = clipped.len();
                            hit = true;
                        }
                    }
                }
            }
        }

        if hit {
            source_dirs.push(dir.to_string_lossy().to_string());
        }
    }

    if imported_tasks > 0 {
        save_tasks(&tasks)?;
    }

    Ok(json!({
        "importedTasks": imported_tasks,
        "importedLogs": imported_logs,
        "sourceDirs": source_dirs,
        "tasks": tasks,
        "logs": load_logs(),
    }))
}
