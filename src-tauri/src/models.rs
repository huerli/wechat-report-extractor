use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use uuid::Uuid;

pub const TENCENT_HEADERS: [&str; 10] = [
    "机车号",
    "设备版本",
    "车次",
    "问题发生时间（格式：2025-12-30 10:30:20）",
    "地点",
    "问题详细描述",
    "问题类型",
    "厂家原因分析及处理意见",
    "责任人",
    "处理情况",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaultRecord {
    pub id: String,
    pub locomotive_no: String,
    pub device_version: String,
    pub train_no: String,
    pub occurred_at: String,
    pub location: String,
    pub problem_description: String,
    pub problem_type: String,
    pub vendor_analysis: String,
    pub owner: String,
    pub handling_status: String,
    #[serde(default)]
    pub source_type: String,
    #[serde(default)]
    pub source_name: String,
    #[serde(default)]
    pub raw_excerpt: String,
    #[serde(default)]
    pub synced: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnosis: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loco_verification: Option<serde_json::Value>,
}

impl FaultRecord {
    pub fn empty() -> Self {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        Self {
            id: Uuid::new_v4().to_string(),
            locomotive_no: String::new(),
            device_version: String::new(),
            train_no: String::new(),
            occurred_at: now.clone(),
            location: String::new(),
            problem_description: String::new(),
            problem_type: String::new(),
            vendor_analysis: String::new(),
            owner: String::new(),
            handling_status: String::new(),
            source_type: "manual".into(),
            source_name: "手动新增".into(),
            raw_excerpt: String::new(),
            synced: false,
            created_at: now,
            diagnosis: None,
            loco_verification: None,
        }
    }

    pub fn to_tencent_cells(&self) -> [String; 10] {
        [
            self.locomotive_no.trim().to_string(),
            self.device_version.trim().to_string(),
            self.train_no.trim().to_string(),
            self.occurred_at.trim().to_string(),
            self.location.trim().to_string(),
            self.problem_description.trim().to_string(),
            self.problem_type.trim().to_string(),
            self.vendor_analysis.trim().to_string(),
            self.owner.trim().to_string(),
            self.handling_status.trim().to_string(),
        ]
    }
}

fn parse_record_time(raw: &str) -> Option<NaiveDateTime> {
    let time = raw.trim();
    if time.is_empty() {
        return None;
    }
    for format in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(time, format) {
            return Some(dt);
        }
    }
    for format in ["%Y-%m-%d", "%Y/%m/%d"] {
        if let Ok(date) = NaiveDate::parse_from_str(time, format) {
            return date.and_hms_opt(0, 0, 0);
        }
    }
    DateTime::parse_from_rfc3339(time)
        .ok()
        .map(|dt| dt.with_timezone(&Local).naive_local())
}

pub fn sort_records_by_acquired_then_occurred(records: &mut [FaultRecord]) {
    records.sort_by_cached_key(|record| {
        (
            Reverse(parse_record_time(&record.created_at)),
            Reverse(parse_record_time(&record.occurred_at)),
        )
    });
}

fn default_provider() -> String {
    "openai_api".into()
}

fn default_codex_bin() -> String {
    "codex".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConfig {
    #[serde(default = "default_provider")]
    pub provider: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    #[serde(default = "default_codex_bin")]
    pub codex_bin: String,
    #[serde(default)]
    pub codex_model: String,
    #[serde(default)]
    pub agy_bin: String,
    #[serde(default)]
    pub agy_model: String,
    pub max_slice_height: u32,
    pub slice_overlap: u32,
    pub temperature: f32,
    pub extra_prompt: String,
    pub timeout_secs: u64,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: default_provider(),
            base_url: "https://api.openai.com/v1".into(),
            api_key: String::new(),
            model: "gpt-4.1-mini".into(),
            codex_bin: default_codex_bin(),
            codex_model: String::new(),
            agy_bin: String::new(),
            agy_model: String::new(),
            max_slice_height: 1600,
            slice_overlap: 180,
            temperature: 0.1,
            extra_prompt: String::new(),
            timeout_secs: 90,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OnlineSheetTarget {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub sheet_name: String,
    #[serde(default)]
    pub endpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServiceEndpoint {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub preset: bool,
}

impl ServiceEndpoint {
    pub fn has_credentials(&self) -> bool {
        !self.user.trim().is_empty() && !self.password.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TencentDocsConfig {
    #[serde(default)]
    pub doc_url: String,
    #[serde(default)]
    pub include_header_on_copy: bool,
    #[serde(default)]
    pub prepend_empty_seq_col: bool,
    #[serde(default = "default_true")]
    pub auto_mark_synced_on_copy: bool,
    #[serde(default)]
    pub webhook_enabled: bool,
    #[serde(default)]
    pub webhook_url: String,
    #[serde(default)]
    pub webhook_token: String,
    #[serde(default)]
    pub target_online_url: String,
    #[serde(default)]
    pub target_online_sheet: String,
    #[serde(default)]
    pub online_targets: Vec<OnlineSheetTarget>,
}

fn default_true() -> bool {
    true
}

impl Default for TencentDocsConfig {
    fn default() -> Self {
        Self {
            doc_url: String::new(),
            include_header_on_copy: false,
            prepend_empty_seq_col: false,
            auto_mark_synced_on_copy: true,
            webhook_enabled: false,
            webhook_url: String::new(),
            webhook_token: String::new(),
            target_online_url: String::new(),
            target_online_sheet: String::new(),
            online_targets: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleConfig {
    #[serde(default)]
    pub default_device_version: String,
    #[serde(default)]
    pub default_owner: String,
    #[serde(default = "default_handling_status")]
    pub default_handling_status: String,
    #[serde(default)]
    pub custom_locomotive_regex: String,
    #[serde(default)]
    pub target_chat_name: String,
    #[serde(default)]
    pub target_sender_ids: String,
    #[serde(default = "default_true")]
    pub auto_verify_after_extract: bool,
}

fn default_handling_status() -> String {
    "待处理".into()
}

impl Default for RuleConfig {
    fn default() -> Self {
        Self {
            default_device_version: String::new(),
            default_owner: String::new(),
            default_handling_status: default_handling_status(),
            custom_locomotive_regex: String::new(),
            target_chat_name: String::new(),
            target_sender_ids: String::new(),
            auto_verify_after_extract: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub ai: AiConfig,
    #[serde(default)]
    pub tencent_docs: TencentDocsConfig,
    #[serde(default)]
    pub rules: RuleConfig,
    #[serde(default)]
    pub endpoints: Vec<ServiceEndpoint>,
    #[serde(default)]
    pub active_endpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInput {
    pub name: String,
    pub data_url: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WechatAiItem {
    Text { text: String },
    Image { image: ImageInput },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInspectResult {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub slice_count: usize,
    pub hash: String,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexStatus {
    pub installed: bool,
    pub version: String,
    pub logged_in: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractionResult {
    pub records: Vec<FaultRecord>,
    pub raw_model_output: String,
    pub slice_count: usize,
    pub mode: String,
    pub warnings: Vec<String>,
}
