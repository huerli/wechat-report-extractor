use reqwest::{
    blocking::{Client, Response},
    header::{HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE},
    redirect::Policy,
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read},
    time::Duration,
};

const LIMIT: u64 = 32 * 1024 * 1024;
const SESSION: &str = "mcp-session-id";
const PROTOCOL: &str = "mcp-protocol-version";
const INVALID: &str = "腾讯文档 MCP 返回了无法识别的数据，已停止操作";
const UNREACHABLE: &str = "无法连接腾讯文档，请检查网络";
const TIMEOUT: &str = "腾讯文档请求超时";
const UNAVAILABLE: &str = "腾讯文档服务暂时不可用，请稍后再试";
const INTERRUPTED: &str = "腾讯文档响应中断";
const TOO_LARGE: &str = "腾讯文档响应超过大小限制";
pub const LOGIN: &str = "请在「多表同步 → 腾讯文档连接」中完成腾讯文档授权";
pub const SHEET_INFO: &str = "sheet.get_sheet_info";
pub const CELL_DATA: &str = "sheet.get_cell_data";
pub const SET_RANGE: &str = "sheet.set_range_value";
pub const NO_READ: &str =
    "当前服务未列出兼容的普通表格读取工具。请在「管理连接」验证连接，或为该任务选择「自动（OpenAPI / 网页）」";

// Match the spelling advertised by this server. A client may expose the
// namespace as part of a name or as a separate service. Never infer a write
// method from descriptions, suffix matches or the position in the catalog.
#[derive(Default)]
pub struct Catalog {
    names: Vec<String>,
}

impl Catalog {
    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn resolve(&self, canonical: &str) -> Option<&str> {
        let names = || self.names.iter().map(String::as_str);
        if let Some(name) = names().find(|&s| s == canonical) {
            return Some(name);
        }
        let compact = |name: &str| name.replace(['.', '_', '-'], "").to_ascii_lowercase();
        let full = compact(canonical);
        let short = canonical.split_once('.').map(|(_, name)| compact(name));
        for key in std::iter::once(full).chain(short) {
            let mut matches = names().filter(|name| compact(name) == key);
            if let Some(one) = matches.next() {
                return matches.next().is_none().then_some(one);
            }
        }
        None
    }

    pub fn readable(&self) -> bool {
        self.resolve(SHEET_INFO).is_some() && self.resolve(CELL_DATA).is_some()
    }

    pub fn sheet_names(&self) -> Vec<&str> {
        self.names.iter().take(128).map(String::as_str).collect()
    }
}

#[derive(Clone, Copy)]
pub enum Service {
    Docs,
    Sheet,
    Doc,
    Slide,
    Form,
}

impl Service {
    // Never accept a server URL from a task, remote document, or model.
    fn url(self) -> &'static str {
        match self {
            Self::Docs => "https://docs.qq.com/openapi/mcp",
            Self::Sheet => "https://docs.qq.com/api/v6/sheet/mcp",
            Self::Doc => "https://docs.qq.com/api/v6/doc/mcp",
            Self::Slide => "https://docs.qq.com/api/v6/slide/mcp",
            Self::Form => "https://docs.qq.com/api/v6/form/mcp",
        }
    }
}

pub fn client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(55))
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| "无法建立腾讯文档连接".to_owned())
}

pub fn error(code: i64) -> String {
    match code {
        401 | 400006 => format!("腾讯文档授权无效或已过期。{LOGIN}"),
        403 | 400007 => "腾讯文档权限不足，请核对授权账号、文档访问权限和服务权益".into(),
        429 => "腾讯文档访问过于频繁，请稍后再试".into(),
        502..=504 => UNAVAILABLE.into(),
        11510 => "尚未完成授权，请先在腾讯文档官网确认，再点「我已授权」".into(),
        -32601 => "当前腾讯文档服务不支持此工具".into(),
        -32602 | 11607 => "腾讯文档参数无效，请核对文档链接、子表和范围".into(),
        0 => INVALID.into(),
        _ => format!("腾讯文档请求失败（代码 {code}），请核对文档权限和参数"),
    }
}

pub fn code(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .unwrap_or_default()
}

fn network(err: reqwest::Error) -> String {
    if err.is_timeout() {
        TIMEOUT.into()
    } else {
        UNREACHABLE.into()
    }
}

pub fn transient(message: &str) -> bool {
    matches!(message, UNREACHABLE | TIMEOUT | UNAVAILABLE | INTERRUPTED)
}

