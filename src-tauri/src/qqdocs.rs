use crate::models::FaultRecord;
use crate::storage::write_json_value;
use chrono::Local;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashSet, fs, path::PathBuf, time::Duration};
use url::Url;

type Result<T> = std::result::Result<T, String>;

const DEFAULT_API_BASE: &str = "https://docs.qq.com";
const MAX_READ_CELLS_PER_CHUNK: usize = 9_000;
const MAX_READ_ROWS_PER_CHUNK: usize = 250;
const MAX_READ_TOTAL_ROWS: usize = 12_000;
const MAX_READ_COLS: usize = 80;
const MAX_WRITE_CELLS_PER_REQ: usize = 6_000;
const MAX_WRITE_REQUESTS_PER_BATCH: usize = 24;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QqDocsOpenApiConfig {
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default)]
    open_id: String,
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_at: i64,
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
            .unwrap_or(1000) as usize;
        let col_count = grid["columnCount"]
            .as_u64()
            .or_else(|| grid["colCount"].as_u64())
            .or_else(|| grid["maxCol"].as_u64())
            .unwrap_or(30) as usize;
        out.push(SheetMeta {
            id,
            title: name,
            row_count: row_count.max(1),
            col_count: col_count.max(1),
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
                .or_else(|| sheets.first())
                .ok_or("未找到可用的腾讯文档工作表。")?
        } else {
            sheets.first().ok_or("未找到可用的腾讯文档工作表。")?
        };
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

    pub fn append_rows_raw(&self, ctx: &Credentials, rows: &[Vec<String>]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let start = self.rows.len();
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

/// Append FaultRecord items directly into a Tencent Docs spreadsheet (for GUI & CLI `push`).
/// Supports both sheets with `采集记录ID` (dedup + verified write) and regular ledger sheets
/// (auto-matched headers + auto-increment `序号`).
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
    let headers = sheet
        .rows
        .first()
        .ok_or("目标工作表第一行缺少表头，请先填写报活台账表头。")?;

    let col_match = |names: &[&str]| -> Option<usize> {
        for name in names {
            if let Some((idx, _)) = headers.iter().enumerate().find(|(_, v)| {
                v.trim().split(['（', '(']).next().unwrap_or("").trim() == *name
            }) {
                return Some(idx);
            }
        }
        None
    };

    let id_col = col_match(&["采集记录ID"]);
    let seq_col = col_match(&["序号", "编号", "ID", "No", "No.", "#"]);
    let combined_vehicle = col_match(&["车号+车次", "车号/车次", "机车号/车次"]);
    let fields = [
        col_match(&["机车号", "车号", "机车编号"]),
        col_match(&["设备版本", "设备类型", "版本号"]),
        col_match(&["车次"]),
        col_match(&["问题发生时间", "故障时间", "发生时间", "报活时间", "时间"]),
        col_match(&["地点", "位置", "站场"]),
        col_match(&["问题详细描述", "问题描述", "故障描述", "故障详情"]),
        col_match(&["问题类型", "故障类型"]),
        col_match(&["厂家原因分析及处理意见", "原因分析及处理意见", "原因分析", "分析"]),
        col_match(&["责任人", "负责人"]),
        col_match(&["处理情况", "处理状态", "状态"]),
    ];

    if fields.iter().all(Option::is_none) && combined_vehicle.is_none() {
        return Err("目标工作表未匹配到任何报活台账列（如机车号、问题发生时间、问题详细描述等）。".into());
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

    let mut next_seq: i64 = if let Some(sc) = seq_col {
        sheet
            .rows
            .iter()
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
        if let Some(ic) = id_col {
            sheet.append_and_verify(ctx, &rows_to_append, ic)?;
        } else {
            sheet.append_rows_raw(ctx, &rows_to_append)?;
        }
        written = pending;
    }

    Ok(json!({
        "sheetName": sheet.sheet_title,
        "inputCount": records.len(),
        "deduplicated": deduplicated,
        "wouldAppend": pending,
        "written": written,
        "dryRun": dry_run,
        "message": if dry_run {
            format!("试运行完成：目标表「{}」预计新增 {} 条，去重 {} 条。", sheet.sheet_title, pending, deduplicated)
        } else {
            format!("已成功写入「{}」{} 条记录（去重 {} 条）。", sheet.sheet_title, written, deduplicated)
        }
    }))
}
