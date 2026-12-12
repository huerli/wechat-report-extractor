//! Resolve saved GUI defaults for interactive and headless report operations.
use crate::{
    models::{AppSettings, ServiceEndpoint},
    storage::{default_collector_config_path, default_credentials_path},
};
use serde_json::{json, Value};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub fn collector_path(dir: Option<&Path>) -> PathBuf {
    dir.map(|p| p.join("collector.local.json"))
        .unwrap_or_else(default_collector_config_path)
}

pub fn load_json_obj(path: &Path) -> Result<Value, String> {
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

pub fn credentials_path(path: &Path, cfg: &Value) -> Result<PathBuf, String> {
    if let Some(rel) = cfg["credentialsPath"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        return Ok(path.parent().ok_or("无法定位配置目录")?.join(rel));
    }
    if let Some(root) = cfg["dataRoot"].as_str().filter(|s| !s.trim().is_empty()) {
        return Ok(PathBuf::from(root).join("tencent-docs.local.json"));
    }
    if cfg.as_object().is_some_and(|o| o.is_empty())
        || path
            .file_name()
            .is_some_and(|n| n == "collector.local.json")
    {
        return Ok(path.with_file_name("tencent-docs.local.json"));
    }
    Ok(default_credentials_path())
}

pub fn text<'a>(cfg: &'a Value, key: &str) -> &'a str {
    cfg[key].as_str().unwrap_or_default().trim()
}

pub fn wechat_defaults<'a>(settings: &'a AppSettings, cfg: &'a Value) -> (&'a str, &'a str) {
    let chat = settings.rules.target_chat_name.trim();
    let sender = settings.rules.target_sender_ids.trim();
    if chat.is_empty() {
        (
            text(cfg, "chat"),
            if sender.is_empty() {
                text(cfg, "sender")
            } else {
                sender
            },
        )
    } else {
        (chat, sender)
    }
}

pub fn endpoint<'a>(settings: &'a AppSettings, name: &str) -> Result<&'a ServiceEndpoint, String> {
    let mut matches = settings
        .endpoints
        .iter()
        .filter(|ep| ep.name == name || ep.label == name);
    let ep = matches
        .next()
        .ok_or_else(|| format!("未找到服务节点「{name}」"))?;
    if matches.next().is_some() {
        return Err("服务节点名称重复，请使用唯一标识。".into());
    }
    Ok(ep)
}

pub fn active_endpoint(settings: &AppSettings) -> &str {
    let active = settings.active_endpoint.trim();
    if !active.is_empty() && settings.endpoints.iter().any(|ep| ep.name == active) {
        active
    } else {
        "__auto__"
    }
}

pub fn sheet(
    settings: &AppSettings,
    cfg: &Value,
    url: Option<&str>,
    tab: Option<&str>,
    target: Option<&str>,
) -> Result<(String, String), String> {
    let docs = &settings.tencent_docs;
    let url = url.map(str::trim).filter(|v| !v.is_empty());
    let tab = tab.map(str::trim).filter(|v| !v.is_empty());
    if let Some(key) = target {
        if url.is_some() || key.trim().is_empty() {
            return Err("请指定在线表标识或链接中的一项。".into());
        }
        let mut matches = docs
            .online_targets
            .iter()
            .filter(|t| t.id == key || t.name == key);
        let t = matches.next().ok_or("未找到指定的在线表。")?;
        if matches.next().is_some() {
            return Err("有多个同名在线表，请使用唯一标识。".into());
        }
        return Ok((
            t.url.trim().into(),
            tab.unwrap_or(t.sheet_name.trim()).into(),
        ));
    }
    let saved = docs.target_online_url.trim();
    let col = text(cfg, "sheetUrl");
    let (default_url, default_tab) = if !saved.is_empty() {
        (saved, docs.target_online_sheet.trim())
    } else if !col.is_empty() {
        (col, text(cfg, "sheetName"))
    } else if !docs.doc_url.trim().is_empty() {
        (docs.doc_url.trim(), "")
    } else if let Some(first) = docs
        .online_targets
        .iter()
        .find(|t| !t.url.trim().is_empty())
    {
        (first.url.trim(), first.sheet_name.trim())
    } else {
        ("", "")
    };
    let url = url.unwrap_or(default_url);
    let tab = tab.unwrap_or_else(|| {
        if url == default_url && !default_tab.is_empty() {
            default_tab
        } else if url == col && !col.is_empty() && !text(cfg, "sheetName").is_empty() {
            text(cfg, "sheetName")
        } else {
            docs.online_targets
                .iter()
                .find(|t| t.url.trim() == url)
                .map(|t| t.sheet_name.trim())
                .unwrap_or_default()
        }
    });
    Ok((url.into(), tab.into()))
}
