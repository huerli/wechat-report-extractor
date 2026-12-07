use crate::models::{AppSettings, FaultRecord};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Storage {
    records_path: PathBuf,
    settings_path: PathBuf,
}

impl Storage {
    pub fn new(data_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&data_dir);
        Self {
            records_path: data_dir.join("records.json"),
            settings_path: data_dir.join("settings.json"),
        }
    }

    pub fn load_records(&self) -> Vec<FaultRecord> {
        read_json(&self.records_path).unwrap_or_default()
    }

    pub fn save_records(&self, records: &[FaultRecord]) -> Result<(), String> {
        write_json_atomic(&self.records_path, records)
    }

    pub fn load_settings(&self) -> AppSettings {
        read_json(&self.settings_path).unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), String> {
        write_json_atomic(&self.settings_path, settings)
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json_atomic<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败：{e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(value).map_err(|e| format!("序列化失败：{e}"))?;
    fs::write(&tmp, body).map_err(|e| format!("写入临时文件失败：{e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("保存数据文件失败：{e}"))?;
    Ok(())
}