fn payload(mut v: Value, id: u64) -> Result<Value, String> {
    if let Some(e) = v.get("error").filter(|v| !v.is_null()) {
        return Err(error(code(&e["code"])));
    }
    if v["id"].as_u64() != Some(id) || !v["result"].is_object() {
        return Err(error(code(&v["ret"])));
    }
    Ok(v["result"].take())
}

fn read_reply(response: Response, id: u64) -> Result<Value, String> {
    let sse = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|s| s.to_str().ok())
        .is_some_and(|s| s.starts_with("text/event-stream"));
    let mut input = BufReader::new(response.take(LIMIT + 1));
    let read_err = |err: std::io::Error| match err.kind() {
        std::io::ErrorKind::InvalidData => INVALID,
        std::io::ErrorKind::TimedOut => TIMEOUT,
        _ => INTERRUPTED,
    };
    if !sse {
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes).map_err(read_err)?;
        if bytes.len() as u64 > LIMIT {
            return Err(TOO_LARGE.into());
        }
        let reply = serde_json::from_slice(&bytes).map_err(|err| {
            if err.is_eof() {
                INTERRUPTED
            } else {
                INVALID
            }
        })?;
        return payload(reply, id);
    }
    // A stream can remain open after our reply. Ignore keepalives and notifications.
    let mut event = String::new();
    let mut line = String::new();
    let mut total = 0;
    loop {
        line.clear();
        let n = input.read_line(&mut line).map_err(read_err)?;
        total += n as u64;
        if total > LIMIT {
            return Err(TOO_LARGE.into());
        }
        if let Some(data) = line.strip_prefix("data:") {
            event.push_str(data.trim_start());
        } else if line.trim().is_empty() && !event.is_empty() {
            let obj: Value = serde_json::from_str(&event).map_err(|_| INVALID)?;
            if obj["id"].as_u64() == Some(id) || obj.get("error").is_some() {
                return payload(obj, id);
            }
            event.clear();
        }
        if n == 0 {
            return Err(INTERRUPTED.into());
        }
    }
}

pub struct Remote {
    client: Client,
    service: Service,
    authorization: HeaderValue,
    session: Option<HeaderValue>,
    version: String,
    next_id: u64,
    pub catalog: Catalog,
}

