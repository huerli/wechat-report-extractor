use crate::models::FaultRecord;
use crate::storage::write_json_value;
use chrono::{Local, TimeZone};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use url::Url;

type Result<T> = std::result::Result<T, String>;

pub const DEFAULT_API_BASE: &str = "https://docs.qq.com";
pub const DEFAULT_REDIRECT_URI: &str = "http://127.0.0.1:18765/qqdocs/callback";
pub const DEFAULT_SCOPE: &str = "all";
const MAX_READ_CELLS_PER_CHUNK: usize = 9_000;
const MAX_READ_ROWS_PER_CHUNK: usize = 250;
const MAX_READ_TOTAL_ROWS: usize = 12_000;
const MAX_READ_COLS: usize = 80;
const MAX_WRITE_CELLS_PER_REQ: usize = 6_000;
const MAX_WRITE_REQUESTS_PER_BATCH: usize = 24;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QqDocsOpenApiConfig {
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default = "default_redirect_uri")]
    redirect_uri: String,
    #[serde(default = "default_scope")]
    scope: String,
    #[serde(default = "default_api_base")]
    api_base: String,
    #[serde(default)]
    open_id: String,
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_at: i64,
}

fn default_redirect_uri() -> String {
    DEFAULT_REDIRECT_URI.into()
}
fn default_scope() -> String {
    DEFAULT_SCOPE.into()
}
fn default_api_base() -> String {
    DEFAULT_API_BASE.into()
}

impl Default for QqDocsOpenApiConfig {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            client_secret: String::new(),
            redirect_uri: default_redirect_uri(),
            scope: default_scope(),
            api_base: default_api_base(),
            open_id: String::new(),
            access_token: String::new(),
            refresh_token: String::new(),
            expires_at: 0,
        }
    }
}

impl QqDocsOpenApiConfig {
    fn base_url(&self) -> String {
        let trimmed = self.api_base.trim().trim_end_matches('/');
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            trimmed.to_owned()
        } else {
            DEFAULT_API_BASE.to_owned()
        }
    }

    fn has_credentials(&self) -> bool {
        !self.client_id.trim().is_empty()
            && ((!self.access_token.trim().is_empty() && !self.open_id.trim().is_empty())
                || (!self.refresh_token.trim().is_empty()
                    && !self.client_secret.trim().is_empty()))
    }
}

fn mask_secret(raw: &str) -> String {
    let s = raw.trim();
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 8 {
        return "••••••••".into();
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars.iter().rev().take(4).rev().collect();
    format!("{head}••••{tail}")
}

fn format_epoch(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn load_config_relaxed(path: &Path) -> QqDocsOpenApiConfig {
    let Ok(raw) = fs::read_to_string(path) else {
        return QqDocsOpenApiConfig::default();
    };
    let Ok(data) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
        return QqDocsOpenApiConfig::default();
    };
    let mut cfg: QqDocsOpenApiConfig =
        serde_json::from_value(data.get("qqdocs_openapi").cloned().unwrap_or(data))
            .unwrap_or_default();
    if cfg.redirect_uri.trim().is_empty() {
        cfg.redirect_uri = default_redirect_uri();
    }
    if cfg.api_base.trim().is_empty() {
        cfg.api_base = default_api_base();
    }
    if cfg.scope.trim().is_empty() {
        cfg.scope = default_scope();
    }
    cfg
}

pub fn config_view(path: &Path) -> Value {
    let cfg = load_config_relaxed(path);
    let now = Local::now().timestamp();
    let token_expired = cfg.expires_at > 0 && cfg.expires_at <= now;
    json!({
        "clientId": cfg.client_id,
        "hasClientSecret": !cfg.client_secret.trim().is_empty(),
        "clientSecretMask": mask_secret(&cfg.client_secret),
        "redirectUri": cfg.redirect_uri,
        "scope": cfg.scope,
        "apiBase": cfg.api_base,
        "openId": cfg.open_id,
        "hasAccessToken": !cfg.access_token.trim().is_empty(),
        "accessTokenMask": mask_secret(&cfg.access_token),
        "hasRefreshToken": !cfg.refresh_token.trim().is_empty(),
        "refreshTokenMask": mask_secret(&cfg.refresh_token),
        "expiresAt": cfg.expires_at,
        "expiresAtText": format_epoch(cfg.expires_at),
        "tokenExpired": token_expired,
        "hasCredentials": cfg.has_credentials(),
    })
}

pub fn save_config_from_params(path: &Path, p: &Value) -> Result<Value> {
    let mut cfg = load_config_relaxed(path);
    let set_str = |dst: &mut String, key: &str, snake: &str| -> Result<()> {
        if let Some(v) = p.get(key).or_else(|| p.get(snake)).and_then(Value::as_str) {
            let trimmed = v.trim();
            if trimmed.contains(['\n', '\r']) {
                return Err(format!("配置项 {key} 不能包含换行符"));
            }
            *dst = trimmed.to_owned();
        }
        Ok(())
    };
    set_str(&mut cfg.client_id, "clientId", "client_id")?;
    set_str(&mut cfg.redirect_uri, "redirectUri", "redirect_uri")?;
    set_str(&mut cfg.scope, "scope", "scope")?;
    set_str(&mut cfg.api_base, "apiBase", "api_base")?;
    set_str(&mut cfg.open_id, "openId", "open_id")?;

    if p.get("clearTokens")
        .or_else(|| p.get("clear_tokens"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        cfg.access_token.clear();
        cfg.refresh_token.clear();
        cfg.expires_at = 0;
    } else {
        for (target, k1, k2) in [
            (&mut cfg.client_secret, "clientSecret", "client_secret"),
            (&mut cfg.access_token, "accessToken", "access_token"),
            (&mut cfg.refresh_token, "refreshToken", "refresh_token"),
        ] {
            if let Some(v) = p
                .get(k1)
                .or_else(|| p.get(k2))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if v.contains(['\n', '\r']) {
                    return Err(format!("{k1} 不能包含换行符"));
                }
                *target = v.to_owned();
                if k1 == "accessToken" && cfg.expires_at <= Local::now().timestamp() {
                    cfg.expires_at = Local::now().timestamp() + 29 * 86_400;
                }
            }
        }
    }

    if cfg.redirect_uri.trim().is_empty() {
        cfg.redirect_uri = default_redirect_uri();
    }
    if cfg.api_base.trim().is_empty() {
        cfg.api_base = default_api_base();
    }
    if cfg.scope.trim().is_empty() {
        cfg.scope = default_scope();
    }

    write_json_value(path, &serde_json::to_value(&cfg).map_err(|e| e.to_string())?)?;
    Ok(config_view(path))
}

pub fn build_authorize_url(path: &Path, state_token: &str) -> Result<(String, String)> {
    let cfg = load_config_relaxed(path);
    let cid = cfg.client_id.trim();
    if cid.is_empty() {
        return Err("请先填写腾讯文档开放平台的 Client ID。".into());
    }
    let mut url = Url::parse(&format!("{}/oauth/v2/authorize", cfg.base_url()))
        .map_err(|e| format!("无效的 API Base URL：{e}"))?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("client_id", cid);
        qp.append_pair("redirect_uri", cfg.redirect_uri.trim());
        qp.append_pair("response_type", "code");
        qp.append_pair("scope", cfg.scope.trim());
        if !state_token.trim().is_empty() {
            qp.append_pair("state", state_token.trim());
        }
    }
    Ok((url.to_string(), cfg.redirect_uri.trim().to_string()))
}

