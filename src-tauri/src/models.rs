use chrono::Local;
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
            max_slice_height: 1600,
            slice_overlap: 180,
            temperature: 0.1,
            extra_prompt: String::new(),
            timeout_secs: 90,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TencentDocsConfig {
    pub doc_url: String,
    pub include_header_on_copy: bool,
    pub prepend_empty_seq_col: bool,
    pub auto_mark_synced_on_copy: bool,
    pub webhook_enabled: bool,
    pub webhook_url: String,
    pub webhook_token: String,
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
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleConfig {
    pub default_device_version: String,
    pub default_owner: String,
    pub default_handling_status: String,
    pub custom_locomotive_regex: String,
    #[serde(default)]
    pub target_chat_name: String,
}

impl Default for RuleConfig {
    fn default() -> Self {
        Self {
            default_device_version: String::new(),
            default_owner: String::new(),
            default_handling_status: "待处理".into(),
            custom_locomotive_regex: String::new(),
            target_chat_name: String::new(),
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInput {
    pub name: String,
    pub data_url: String,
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
pub struct WindowEntry {
    pub id: u64,
    pub title: String,
    pub app_name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_wechat: bool,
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
