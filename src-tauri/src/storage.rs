use crate::models::{AppSettings, FaultRecord};
use serde_json::Value;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const APP_IDENTIFIER: &str = "dev.toolbox.wechat-report-extractor";
pub const LEGACY_COLLECTOR_DIR_NAME: &str = "wechat-report-collector";

pub struct Storage {
    records_path: PathBuf,
    settings_path: PathBuf,
}

impl Storage {
    pub fn new(data_dir: PathBuf, legacy_dirs: &[PathBuf]) -> Self {
        let _ = fs::create_dir_all(&data_dir);
        let records_path = data_dir.join("records.json");
        let settings_path = data_dir.join("settings.json");
        migrate_if_missing(&records_path, "records.json", legacy_dirs);
        migrate_if_missing(&settings_path, "settings.json", legacy_dirs);
        Self {
            records_path,
            settings_path,
        }
    }

    pub fn open_default(override_dir: Option<&Path>) -> Self {
        match override_dir {
            Some(dir) => Self::new(dir.to_path_buf(), &[]),
            None => {
                let data_dir = default_data_dir();
                let legacy = default_legacy_dirs(&data_dir);
                Self::new(data_dir, &legacy)
            }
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

pub fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(base) = env::var_os("APPDATA") {
            return PathBuf::from(base).join(APP_IDENTIFIER);
        }
        if let Some(base) = env::var_os("LOCALAPPDATA") {
            return PathBuf::from(base).join(APP_IDENTIFIER);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_IDENTIFIER);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = env::var_os("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join(APP_IDENTIFIER);
            }
        }
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join(APP_IDENTIFIER);
        }
    }
    env::temp_dir().join("wechat-report-extractor")
}

pub fn default_local_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(base) = env::var_os("LOCALAPPDATA") {
            return PathBuf::from(base).join(APP_IDENTIFIER);
        }
    }
    default_data_dir()
}

pub fn default_collector_config_path() -> PathBuf {
    let preferred = default_local_data_dir().join("collector.local.json");
    if preferred.is_file() {
        return preferred;
    }
    // Compatibility: if user previously configured standalone wechat-report-collector, migrate on read
    #[cfg(windows)]
    if let Some(base) = env::var_os("LOCALAPPDATA") {
        let legacy = PathBuf::from(base)
            .join(LEGACY_COLLECTOR_DIR_NAME)
            .join("collector.local.json");
        if legacy.is_file() {
            if let Some(parent) = preferred.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::copy(&legacy, &preferred);
            let legacy_cred = legacy.with_file_name("tencent-docs.local.json");
            let new_cred = preferred.with_file_name("tencent-docs.local.json");
            if legacy_cred.is_file() && !new_cred.is_file() {
                let _ = fs::copy(&legacy_cred, &new_cred);
            }
        }
    }
    preferred
}

pub fn default_credentials_path() -> PathBuf {
    default_local_data_dir().join("tencent-docs.local.json")
}

pub fn default_legacy_dirs(primary: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Some(base) = env::var_os("APPDATA") {
            let b = PathBuf::from(base);
            // Migrating back from his-sim-tools integrated mode
            dirs.push(b.join("his-sim-tools").join("wechat_reports"));
            dirs.push(b.join("com.huerli.his-sim-tools").join("wechat_reports"));
            dirs.push(b.join(APP_IDENTIFIER));
        }
        if let Some(base) = env::var_os("LOCALAPPDATA") {
            let b = PathBuf::from(base);
            dirs.push(b.join("his-sim-tools").join("wechat_reports"));
            dirs.push(b.join(APP_IDENTIFIER));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = env::var_os("HOME") {
            let h = PathBuf::from(home);
            dirs.push(h.join(".local/share/his-sim-tools/wechat_reports"));
            dirs.push(h.join(".config/his-sim-tools/wechat_reports"));
        }
    }
    dirs.retain(|d| d != primary);
    dirs
}

fn migrate_if_missing(target: &Path, filename: &str, legacy_dirs: &[PathBuf]) {
    if target.is_file() {
        return;
    }
    for dir in legacy_dirs {
        let candidate = dir.join(filename);
        if candidate.is_file() {
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if fs::copy(&candidate, target).is_ok() {
                return;
            }
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

pub fn write_json_atomic<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    let parent = path.parent().ok_or("缺少文件目录。")?;
    fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败：{e}"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("创建临时文件失败：{e}"))?;
    serde_json::to_writer_pretty(&mut file, value).map_err(|e| format!("序列化失败：{e}"))?;
    file.write_all(b"\n")
        .map_err(|e| format!("写入文件失败：{e}"))?;
    file.as_file()
        .sync_all()
        .map_err(|e| format!("同步文件失败：{e}"))?;
    file.persist(path)
        .map_err(|e| format!("保存数据文件失败：{e}"))?;
    Ok(())
}

pub fn write_json_value(path: &Path, data: &Value) -> Result<(), String> {
    write_json_atomic(path, data)
}