fn extract_code_from_input(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(parsed) = Url::parse(trimmed) {
        if let Some((_, code)) = parsed.query_pairs().find(|(k, _)| k == "code") {
            return code.trim().to_owned();
        }
    }
    if let Some(pos) = trimmed.find("code=") {
        let rest = &trimmed[pos + 5..];
        let end = rest.find('&').unwrap_or(rest.len());
        return rest[..end].trim().to_owned();
    }
    trimmed.to_owned()
}

pub fn exchange_code(path: &Path, raw_code: &str) -> Result<Value> {
    let code = extract_code_from_input(raw_code);
    if code.is_empty() {
        return Err("授权码（code）不能为空。".into());
    }
    let mut cfg = load_config_relaxed(path);
    if cfg.client_id.trim().is_empty() || cfg.client_secret.trim().is_empty() {
        return Err("请先保存腾讯文档开放平台的 Client ID 与 Client Secret。".into());
    }
    let mut url = Url::parse(&format!("{}/oauth/v2/token", cfg.base_url()))
        .map_err(|e| format!("无效的 Token 接口地址：{e}"))?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("client_id", cfg.client_id.trim());
        qp.append_pair("client_secret", cfg.client_secret.trim());
        qp.append_pair("redirect_uri", cfg.redirect_uri.trim());
        qp.append_pair("grant_type", "authorization_code");
        qp.append_pair("code", &code);
    }
    let resp = http_client()?
        .get(url)
        .send()
        .map_err(|e| format!("换取腾讯文档 Access Token 失败：{}", e.without_url()))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    let val = parse_token_response(status, &text)?;
    apply_token_payload(&mut cfg, &val);
    write_json_value(path, &serde_json::to_value(&cfg).map_err(|e| e.to_string())?)?;
    Ok(config_view(path))
}

pub fn refresh_token_now(path: &Path) -> Result<Value> {
    let creds = Credentials {
        path: path.to_path_buf(),
    };
    refresh_access_token(&creds)?;
    Ok(config_view(path))
}

pub struct Credentials {
    path: PathBuf,
}

impl Credentials {
    pub fn open(path: PathBuf) -> Result<Self> {
        let credentials = Self { path };
        credentials.load()?;
        Ok(credentials)
    }

    fn load(&self) -> Result<QqDocsOpenApiConfig> {
        let raw =
            fs::read_to_string(&self.path).map_err(|e| format!("无法读取腾讯文档授权配置：{e}"))?;
        let data: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|_| "腾讯文档授权文件不是有效的 JSON。")?;
        Self::validate(data)
    }

    fn validate(data: Value) -> Result<QqDocsOpenApiConfig> {
        let cfg: QqDocsOpenApiConfig =
            serde_json::from_value(data.get("qqdocs_openapi").cloned().unwrap_or(data))
                .map_err(|_| "腾讯文档授权文件字段错误。")?;
        if cfg.client_id.trim().is_empty()
            || (cfg.access_token.trim().is_empty() || cfg.open_id.trim().is_empty())
                && (cfg.refresh_token.trim().is_empty() || cfg.client_secret.trim().is_empty())
        {
            return Err(
                "缺少腾讯文档授权。请检查 Client ID、Open ID、Access Token 或可刷新的凭据。".into(),
            );
        }
        Ok(cfg)
    }

    pub fn validate_json(data: Value) -> Result<()> {
        Self::validate(data).map(|_| ())
    }

    fn save(&self, cfg: &QqDocsOpenApiConfig) -> Result<()> {
        write_json_value(
            &self.path,
            &serde_json::to_value(cfg).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("保存刷新后的腾讯文档授权失败：{e}"))
    }
}

fn http_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))
}

fn parse_token_response(status: reqwest::StatusCode, body_text: &str) -> Result<Value> {
    let val: Value = serde_json::from_str(body_text)
        .map_err(|_| format!("腾讯文档 OAuth 接口返回无效 JSON（HTTP {status}）"))?;
    if !status.is_success() {
        let msg = val["error_description"]
            .as_str()
            .or_else(|| val["msg"].as_str())
            .or_else(|| val["error"].as_str())
            .unwrap_or("OAuth 授权失败");
        return Err(format!("腾讯文档 OAuth 失败（HTTP {status}）：{msg}"));
    }
    if let Some(err) = val
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let desc = val["error_description"].as_str().unwrap_or(err);
        return Err(format!("腾讯文档 OAuth 返回错误：{desc}"));
    }
    if val["access_token"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty())
    {
        let msg = val["msg"]
            .as_str()
            .or_else(|| val["message"].as_str())
            .unwrap_or("响应缺少 access_token");
        return Err(format!("换取 Access Token 失败：{msg}"));
    }
    Ok(val)
}