impl Remote {
    fn initialize(service: Service, token: &str) -> Result<Self, String> {
        let mut authorization = HeaderValue::from_str(token).map_err(|_| LOGIN)?;
        authorization.set_sensitive(true);
        let mut this = Self {
            client: client()?,
            service,
            authorization,
            session: None,
            version: "2025-03-26".into(),
            next_id: 1,
            catalog: Catalog::default(),
        };
        let init = this.request(
            "initialize",
            json!({
                "protocolVersion":this.version,"capabilities":{},
                "clientInfo":{"name":"wechat-report-extractor","version":env!("CARGO_PKG_VERSION")}
            }),
        )?;
        let version = init["protocolVersion"].as_str().ok_or(INVALID)?;
        if version.len() != 10 || !version.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            return Err(INVALID.into());
        }
        this.version = version.to_owned();
        let resp = this.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        drop(resp);
        Ok(this)
    }

    fn send(&self, body: Value) -> Result<Response, String> {
        let mut req = self
            .client
            .post(self.service.url())
            .header(ACCEPT, "application/json, text/event-stream")
            .header(AUTHORIZATION, self.authorization.clone())
            .header(PROTOCOL, &self.version);
        if let Some(session) = &self.session {
            req = req.header(SESSION, session.clone());
        }
        let resp = req.json(&body).send().map_err(network)?;
        if !resp.status().is_success() {
            return Err(error(resp.status().as_u16() as i64));
        }
        Ok(resp)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let resp = self.send(json!({"jsonrpc":"2.0","method":method,"id":id,"params":params}))?;
        if method == "initialize" {
            self.session = resp.headers().get(SESSION).cloned();
            if let Some(v) = self.session.as_mut() {
                v.set_sensitive(true);
            }
        }
        read_reply(resp, id)
    }

    fn tools(&mut self) -> Result<Vec<Value>, String> {
        let mut params = json!({});
        let mut list = Vec::new();
        for _ in 0..20 {
            let mut page = self.request("tools/list", params)?;
            list.append(page["tools"].as_array_mut().ok_or(INVALID)?);
            let Some(next) = page["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                return Ok(list);
            };
            params = json!({"cursor":next});
        }
        Err("腾讯文档工具列表过长，已停止读取".into())
    }

    pub fn discover(service: Service, token: &str) -> Result<(Self, Vec<Value>), String> {
        // Only retry the handshake and tools/list, before tools/call is possible.
        // A new session avoids reusing a broken connection or a partial catalog.
        let attempt = || -> Result<_, String> {
            let mut remote = Self::initialize(service, token)?;
            let list = remote.tools()?;
            remote.catalog.names = list
                .iter()
                .filter_map(|t| {
                    let name = t["name"].as_str()?;
                    (!name.is_empty()
                        && name.len() <= 128
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')))
                    .then(|| name.to_owned())
                })
                .collect();
            Ok((remote, list))
        };
        match attempt() {
            Err(message) if transient(&message) => attempt(),
            result => result,
        }
    }

    pub fn connect(service: Service, token: &str) -> Result<Self, String> {
        Self::discover(service, token).map(|(remote, _)| remote)
    }

    pub fn spreadsheet(token: &str) -> Result<Self, String> {
        match Self::connect(Service::Sheet, token) {
            Ok(remote) if remote.catalog.readable() => return Ok(remote),
            Err(message) if !transient(&message) => return Err(message),
            _ => {}
        }
        // Only select a service before any document access. No retry or
        // switching after permission errors, failed reads or writes.
        let docs = Self::connect(Service::Docs, token)?;
        if docs.catalog.readable() {
            return Ok(docs);
        }
        Err(NO_READ.into())
    }

    pub fn inspect(service: Service, token: &str) -> Result<Catalog, String> {
        let mut remote = Self::connect(service, token)?;
        Ok(std::mem::take(&mut remote.catalog))
    }

    fn official_name(&self, method: &str) -> Result<String, String> {
        self.catalog
            .resolve(method)
            .map(str::to_owned)
            .ok_or_else(|| format!("腾讯文档服务未提供 {method}，请用 find_tools 查看可用工具"))
    }

    pub fn known_call(&mut self, method: &str, args: Value) -> Result<Value, String> {
        let name = self.official_name(method)?;
        self.call(&name, args)
    }

    fn invoke(&mut self, name: &str, args: Value) -> Result<(Value, Option<Value>), String> {
        let reply = self.request("tools/call", json!({"name":name,"arguments":args}))?;
        // Some services report an application error inside a successful RPC.
        // Never pass their diagnostic text through to a chat or notification.
        let first = reply["content"][0]["text"].as_str().unwrap_or("");
        let parsed =
            if !reply["structuredContent"].is_object() && first.trim_start().starts_with('{') {
                serde_json::from_str::<Value>(first).ok()
            } else {
                None
            };
        let data = parsed.as_ref().unwrap_or(&reply["structuredContent"]);
        for key in ["ret", "code"] {
            let n = code(&data[key]);
            if n != 0 {
                return Err(error(n));
            }
        }
        if reply["isError"].as_bool() == Some(true) {
            for n in [400006, 400007, 11607] {
                if first.contains(&n.to_string()) {
                    return Err(error(n));
                }
            }
            return Err("腾讯文档工具执行失败，请检查文档与账号权限".into());
        }
        Ok((reply, parsed))
    }

    pub fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.invoke(name, args).map(|(reply, _)| reply)
    }

    pub fn data(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let actual = self.official_name(name)?;
        let (mut reply, parsed) = self.invoke(&actual, args)?;
        if name == SET_RANGE
            && !reply["structuredContent"].is_object()
            && reply["content"][0]["text"]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
        {
            // Void success replies are verified against a fresh sheet read by the caller.
            return Ok(json!({}));
        }
        let mut data = if reply["structuredContent"].is_object() {
            reply["structuredContent"].take()
        } else {
            parsed.ok_or(INVALID)?
        };
        if data
            .get("error")
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
        {
            return Err(INVALID.into());
        }
        if data["data"].is_object() {
            data = data["data"].take();
        }
        if !data.is_object() {
            return Err(INVALID.into());
        }
        Ok(data)
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        if let Some(id) = self.session.take() {
            let _ = self
                .client
                .delete(self.service.url())
                .timeout(Duration::from_secs(2))
                .header(AUTHORIZATION, self.authorization.clone())
                .header(PROTOCOL, &self.version)
                .header(SESSION, id)
                .send();
        }
    }
}