fn apply_token_payload(cfg: &mut QqDocsOpenApiConfig, val: &Value) {
    if let Some(at) = val["access_token"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cfg.access_token = at.to_owned();
    }
    if let Some(rt) = val["refresh_token"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cfg.refresh_token = rt.to_owned();
    }
    if let Some(uid) = val["user_id"]
        .as_str()
        .or_else(|| val["open_id"].as_str())
        .or_else(|| val["openid"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cfg.open_id = uid.to_owned();
    }
    let expires_in = val["expires_in"].as_i64().unwrap_or(2_592_000);
    cfg.expires_at = Local::now().timestamp() + expires_in;
}

fn refresh_access_token(ctx: &Credentials) -> Result<QqDocsOpenApiConfig> {
    let cfg = ctx.load()?;
    if cfg.client_id.trim().is_empty()
        || cfg.client_secret.trim().is_empty()
        || cfg.refresh_token.trim().is_empty()
    {
        return Err("缺少 Client ID、Client Secret 或 Refresh Token，无法刷新授权。".into());
    }
    let mut url = Url::parse(&format!("{}/oauth/v2/token", DEFAULT_API_BASE))
        .map_err(|e| format!("无效的 Token 接口地址：{e}"))?;
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("client_id", cfg.client_id.trim());
        qp.append_pair("client_secret", cfg.client_secret.trim());
        qp.append_pair("grant_type", "refresh_token");
        qp.append_pair("refresh_token", cfg.refresh_token.trim());
    }
    let resp = http_client()?
        .get(url)
        .send()
        .map_err(|e| format!("刷新腾讯文档 Access Token 失败：{}", e.without_url()))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    let val = parse_token_response(status, &text)?;

    let mut next = ctx.load()?;
    apply_token_payload(&mut next, &val);
    ctx.save(&next)?;
    Ok(next)
}

fn ensure_valid_config(ctx: &Credentials) -> Result<QqDocsOpenApiConfig> {
    let cfg = ctx.load()?;
    let now = Local::now().timestamp();
    let needs_refresh = cfg.access_token.trim().is_empty()
        || cfg.open_id.trim().is_empty()
        || (cfg.expires_at > 0 && cfg.expires_at <= now + 300);
    if needs_refresh && !cfg.refresh_token.trim().is_empty() && !cfg.client_secret.trim().is_empty()
    {
        return refresh_access_token(ctx);
    }
    Ok(cfg)
}

pub fn extract_encoded_id_and_tab(raw_url: &str) -> Result<(String, Option<String>)> {
    let parsed = Url::parse(raw_url.trim()).map_err(|_| "无效的腾讯文档链接")?;
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if host != "docs.qq.com" && !host.ends_with(".docs.qq.com") {
        return Err("当前链接不是腾讯文档（docs.qq.com）链接".into());
    }
    let segs: Vec<&str> = parsed
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let encoded = match segs.as_slice() {
        ["sheet", id, ..] | ["smartsheet", id, ..] | ["doc", id, ..] => (*id).to_owned(),
        _ => return Err("未能从链接中解析出腾讯文档 ID（需包含 /sheet/ 路径）".into()),
    };
    let tab = parsed
        .query_pairs()
        .find(|(k, _)| k == "tab")
        .map(|(_, v)| v.trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok((encoded, tab))
}

pub fn is_qqdocs_sheet_url(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    (host == "docs.qq.com" || host.ends_with(".docs.qq.com"))
        && parsed.path().starts_with("/sheet/")
}

fn check_api_error(status: reqwest::StatusCode, body: &Value) -> Result<()> {
    let ret = body
        .get("ret")
        .or_else(|| body.get("code"))
        .and_then(Value::as_i64);
    if !status.is_success() || ret.is_some_and(|c| c != 0) {
        let code_str = ret
            .map(|c| c.to_string())
            .unwrap_or_else(|| status.as_u16().to_string());
        let msg = body["msg"]
            .as_str()
            .or_else(|| body["message"].as_str())
            .or_else(|| body["error_description"].as_str())
            .unwrap_or("腾讯文档 OpenAPI 请求失败");
        return Err(format!("腾讯文档 OpenAPI 错误（code={code_str}）：{msg}"));
    }
    Ok(())
}

fn is_auth_error(err: &str) -> bool {
    err.contains("401")
        || err.contains("10313")
        || err.contains("10303")
        || err.contains("token")
        || err.contains("Token")
}

fn api_request_json(
    ctx: &Credentials,
    method: reqwest::Method,
    path_and_query: &str,
    body: Option<&Value>,
) -> Result<Value> {
    let client = http_client()?;
    let mut cfg = ensure_valid_config(ctx)?;
    for attempt in 0..2 {
        let full_url = format!("{}{}", DEFAULT_API_BASE, path_and_query);
        let mut req = client
            .request(method.clone(), &full_url)
            .header("Access-Token", cfg.access_token.trim())
            .header("Client-Id", cfg.client_id.trim())
            .header("Open-Id", cfg.open_id.trim())
            .header("Accept", "application/json");
        if let Some(b) = body {
            req = req.header("Content-Type", "application/json").json(b);
        }
        let resp = req
            .send()
            .map_err(|e| format!("连接腾讯文档 OpenAPI 失败：{}", e.without_url()))?;
        let status = resp.status();
        let text = resp.text().unwrap_or_default();
        let val: Value = serde_json::from_str(&text)
            .map_err(|_| format!("腾讯文档 OpenAPI 返回非 JSON（HTTP {status}）"))?;
        match check_api_error(status, &val) {
            Ok(()) => return Ok(val),
            Err(err) => {
                if attempt == 0
                    && is_auth_error(&err)
                    && !cfg.refresh_token.trim().is_empty()
                    && !cfg.client_secret.trim().is_empty()
                {
                    if let Ok(refreshed) = refresh_access_token(ctx) {
                        cfg = refreshed;
                        continue;
                    }
                }
                return Err(err);
            }
        }
    }
    Err("腾讯文档 OpenAPI 请求失败".into())
}

fn resolve_file_id(ctx: &Credentials, encoded_id: &str) -> Result<String> {
    if encoded_id.contains('$') {
        return Ok(encoded_id.to_owned());
    }
    let path = format!(
        "/openapi/drive/v2/util/converter?type=2&value={}",
        url::form_urlencoded::byte_serialize(encoded_id.as_bytes()).collect::<String>()
    );
    match api_request_json(ctx, reqwest::Method::GET, &path, None) {
        Ok(val) => {
            if let Some(fid) = val
                .pointer("/data/fileID")
                .or_else(|| val.pointer("/data/fileId"))
                .or_else(|| val.pointer("/data/file_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Ok(fid.to_owned());
            }
            Ok(encoded_id.to_owned())
        }
        Err(_) => Ok(encoded_id.to_owned()),
    }
}

#[derive(Debug, Clone)]
struct SheetMeta {
    id: String,
    title: String,
    row_count: usize,
    col_count: usize,
}

fn fetch_workbook_meta(ctx: &Credentials, file_id: &str) -> Result<(String, Vec<SheetMeta>)> {
    let fid_enc: String = url::form_urlencoded::byte_serialize(file_id.as_bytes()).collect();
    let v3_path = format!("/openapi/spreadsheet/v3/files/{fid_enc}");
    let val = match api_request_json(ctx, reqwest::Method::GET, &v3_path, None) {
        Ok(v) => v,
        Err(v3_err) => {
            let v2_path = format!("/openapi/sheetbook/v2/{fid_enc}/sheets-info");
            api_request_json(ctx, reqwest::Method::GET, &v2_path, None).map_err(|_| v3_err)?
        }
    };

    let data = val.get("data").unwrap_or(&val);
    let title = data["title"]
        .as_str()
        .or_else(|| data["fileName"].as_str())
        .or_else(|| data.pointer("/properties/title").and_then(Value::as_str))
        .unwrap_or("腾讯文档在线表格")
        .trim()
        .to_owned();

    let raw_sheets = data["sheets"]
        .as_array()
        .or_else(|| data["sheetsInfo"].as_array())
        .or_else(|| data.as_array())
        .ok_or("腾讯文档 OpenAPI 未返回有效的工作表列表（sheets）")?;

    let mut out = Vec::new();
    for (idx, item) in raw_sheets.iter().enumerate() {
        let props = item.get("properties").unwrap_or(item);
        let grid = props.get("gridProperties").unwrap_or(props);
        let id = props["sheetId"]
            .as_str()
            .or_else(|| props["sheetID"].as_str())
            .or_else(|| props["id"].as_str())
            .unwrap_or("")
            .trim()
            .to_owned();
        if id.is_empty() {
            continue;
        }
        let name = props["title"]
            .as_str()
            .or_else(|| props["name"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("工作表 {}", idx + 1));
        let row_count = grid["rowCount"]
            .as_u64()
            .or_else(|| grid["maxRow"].as_u64())
            .unwrap_or(0) as usize;
        let col_count = grid["columnCount"]
            .as_u64()
            .or_else(|| grid["colCount"].as_u64())
            .or_else(|| grid["maxCol"].as_u64())
            .unwrap_or(0) as usize;
        out.push(SheetMeta {
            id,
            title: name,
            row_count,
            col_count,
        });
    }
    if out.is_empty() {
        return Err(
            "腾讯文档未返回任何可读的工作表（请确认文件为在线表格且应用已开通 scope.sheet 权限）"
                .into(),
        );
    }
    Ok((title, out))
}

pub fn col_index_to_letters(mut col: usize) -> String {
    let mut out = String::new();
    loop {
        let rem = col % 26;
        out.insert(0, (b'A' + rem as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out
}

fn extract_cell_string(cell: &Value) -> String {
    if let Some(s) = cell.as_str() {
        return s.to_owned();
    }
    if let Some(n) = cell.as_i64() {
        return n.to_string();
    }
    if let Some(f) = cell.as_f64() {
        return if f.fract() == 0.0 {
            format!("{:.0}", f)
        } else {
            f.to_string()
        };
    }
    if let Some(b) = cell.as_bool() {
        return if b { "TRUE" } else { "FALSE" }.into();
    }
    if let Some(fmt) = cell["formattedValue"].as_str() {
        return fmt.to_owned();
    }
    let cv = cell.get("cellValue").unwrap_or(cell);
    if let Some(runs) = cv["r"].as_array() {
        return runs.iter().filter_map(|run| run["t"].as_str()).collect();
    }
    if let Some(t) = cv["text"].as_str() {
        return t.to_owned();
    }
    if let Some(link_text) = cv.pointer("/link/text").and_then(Value::as_str) {
        return link_text.to_owned();
    }
    if let Some(link_url) = cv.pointer("/link/url").and_then(Value::as_str) {
        return link_url.to_owned();
    }
    if let Some(n) = cv["number"].as_f64() {
        return if n.fract() == 0.0 {
            format!("{:.0}", n)
        } else {
            n.to_string()
        };
    }
    if let Some(n) = cv["number"].as_str() {
        return n.to_owned();
    }
    if let Some(b) = cv["bool"].as_bool() {
        return if b { "TRUE" } else { "FALSE" }.into();
    }
    String::new()
}

fn parse_grid_rows(resp: &Value, expected_cols: usize) -> Vec<Vec<String>> {
    let data = resp.get("data").unwrap_or(resp);
    let grid = data.get("gridData").unwrap_or(data);

    if let Some(rows) = grid["rows"]
        .as_array()
        .or_else(|| grid["rowData"].as_array())
    {
        let mut out = Vec::with_capacity(rows.len());
        for row_obj in rows {
            let vals = row_obj["values"].as_array();
            let mut row_cells: Vec<String> = vals
                .map(|arr| arr.iter().map(extract_cell_string).collect())
                .unwrap_or_default();
            if row_cells.len() < expected_cols {
                row_cells.resize(expected_cols, String::new());
            }
            out.push(row_cells);
        }
        return out;
    }

    if let Some(rows) = data["values"].as_array() {
        let mut out = Vec::with_capacity(rows.len());
        for row_val in rows {
            let mut row_cells: Vec<String> = row_val
                .as_array()
                .map(|arr| arr.iter().map(extract_cell_string).collect())
                .unwrap_or_default();
            if row_cells.len() < expected_cols {
                row_cells.resize(expected_cols, String::new());
            }
            out.push(row_cells);
        }
        return out;
    }

    Vec::new()
}

fn fetch_sheet_rows(
    ctx: &Credentials,
    file_id: &str,
    sheet: &SheetMeta,
) -> Result<(Vec<Vec<String>>, bool)> {
    let cols = sheet.col_count.clamp(1, MAX_READ_COLS);
    let max_rows = sheet.row_count.clamp(1, MAX_READ_TOTAL_ROWS);
    let rows_per_chunk = (MAX_READ_CELLS_PER_CHUNK / cols).clamp(20, MAX_READ_ROWS_PER_CHUNK);
    let end_col_letter = col_index_to_letters(cols - 1);
    let fid_enc: String = url::form_urlencoded::byte_serialize(file_id.as_bytes()).collect();
    let sid_enc: String = url::form_urlencoded::byte_serialize(sheet.id.as_bytes()).collect();

    let mut all_rows: Vec<Vec<String>> = Vec::new();
    let mut start_row_1 = 1usize;

    while start_row_1 <= max_rows {
        let end_row_1 = (start_row_1 + rows_per_chunk - 1).min(max_rows);
        let range = format!("A{start_row_1}:{end_col_letter}{end_row_1}");
        let v3_path = format!("/openapi/spreadsheet/v3/files/{fid_enc}/{sid_enc}/{range}");
        let resp = api_request_json(ctx, reqwest::Method::GET, &v3_path, None)?;
        let mut chunk = parse_grid_rows(&resp, cols);
        let data = resp.get("data").unwrap_or(&resp);
        let grid = data.get("gridData").unwrap_or(data);
        if !grid["rows"].is_array() && !grid["rowData"].is_array() && !data["values"].is_array() {
            return Err("在线表未返回可用于安全追加的行数据。".into());
        }
        let offset = if chunk.is_empty() {
            0
        } else {
            grid["startRow"]
                .as_u64()
                .map_or(Some(0), |row| (row as usize).checked_sub(start_row_1 - 1))
                .ok_or("在线表返回的起始行超出请求范围。")?
        };
        let requested = end_row_1 - start_row_1 + 1;
        if offset > requested || chunk.len() > requested - offset {
            return Err("在线表返回的行数超出请求范围。".into());
        }
        all_rows.resize_with(all_rows.len() + offset, || vec![String::new(); cols]);
        all_rows.append(&mut chunk);
        all_rows.resize_with(end_row_1, || vec![String::new(); cols]);
        start_row_1 = end_row_1 + 1;
    }

    while all_rows
        .last()
        .is_some_and(|r| r.iter().all(|c| c.trim().is_empty()))
    {
        all_rows.pop();
    }
    let truncated = sheet.row_count > MAX_READ_TOTAL_ROWS;
    Ok((all_rows, truncated))
}

fn make_v3_cell(text: &str) -> Value {
    json!({
        "cellValue": {
            "text": text
        }
    })
}

fn send_write_blocks_v3(
    ctx: &Credentials,
    file_id: &str,
    sheet_id: &str,
    blocks: &[(usize, usize, Vec<Vec<String>>)],
) -> Result<()> {
    let fid_enc: String = url::form_urlencoded::byte_serialize(file_id.as_bytes()).collect();
    let v3_path = format!("/openapi/spreadsheet/v3/files/{fid_enc}");
    for chunk in blocks.chunks(MAX_WRITE_REQUESTS_PER_BATCH) {
        let requests: Vec<Value> = chunk
            .iter()
            .map(|(start_row, start_col, rows)| {
                let row_objs: Vec<Value> = rows
                    .iter()
                    .map(|r| {
                        let vals: Vec<Value> = r.iter().map(|s| make_v3_cell(s)).collect();
                        json!({ "values": vals })
                    })
                    .collect();
                json!({
                    "updateRangeRequest": {
                        "sheetId": sheet_id,
                        "gridData": {
                            "startRow": *start_row,
                            "startColumn": *start_col,
                            "rows": row_objs,
                        }
                    }
                })
            })
            .collect();
        api_request_json(
            ctx,
            reqwest::Method::POST,
            &v3_path,
            Some(&json!({ "requests": requests })),
        )?;
    }
    Ok(())
}

fn send_write_blocks_v2(
    ctx: &Credentials,
    file_id: &str,
    sheet_id: &str,
    blocks: &[(usize, usize, Vec<Vec<String>>)],
) -> Result<()> {
    let fid_enc: String = url::form_urlencoded::byte_serialize(file_id.as_bytes()).collect();
    for (start_row, start_col, rows) in blocks {
        if rows.is_empty() {
            continue;
        }
        let col_len = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let a1 = format!(
            "{}!{}{}:{}{}",
            sheet_id,
            col_index_to_letters(*start_col),
            start_row + 1,
            col_index_to_letters(start_col + col_len - 1),
            start_row + rows.len()
        );
        let a1_enc: String = url::form_urlencoded::byte_serialize(a1.as_bytes()).collect();
        let v2_path = format!("/openapi/sheetbook/v2/{fid_enc}/values/{a1_enc}");
        api_request_json(
            ctx,
            reqwest::Method::PUT,
            &v2_path,
            Some(&json!({ "values": rows })),
        )?;
    }
    Ok(())
}

pub struct CollectorSheet {
    file_id: String,
    sheet_id: String,
    pub sheet_title: String,
    row_limit: usize,
    pub rows: Vec<Vec<String>>,
}

impl CollectorSheet {
    pub fn read(ctx: &Credentials, url: &str, tab: &str) -> Result<Self> {
        if !is_qqdocs_sheet_url(url) {
            return Err("目标必须是腾讯文档在线表格链接（https://docs.qq.com/sheet/...）。".into());
        }
        let (encoded_id, url_tab) = extract_encoded_id_and_tab(url)?;
        let file_id = resolve_file_id(ctx, &encoded_id)?;
        let (_, sheets) = fetch_workbook_meta(ctx, &file_id)?;
        let tab = tab.trim();
        let sheet = if !tab.is_empty() {
            sheets
                .iter()
                .find(|sheet| sheet.id == tab || sheet.title == tab)
                .ok_or_else(|| format!("未找到指定的腾讯文档工作表「{tab}」。"))?
        } else if let Some(ref ut) = url_tab {
            sheets
                .iter()
                .find(|sheet| sheet.id.eq_ignore_ascii_case(ut) || sheet.title == *ut)
                .ok_or("未找到可用的腾讯文档工作表。")?
        } else {
            sheets.first().ok_or("未找到可用的腾讯文档工作表。")?
        };
        if sheet.row_count == 0 || sheet.col_count == 0 {
            return Err("目标工作表未返回有效的行列范围，无法完整查重。".into());
        }
        if sheet.row_count > MAX_READ_TOTAL_ROWS || sheet.col_count > MAX_READ_COLS {
            return Err("目标工作表超过完整查重可读取的范围，请使用专用采集子表。".into());
        }
        let (rows, _) = fetch_sheet_rows(ctx, &file_id, sheet)?;
        Ok(Self {
            file_id,
            sheet_id: sheet.id.clone(),
            sheet_title: sheet.title.clone(),
            row_limit: sheet.row_count,
            rows,
        })
    }

    pub fn identity(&self) -> (&str, &str) {
        (&self.file_id, &self.sheet_id)
    }

    pub fn append_and_verify(
        &self,
        ctx: &Credentials,
        rows: &[Vec<String>],
        id_col: usize,
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let start = self.rows.len();
        if start + rows.len() > self.row_limit {
            return Err("腾讯文档工作表可用行数不足，请扩展该子表后重试。".into());
        }
        let width = rows[0].len().max(1);
        let chunk_size = (MAX_WRITE_CELLS_PER_REQ / width).clamp(1, 100);
        let blocks: Vec<_> = rows
            .chunks(chunk_size)
            .enumerate()
            .map(|(index, group)| (start + index * chunk_size, 0, group.to_vec()))
            .collect();

        if let Err(v3_err) = send_write_blocks_v3(ctx, &self.file_id, &self.sheet_id, &blocks) {
            send_write_blocks_v2(ctx, &self.file_id, &self.sheet_id, &blocks)
                .map_err(|v2_err| format!("在线表写入失败（V3：{v3_err}；V2：{v2_err}）"))?;
        }
        let file_id: String =
            url::form_urlencoded::byte_serialize(self.file_id.as_bytes()).collect();
        let sheet_id: String =
            url::form_urlencoded::byte_serialize(self.sheet_id.as_bytes()).collect();
        let col = col_index_to_letters(id_col);
        for (index, chunk) in rows.chunks(MAX_READ_ROWS_PER_CHUNK).enumerate() {
            let first = start + index * MAX_READ_ROWS_PER_CHUNK + 1;
            let last = first + chunk.len() - 1;
            let path = format!(
                "/openapi/spreadsheet/v3/files/{file_id}/{sheet_id}/{col}{first}:{col}{last}"
            );
            let response = api_request_json(ctx, reqwest::Method::GET, &path, None)?;
            let actual = parse_grid_rows(&response, 1);
            if actual.len() != chunk.len()
                || !actual
                    .iter()
                    .zip(chunk)
                    .all(|(read, written)| read.first() == written.get(id_col))
            {
                return Err("写入后回读采集记录 ID 不一致，采集进度尚未推进。".into());
            }
        }
        Ok(())
    }

    pub fn append_rows_raw_at(
        &self,
        ctx: &Credentials,
        start: usize,
        rows: &[Vec<String>],
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        if start + rows.len() > self.row_limit {
            return Err("腾讯文档工作表可用行数不足，请扩展该子表后重试。".into());
        }
        let width = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let chunk_size = (MAX_WRITE_CELLS_PER_REQ / width).clamp(1, 100);
        let blocks: Vec<_> = rows
            .chunks(chunk_size)
            .enumerate()
            .map(|(index, group)| (start + index * chunk_size, 0, group.to_vec()))
            .collect();

        if let Err(v3_err) = send_write_blocks_v3(ctx, &self.file_id, &self.sheet_id, &blocks) {
            send_write_blocks_v2(ctx, &self.file_id, &self.sheet_id, &blocks)
                .map_err(|v2_err| format!("在线表写入失败（V3：{v3_err}；V2：{v2_err}）"))?;
        }
        Ok(())
    }
}

pub struct ResolvedLedgerColumns {
    pub id_col: Option<usize>,
    pub seq_col: Option<usize>,
    pub combined_vehicle: Option<usize>,
    pub fields: [Option<usize>; 10],
    pub width: usize,
}

pub fn detect_ledger_header_row(rows: &[Vec<String>]) -> usize {
    let keywords = [
        "采集记录ID",
        "序号",
        "机车号",
        "车号",
        "设备版本",
        "车次",
        "时间",
        "地点",
        "站场",
        "问题描述",
        "问题详细描述",
        "故障描述",
        "问题类型",
        "原因分析",
        "责任人",
        "处理情况",
    ];
    let mut best_idx = 0usize;
    let mut best_score = 0usize;
    for (idx, row) in rows.iter().take(6).enumerate() {
        let score = row
            .iter()
            .filter(|c| {
                let t = c.trim();
                !t.is_empty() && keywords.iter().any(|k| t.contains(k))
            })
            .count();
        if score > best_score {
            best_score = score;
            best_idx = idx;
        }
    }
    best_idx
}

/// Flexible header column resolver aligned with his-sim-tools (exact match first, then fuzzy contains).
pub fn resolve_ledger_columns(headers: &[String]) -> Result<ResolvedLedgerColumns> {
    let mut used: HashSet<usize> = HashSet::new();

    let norm = |raw: &str| -> String {
        raw.replace(['\r', '\n', '\t', '\u{00a0}'], " ")
            .trim()
            .split(['（', '('])
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    };

    let mut pick = |exact: &[&str], fuzzy: &[&str], exclude: &[&str]| -> Option<usize> {
        for name in exact {
            let target = name.to_ascii_lowercase();
            if let Some((idx, _)) = headers
                .iter()
                .enumerate()
                .find(|(i, h)| !used.contains(i) && norm(h) == target)
            {
                used.insert(idx);
                return Some(idx);
            }
        }
        for key in fuzzy {
            let k = key.to_ascii_lowercase();
            if let Some((idx, _)) = headers.iter().enumerate().find(|(i, h)| {
                if used.contains(i) {
                    return false;
                }
                let low = norm(h);
                !low.is_empty()
                    && low.contains(&k)
                    && !exclude.iter().any(|ex| low.contains(&ex.to_ascii_lowercase()))
            }) {
                used.insert(idx);
                return Some(idx);
            }
        }
        None
    };

    let id_col = pick(&["采集记录ID"], &["采集记录id"], &[]);
    let seq_col = pick(&["序号", "编号", "ID", "No", "No.", "#"], &[], &[]);
    let combined_vehicle = pick(
        &["车号+车次", "车号/车次", "机车号/车次"],
        &["车号+车次", "车号/车次", "机车号/车次"],
        &[],
    );
    let fields = [
        pick(
            &["机车号", "车号", "机车编号", "车型车号", "loco", "loco_number"],
            &["机车号", "机车编号", "车号"],
            &["车次", "型号"],
        ),
        pick(
            &["设备版本", "设备类型", "调防版本", "车载版本", "软件版本", "版本号", "版本"],
            &["设备版本", "车载版本", "软件版本", "版本"],
            &["问题"],
        ),
        pick(&["车次", "车次号", "train_no"], &["车次"], &[]),
        pick(
            &[
                "问题发生时间",
                "故障发生时间",
                "故障时间",
                "发生时间",
                "报活时间",
                "时间",
            ],
            &["发生时间", "报活时间", "故障时间", "时间", "日期"],
            &["范围", "时长", "修复", "处理时间", "闭环"],
        ),
        pick(
            &["地点", "站场", "站场名称", "车站", "位置", "区段", "发生地点"],
            &["地点", "站场", "车站", "位置", "区段"],
            &[],
        ),
        pick(
            &[
                "问题详细描述",
                "问题描述",
                "故障详细描述",
                "故障描述",
                "故障现象",
                "报活内容",
                "故障详情",
                "问题详情",
            ],
            &["详细描述", "问题描述", "故障描述", "现象", "报活内容", "详情"],
            &["时间", "日期", "类型"],
        ),
        pick(
            &["问题类型", "故障类型", "问题分类", "故障分类"],
            &["问题类型", "故障类型", "问题分类", "故障分类", "类型"],
            &["设备", "机车", "动作"],
        ),
        pick(
            &[
                "厂家原因分析及处理意见",
                "原因分析及处理意见",
                "厂家原因分析",
                "原因分析",
                "处理意见",
                "分析及处理",
                "分析",
            ],
            &["厂家原因", "原因分析", "处理意见", "分析"],
            &[],
        ),
        pick(
            &["责任人", "厂家责任人", "负责人", "处理人", "分析人", "跟进人"],
            &["责任人", "负责人", "处理人", "分析人"],
            &[],
        ),
        pick(
            &["处理情况", "处理状态", "整改状态", "闭环状态", "处理进展", "状态"],
            &["处理情况", "处理状态", "进展", "状态"],
            &["信号", "定位", "连接", "通信", "显示", "运行", "设备"],
        ),
    ];

    if fields.iter().all(Option::is_none) && combined_vehicle.is_none() {
        return Err(
            "目标工作表未匹配到任何报活台账列（如机车号、问题发生时间、问题详细描述等）。".into(),
        );
    }

    let width = fields
        .iter()
        .flatten()
        .copied()
        .chain(combined_vehicle)
        .chain(id_col)
        .chain(seq_col)
        .max()
        .unwrap_or(0)
        + 1;

    Ok(ResolvedLedgerColumns {
        id_col,
        seq_col,
        combined_vehicle,
        fields,
        width,
    })
}

pub(crate) struct LedgerPlan {
    pub start: usize,
    pub appends: Vec<Vec<String>>,
    pub patches: Vec<Value>,
    updated: usize,
    skipped: usize,
}

impl LedgerPlan {
    pub fn result(&self, sheet: &str, method: &str, dry: bool, inputs: usize) -> Value {
        let appended = self.appends.len();
        let verb = if dry { "预计" } else { "已" };
        json!({
            "sheetName": sheet, "method": method, "inputCount": inputs, "dryRun": dry,
            "wouldAppend": appended, "wouldUpdate": self.updated, "deduplicated": self.skipped,
            "written": if dry { 0 } else { appended + self.updated },
            "message": format!("「{sheet}」{verb}新增 {appended} 条，更新 {} 条，相同记录跳过 {} 条。", self.updated, self.skipped)
        })
    }
}

fn ledger_key(cols: &ResolvedLedgerColumns, row: &[String]) -> Option<Vec<String>> {
    let cell = |col: Option<usize>| row.get(col?).map(|s| s.trim()).filter(|s| !s.is_empty());
    if cols.id_col.is_some() {
        return Some(vec![cell(cols.id_col)?.to_owned()]);
    }
    let vehicle = cell(cols.fields[0].or(cols.combined_vehicle))?
        .replace(' ', "")
        .to_ascii_uppercase();
    let (loco, rest) = vehicle.split_at(vehicle.find('/').unwrap_or(vehicle.len()));
    let vehicle = crate::platform_client::loco_match_key(loco) + rest;
    let time = cell(cols.fields[3])?;
    let time = crate::sheet_sync::normalize_sheet_time(time).unwrap_or_else(|| time.to_owned());
    let description = cell(cols.fields[5])?.replace("\r\n", "\n");
    Some(vec![
        vehicle,
        time,
        description,
        cell(cols.fields[4]).unwrap_or("").to_owned(),
        cell(cols.fields[2]).unwrap_or("").to_ascii_uppercase(),
    ])
}

pub(crate) fn plan_ledger(
    rows_from_header: &[Vec<String>],
    header_row: usize,
    records: &[FaultRecord],
) -> Result<LedgerPlan> {
    let cols = resolve_ledger_columns(rows_from_header.first().ok_or("目标工作表缺少表头")?)?;
    let ResolvedLedgerColumns {
        id_col,
        seq_col,
        combined_vehicle,
        fields,
        width,
    } = cols;
    let last_content_offset: usize = rows_from_header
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
        rows_from_header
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

    let mut plan = LedgerPlan {
        start: header_row + last_content_offset + 1,
        appends: Vec::new(),
        patches: Vec::new(),
        updated: 0,
        skipped: 0,
    };
    use crate::sheet_check::Incident;
    let mut incidents = Vec::new();
    let mut existing = std::collections::HashMap::new();
    for (offset, row) in rows_from_header.iter().enumerate().skip(1) {
        incidents.push(Incident::row(&cols, row));
        if let Some(key) = ledger_key(&cols, row) {
            existing
                .entry(key)
                .and_modify(|index| *index = None)
                .or_insert(Some(offset));
        }
    }
    let mut seen = HashSet::new();
    for rec in records {
        let rec_id = format!("wre-{}", rec.id.trim());
        let values = rec.to_tencent_cells();
        let mut row = vec![String::new(); width];
        if let Some(ic) = id_col {
            row[ic] = rec_id;
        }
        if let Some(sc) = seq_col {
            row[sc] = next_seq.to_string();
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
        let key = ledger_key(&cols, &row).ok_or_else(|| format!("无法识别报活记录 {}：请填写机车号、发生时间和问题描述，或为目标表添加采集记录ID列。", rec.id))?;
        if !seen.insert(key.clone()) {
            plan.skipped += 1;
            continue;
        }
        if let Some(offset) = existing.get(&key) {
            let offset = offset.ok_or_else(|| {
                format!(
                    "{} {} 在目标表已存在多行，请核对重复行后重试。",
                    rec.locomotive_no, rec.occurred_at
                )
            })?;
            if id_col.is_some() && incidents[offset - 1] != Incident::row(&cols, &row) {
                return Err(format!("原表第 {} 行采集记录 ID 与报活内容冲突，已停止写入。", header_row + offset + 1));
            }
            let before = plan.patches.len();
            for col in fields[6..].iter().flatten().copied() {
                if !row[col].is_empty() && rows_from_header[offset].get(col) != Some(&row[col])
                {
                    plan.patches.push(
                        json!({"row": header_row + offset, "col": col, "value": row[col]}),
                    );
                }
            }
            if plan.patches.len() == before {
                plan.skipped += 1;
            } else {
                plan.updated += 1;
            }
            continue;
        }
        let incident = Incident::row(&cols, &row);
        if incidents.iter().any(|prior| incident.candidate(prior)) {
            return Err("原表或同批中存在相似报活，已停止追加。请用 sheet-check 核对原表行号。".into());
        }
        incidents.push(incident);
        next_seq += 1;
        plan.appends.push(row);
    }
    Ok(plan)
}

/// Append FaultRecord items directly into a Tencent Docs spreadsheet (for GUI & CLI `push`).
/// Supports both sheets with `采集记录ID` (dedup + verified write) and regular ledger sheets
/// (fuzzy auto-matched headers + auto-increment `序号` + skipping trailing pre-numbered blank rows).
pub fn append_fault_records(
    ctx: &Credentials,
    url: &str,
    tab: &str,
    records: &[FaultRecord],
    dry_run: bool,
) -> Result<Value> {
    if records.is_empty() {
        return Err("没有可写入在线表格的报活记录。".into());
    }
    let sheet = CollectorSheet::read(ctx, url, tab)?;
    if sheet.rows.is_empty() {
        return Err("目标工作表缺少表头，请先填写报活台账表头。".into());
    }
    let header_row = detect_ledger_header_row(&sheet.rows);
    let rows_from_header = &sheet.rows[header_row..];
    let headers = rows_from_header
        .first()
        .ok_or("目标工作表缺少表头，请先填写报活台账表头。")?;

    let plan = plan_ledger(rows_from_header, header_row, records)?;
    if !dry_run {
        if !plan.patches.is_empty() {
            write_sheet_plan(ctx, url, &sheet.sheet_id, &[], &plan.patches, &[])?;
        }
        if !plan.appends.is_empty() {
            let id_col = resolve_ledger_columns(headers)?.id_col;
            if let Some(ic) = id_col.filter(|_| plan.start == sheet.rows.len()) {
                sheet.append_and_verify(ctx, &plan.appends, ic)?;
            } else {
                sheet.append_rows_raw_at(ctx, plan.start, &plan.appends)?;
            }
        }
    }
    Ok(plan.result(&sheet.sheet_title, "qqdocs_openapi", dry_run, records.len()))
}

/// Write a multi-sheet sync plan (new headers, cell-level patches, and appended rows) via Tencent Docs OpenAPI.
pub fn write_sheet_plan(
    ctx: &Credentials,
    url: &str,
    tab: &str,
    new_headers: &[Value],
    patch_cells: &[Value],
    append_rows: &[Value],
) -> Result<Value> {
    if !is_qqdocs_sheet_url(url) {
        return Err("仅腾讯文档链接支持 OpenAPI 写入。".into());
    }
    let (encoded_id, url_tab) = extract_encoded_id_and_tab(url)?;
    let file_id = resolve_file_id(ctx, &encoded_id)?;
    let (_, sheets) = fetch_workbook_meta(ctx, &file_id)?;
    let tab = tab.trim();
    let sheet = if !tab.is_empty() {
        sheets
            .iter()
            .find(|s| s.id == tab || s.title == tab)
            .ok_or_else(|| format!("未找到指定的腾讯文档工作表「{tab}」。"))?
    } else if let Some(ref ut) = url_tab {
        sheets
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(ut) || s.title == *ut)
            .ok_or("未找到可用的腾讯文档工作表。")?
    } else {
        sheets.first().ok_or("未找到可用的腾讯文档工作表。")?
    };

    let mut blocks: Vec<(usize, usize, Vec<Vec<String>>)> = Vec::new();
    for item in new_headers.iter().chain(patch_cells.iter()) {
        if let (Some(r), Some(c)) = (item["row"].as_u64(), item["col"].as_u64()) {
            let val = item["value"].as_str().unwrap_or("").to_string();
            blocks.push((r as usize, c as usize, vec![vec![val]]));
        }
    }

    let mut parsed_appends: Vec<(usize, Vec<String>)> = Vec::new();
    for item in append_rows {
        if let Some(r) = item["row"].as_u64() {
            let vals: Vec<String> = item["values"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(|v| v.as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default();
            if !vals.is_empty() {
                parsed_appends.push((r as usize, vals));
            }
        }
    }
    parsed_appends.sort_by_key(|(r, _)| *r);
    let mut i = 0;
    while i < parsed_appends.len() {
        let start_row = parsed_appends[i].0;
        let width = parsed_appends[i].1.len().max(1);
        let max_rows = (MAX_WRITE_CELLS_PER_REQ / width).clamp(1, 100);
        let mut group = vec![parsed_appends[i].1.clone()];
        let mut cur_row = start_row;
        i += 1;
        while i < parsed_appends.len()
            && parsed_appends[i].0 == cur_row + 1
            && group.len() < max_rows
        {
            cur_row = parsed_appends[i].0;
            group.push(parsed_appends[i].1.clone());
            i += 1;
        }
        blocks.push((start_row, 0, group));
    }

    if blocks.is_empty() {
        return Ok(json!({ "written": true, "verified": true, "noop": true }));
    }
    if let Err(v3_err) = send_write_blocks_v3(ctx, &file_id, &sheet.id, &blocks) {
        send_write_blocks_v2(ctx, &file_id, &sheet.id, &blocks)
            .map_err(|v2_err| format!("在线表写入失败（V3：{v3_err}；V2：{v2_err}）"))?;
    }
    Ok(json!({
        "written": true,
        "verified": true,
        "method": "qqdocs_openapi",
        "sheetName": sheet.title,
    }))
}
