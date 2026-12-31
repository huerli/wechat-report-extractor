//! Independent JDF platform client for locomotive verification, incident evidence
//! (device version + pulse time) and optional one-click local config import from his-sim-tools.

use crate::models::{FaultRecord, OnlineSheetTarget, ServiceEndpoint};
use chrono::{DateTime, Duration as ChronoDuration, FixedOffset, Local, NaiveDateTime, Timelike};
use regex::Regex;
use reqwest::{blocking::Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, Instant},
};

const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
const PAGE_SIZE: usize = 100;
const LOOKBACK_DAYS: i64 = 7;
const WINDOW_MINUTES: i64 = 10;
const STAMP: &str = "%Y-%m-%d %H:%M:%S";
const ROW_TIMEOUT: Duration = Duration::from_secs(45);

fn re_cached(slot: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    slot.get_or_init(|| Regex::new(pattern).unwrap())
}

fn df4_pattern() -> &'static Regex {
    static DF4: OnceLock<Regex> = OnceLock::new();
    re_cached(
        &DF4,
        r"(?i)(?:^|[^a-z0-9])((DF4B?)[ \t_—–－―−-]*([0-9]{1,6})([a-z]?))(?:$|[^a-z0-9])",
    )
}

pub(crate) fn find_df4_code(text: &str) -> Option<regex::Match<'_>> {
    let code = df4_pattern().captures(text)?.get(1)?;
    // Do not treat the hour or year in "DF4B 09:00" or "DF4B 2026-12-12" as a number.
    let rest = &text[code.end()..];
    if code.as_str().contains([' ', '\t'])
        && rest.starts_with([':', '：', '-', '/', '.', '年'])
        && rest.chars().nth(1).is_some_and(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    Some(code)
}

/// Format the number without guessing which model spelling the endpoint uses.
pub(crate) fn normalize_df4(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("DF4B") || raw.eq_ignore_ascii_case("DF4") {
        return Some(raw.to_ascii_uppercase());
    }
    let c = df4_pattern().captures(raw)?;
    (&c[1] == raw).then(|| {
        format!("{}-{:0>4}{}", c[2].to_ascii_uppercase(), &c[3], c[4].to_ascii_uppercase())
    })
}

pub(crate) fn alternate_df4(raw: &str) -> Option<String> {
    let code = normalize_df4(raw)?;
    Some(if code.starts_with("DF4B") {
        code.replacen("DF4B", "DF4", 1)
    } else {
        code.replacen("DF4", "DF4B", 1)
    })
}

/// Comparison only. Never write the key into a record or send it as the verified code.
pub(crate) fn loco_match_key(raw: &str) -> String {
    match normalize_df4(raw) {
        Some(code) => code.replacen("DF4B", "DF4", 1),
        None => raw.trim().to_ascii_uppercase(),
    }
}

/// Standardize locomotive code (aligned with his-sim-tools clean_loco_code).
/// Examples: "HXD3C - 123" -> "HXD3C-0123", "FXN3C—0157(广铁)" -> "FXN3C-0157".
pub fn clean_loco_code(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut normalized = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        let mapped = match ch {
            '\u{00a0}' | '\r' | '\n' | '\t' => ' ',
            '—' | '–' | '－' | '―' | '−' | '_' => '-',
            '０'..='９' => char::from_u32(ch as u32 - '０' as u32 + '0' as u32).unwrap_or(ch),
            'Ａ'..='Ｚ' => char::from_u32(ch as u32 - 'Ａ' as u32 + 'A' as u32).unwrap_or(ch),
            'ａ'..='ｚ' => char::from_u32(ch as u32 - 'ａ' as u32 + 'a' as u32).unwrap_or(ch),
            _ => ch,
        };
        normalized.push(mapped);
    }

    let without_paren = match normalized.find(['(', '（', '[', '【']) {
        Some(pos) if !normalized[..pos].trim().is_empty() => normalized[..pos].trim(),
        _ => normalized.trim(),
    };

    static DASH_RE: OnceLock<Regex> = OnceLock::new();
    let dash_re = re_cached(&DASH_RE, r"\s*-+\s*");
    let collapsed = dash_re.replace_all(without_paren, "-");

    let primary = collapsed
        .split(['+', '/', ',', '，', '、', ';', '；', ' '])
        .find(|part| !part.trim().is_empty())
        .unwrap_or("")
        .trim()
        .trim_end_matches('-');

    if primary.is_empty() {
        return String::new();
    }
    // A space can separate the model and number, as in "DF4B 0733".
    let candidate = if primary.eq_ignore_ascii_case("DF4B") || primary.eq_ignore_ascii_case("DF4") {
        find_df4_code(&collapsed)
            .filter(|m| m.start() == 0)
            .map_or(primary, |m| m.as_str())
    } else {
        primary
    };
    if let Some(code) = normalize_df4(candidate) {
        return code;
    }

    static STD_RE: OnceLock<Regex> = OnceLock::new();
    let std_re = re_cached(&STD_RE, r"^([A-Za-z][A-Za-z0-9]{0,7})-(\d{1,6})([A-Za-z]?)$");
    if let Some(c) = std_re.captures(primary) {
        let model = c[1].to_ascii_uppercase();
        let num = &c[2];
        let suffix = c[3].to_ascii_uppercase();
        let padded = if num.len() < 4 {
            format!("{:0>4}", num)
        } else {
            num.to_string()
        };
        return format!("{model}-{padded}{suffix}");
    }

    // Handle missing hyphen e.g. "HXD3C0123" or "DF4D1234"
    static COMPACT_RE: OnceLock<Regex> = OnceLock::new();
    let compact_re = re_cached(
        &COMPACT_RE,
        r"^([A-Za-z]{2,4}\d?[A-Za-z]?)(\d{4,5})([A-Za-z]?)$",
    );
    if let Some(c) = compact_re.captures(primary) {
        let model = c[1].to_ascii_uppercase();
        let num = &c[2];
        let suffix = c[3].to_ascii_uppercase();
        return format!("{model}-{num}{suffix}");
    }

    primary.to_ascii_uppercase()
}

fn extract_numeric_tail(raw: &str) -> Option<String> {
    static TAIL_RE: OnceLock<Regex> = OnceLock::new();
    let re = re_cached(&TAIL_RE, r"(\d{2,6})[A-Za-z]?$");
    re.captures(raw.trim()).map(|c| c[1].to_string())
}

fn val_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        _ => v.to_string(),
    }
}

fn is_success(v: &Value) -> bool {
    v["code"] == 0
        || matches!(
            val_text(&v["success"]).trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "ok" | "success"
        )
}

fn require_success(v: Value) -> Result<Value, String> {
    if is_success(&v) {
        Ok(v)
    } else {
        Err(format!(
            "业务接口失败：{}",
            v["msg"]
                .as_str()
                .or_else(|| v["message"].as_str())
                .unwrap_or("响应 code 非 0")
        ))
    }
}

fn sign_get_param(url: &str) -> Result<String, String> {
    let mut path = None;
    for prefix in ["/jdf", "/common", "/auth"] {
        if let Some(i) = url.find(prefix) {
            path = Some(&url[i..]);
        }
    }
    let content = path
        .ok_or("签名 URL 缺少业务路径")?
        .replace("/jdf", "")
        .replace("/common", "")
        .replace("/auth", "");
    Ok(format!("{:x}", md5::compute(content.as_bytes())))
}

fn sign_post_param(body: &Value) -> Result<String, String> {
    let body = body.as_object().ok_or("请求参数必须是对象")?;
    let mut scalar: Vec<_> = body.iter().filter(|(_, v)| !v.is_array()).collect();
    scalar.sort_by_key(|(k, _)| *k);
    let mut arrays: Vec<_> = body.iter().filter(|(_, v)| v.is_array()).collect();
    arrays.sort_by_key(|(k, _)| *k);
    let mut raw: String = scalar.iter().map(|(_, v)| val_text(v)).collect();
    for (_, v) in arrays {
        let mut vs = v.as_array().unwrap().clone();
        vs.sort_by(|a, b| {
            if a.is_number() && b.is_number() {
                a.as_f64()
                    .partial_cmp(&b.as_f64())
                    .unwrap_or(std::cmp::Ordering::Equal)
            } else {
                val_text(a).cmp(&val_text(b))
            }
        });
        for item in vs {
            raw.push_str(&val_text(&item));
        }
    }
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("sign", &raw)
        .finish();
    Ok(format!(
        "{:x}",
        md5::compute(encoded.trim_start_matches("sign=").as_bytes())
    ))
}

fn encode_query(values: &[(&str, String)]) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in values {
        q.append_pair(k, v);
    }
    q.finish()
}

fn hash_password_md5(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() == 32 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        trimmed.to_ascii_lowercase()
    } else {
        format!("{:x}", md5::compute(trimmed.as_bytes()))
    }
}

#[derive(Clone)]
pub struct PlatformClient {
    base: String,
    headers: HashMap<String, String>,
    client: Client,
    request_timeout: Duration,
}

impl PlatformClient {
    pub fn connect(ep: &ServiceEndpoint) -> Result<Self, String> {
        let label = if ep.label.trim().is_empty() {
            ep.name.trim()
        } else {
            ep.label.trim()
        };
        if !ep.has_credentials() {
            return Err(format!(
                "服务节点「{label}」尚未配置平台账号或密码，请先在「模型与腾讯文档设置 → 服务节点」中填写"
            ));
        }
        let base = ep.url.trim().trim_end_matches('/');
        let u = url::Url::parse(base).map_err(|_| format!("服务节点地址无效：{}", ep.url))?;
        if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
            return Err("服务节点地址必须为有效的 http:// 或 https:// 地址".into());
        }
        let client = Client::builder()
            .danger_accept_invalid_certs(true)
            .connect_timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;

        let mut headers = HashMap::new();
        headers.insert("Content-Type".into(), "application/json".into());
        headers.insert("appCode".into(), "teee".into());

        let mut pc = Self {
            base: base.to_string(),
            headers,
            client,
            request_timeout: Duration::from_secs(20),
        };
        pc.login(ep.user.trim(), &hash_password_md5(&ep.password))?;
        Ok(pc)
    }

    fn request(
        &self,
        method: Method,
        path: &str,
        body: &Value,
        signed: bool,
        sig_override: Option<String>,
    ) -> Result<Value, String> {
        let url = format!("{}{}", self.base, path);
        let mut headers = self.headers.clone();
        let mut data = body.clone();
        if method == Method::POST || method == Method::PUT {
            if !data.is_object() {
                return Err("请求参数必须是对象".into());
            }
            data["t"] = json!(chrono::Utc::now().timestamp());
        }
        if let Some(sig) = sig_override {
            headers.insert("Signature".into(), sig);
        } else if signed {
            let sig = if method == Method::POST || method == Method::PUT {
                sign_post_param(&data)?
            } else {
                sign_get_param(&url)?
            };
            headers.insert("Signature".into(), sig);
        }

        let mut req = self
            .client
            .request(method.clone(), &url)
            .timeout(self.request_timeout)
            .header("User-Agent", BROWSER_USER_AGENT);
        for (k, v) in &headers {
            req = req.header(k, v);
        }
        if method != Method::GET {
            req = req.json(&data);
        }

        let mut resp = req.send().map_err(|e| {
            if e.is_timeout() {
                "连接服务节点超时".into()
            } else {
                format!("网络连接失败：{}", e.without_url())
            }
        })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let mut buf = [0u8; 512];
            let n = resp.read(&mut buf).unwrap_or(0);
            let detail = String::from_utf8_lossy(&buf[..n]).trim().to_string();
            let msg = serde_json::from_str::<Value>(&detail)
                .ok()
                .and_then(|v| {
                    v["msg"]
                        .as_str()
                        .or_else(|| v["message"].as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or(detail);
            return Err(if msg.is_empty() {
                format!("服务器返回错误状态码：{status}")
            } else {
                format!("服务器返回错误状态码：{status}（{msg}）")
            });
        }

        let text = resp
            .text()
            .map_err(|e| format!("读取服务节点响应失败：{e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("服务器返回的数据不是有效 JSON：{e}"))
    }

    fn login(&mut self, user: &str, password_md5: &str) -> Result<(), String> {
        let q = encode_query(&[
            ("username", user.to_string()),
            ("password", password_md5.to_string()),
        ]);
        let v = self.request(Method::POST, &format!("/auth/login?{q}"), &json!({}), true, None)?;
        if v["code"] != 0 {
            return Err(format!(
                "平台登录失败：{}",
                v["msg"].as_str().unwrap_or("账号或密码错误")
            ));
        }
        let token = v["token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("平台未返回有效 token")?;
        self.headers
            .insert("Authorization".into(), format!("Bearer {token}"));
        if let Some(tid) = v["data"]["tenantId"]
            .as_str()
            .or_else(|| v["data"]["tenantId"].as_i64().map(|_| ""))
        {
            if !tid.is_empty() {
                self.headers.insert("tenant_id".into(), tid.to_string());
            } else if let Some(n) = v["data"]["tenantId"].as_i64() {
                self.headers.insert("tenant_id".into(), n.to_string());
            }
        }
        Ok(())
    }

    pub fn query_locomotive_page(&self, loco_query: &str, page_size: usize) -> Result<Vec<LocoCandidate>, String> {
        let t = chrono::Utc::now().timestamp().to_string();
        let params = [
            ("t", t),
            ("pageNum", "1".to_string()),
            ("pageSize", page_size.to_string()),
            ("locoNumber", loco_query.to_string()),
            ("state", String::new()),
            ("switchStatus", String::new()),
            ("deptId", String::new()),
        ];
        let path = "/jdf/locomotive/page";
        let signed = params
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        let sig = sign_get_param(&format!("{path}?{signed}"))?;
        let wire = format!("{path}?{}", encode_query(&params));
        let v = require_success(self.request(Method::GET, &wire, &Value::Null, false, Some(sig))?)?;
        let records = v["data"]["records"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for r in records {
            let loco_number = r["locoNumber"]
                .as_str()
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            if loco_number.is_empty() || !seen.insert(loco_number.to_ascii_uppercase()) {
                continue;
            }
            let dept_name = r["deptName"]
                .as_str()
                .or_else(|| r["bureauName"].as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let model = r["modelName"]
                .as_str()
                .or_else(|| r["model"].as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let dev_ver = parse_dev_ver(&r["devVer"])
                .or_else(|| parse_dev_ver(&r["locoVer"]))
                .unwrap_or_default();
            out.push(LocoCandidate {
                loco_number,
                dept_name,
                model,
                device_version: dev_ver,
            });
        }
        Ok(out)
    }

    pub fn query_incident_evidence(&self, loco: &str, report_time: &str) -> Result<IncidentEvidence, String> {
        let loco = loco.trim();
        if loco.is_empty() {
            return Err("报活记录缺少机车号".into());
        }
        let report = jdf_time(report_time).ok_or("报活时间需包含完整日期、小时和分钟")?;
        let lower = report
            .checked_sub_signed(ChronoDuration::minutes(WINDOW_MINUTES))
            .ok_or("报活时间超出范围")?;
        let upper = report
            .checked_add_signed(ChronoDuration::minutes(WINDOW_MINUTES))
            .ok_or("报活时间超出范围")?;
        let first_day = lower
            .date()
            .checked_sub_signed(ChronoDuration::days(LOOKBACK_DAYS))
            .ok_or("报活日期超出范围")?;
        let start = format!("{first_day} 00:00:00");
        let end = upper.format(STAMP).to_string();
        let deadline = Instant::now() + ROW_TIMEOUT;

        let recs = self.fetch_whole_process_records(loco, lower, upper, &start, &end, deadline)?;
        let mut pulses: BTreeMap<NaiveDateTime, BTreeSet<u64>> = BTreeMap::new();
        let mut versions: BTreeMap<u64, Option<&'static str>> = BTreeMap::new();
        let mut incomplete = false;
        let mut version_incomplete = false;

        for rec in recs {
            if Instant::now() >= deadline {
                incomplete = true;
                break;
            }
            if rec.start <= report && rec.stop.is_some_and(|e| report <= e) {
                versions.insert(rec.id, rec.version);
            }
            match self.fetch_whole_process_detail(rec.id) {
                Ok(detail) => {
                    if let Some(events) = detail["recEventInfoSeq"].as_array() {
                        if events.len() >= 10_012 {
                            incomplete = true;
                        }
                        let mut last_event: Option<NaiveDateTime> = None;
                        for ev in events {
                            let time = ev["recEventBasicInfo"]["occurTime"]
                                .as_str()
                                .and_then(jdf_time);
                            if let Some(t) = time {
                                last_event = last_event.max(Some(t));
                            }
                            let action_name = ev["fkActionVo"]["actionTypeName"]
                                .as_str()
                                .unwrap_or("")
                                .trim();
                            if action_name != "发送脉冲命令" {
                                continue;
                            }
                            if let Some(t) = time {
                                if t >= lower
                                    && t <= upper
                                    && t >= rec.start
                                    && rec.stop.is_none_or(|end| t <= end)
                                {
                                    pulses.entry(t).or_default().insert(rec.id);
                                }
                            } else {
                                incomplete = true;
                            }
                        }
                        if rec.stop.is_none() && rec.start <= report {
                            if last_event.is_some_and(|e| report <= e) {
                                versions.insert(rec.id, rec.version);
                            } else if events.len() >= 10_012 {
                                version_incomplete = true;
                            }
                        }
                    }
                }
                Err(_) => {
                    incomplete = true;
                    if rec.stop.is_none() && rec.start <= report {
                        version_incomplete = true;
                    }
                }
            }
        }

        let exact = pulses
            .get_key_value(&report)
            .filter(|_| report.second() != 0);
        let same_minute: Vec<_> = pulses
            .iter()
            .filter(|(t, _)| {
                report.second() == 0
                    && t.date() == report.date()
                    && t.hour() == report.hour()
                    && t.minute() == report.minute()
            })
            .collect();
        let (selected, basis) = if let Some(exact) = exact {
            (Some(exact), "exact_second")
        } else if same_minute.len() == 1 {
            (Some(same_minute[0]), "unique_in_minute")
        } else if pulses.len() == 1 {
            (pulses.first_key_value(), "unique_in_window")
        } else {
            (None, "")
        };
        let selected = selected.filter(|_| !incomplete || basis == "exact_second");
        let pulse_status = if selected.is_some() {
            "matched"
        } else if incomplete {
            "incomplete"
        } else if pulses.is_empty() {
            "not_found"
        } else {
            "ambiguous"
        };

        let ver_set: BTreeSet<_> = versions.values().copied().collect();
        let device_version = if !version_incomplete && ver_set.len() == 1 {
            ver_set.first().copied().flatten().map(str::to_string)
        } else {
            None
        };
        let version_status = if device_version.is_some() {
            "matched"
        } else if version_incomplete {
            "incomplete"
        } else if ver_set.len() > 1 {
            "ambiguous"
        } else {
            "not_found"
        };

        Ok(IncidentEvidence {
            device_version,
            version_status: version_status.to_string(),
            pulse_time: selected.map(|(t, _)| t.format(STAMP).to_string()),
            pulse_status: pulse_status.to_string(),
            pulse_candidate_count: pulses.len(),
        })
    }

    fn fetch_whole_process_detail(&self, id: u64) -> Result<Value, String> {
        let path = format!(
            "/jdf/whole-process-rec/{id}?t={}",
            chrono::Utc::now().timestamp()
        );
        let mut resp = require_success(self.request(Method::GET, &path, &Value::Null, true, None)?)?;
        match resp["data"].take() {
            data @ Value::Object(_) => Ok(data),
            Value::Array(mut items) if items.len() == 1 => Ok(items.pop().unwrap()),
            _ => Err("缺少唯一的全程记录详情".into()),
        }
    }

    fn fetch_whole_process_records(
        &self,
        loco: &str,
        lower: NaiveDateTime,
        upper: NaiveDateTime,
        start: &str,
        end: &str,
        deadline: Instant,
    ) -> Result<Vec<WholeRecord>, String> {
        let mut records = Vec::new();
        let mut seen_ids = HashSet::new();
        let mut expected_total: Option<u64> = None;
        let loco_key = loco_match_key(loco);

        for page_num in 1u32..=20 {
            if Instant::now() >= deadline {
                return Err("查询全程记录超时".into());
            }
            let path = "/jdf/whole-process-rec/page";
            let params = [
                ("t", chrono::Utc::now().timestamp().to_string()),
                ("pageSize", PAGE_SIZE.to_string()),
                ("pageNum", page_num.to_string()),
                ("locoSno", loco.to_string()),
                ("startTime", start.to_string()),
                ("endTime", end.to_string()),
                ("masterDriverNo", String::new()),
            ];
            let signed = params
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            let sig = sign_get_param(&format!("{path}?{signed}"))?;
            let wire = format!("{path}?{}", encode_query(&params));
            let resp = require_success(self.request(Method::GET, &wire, &Value::Null, false, Some(sig))?)?;
            let data = &resp["data"];
            let rows = data["records"]
                .as_array()
                .ok_or("全程记录列表缺少 records 数组")?;
            if let Some(total) = number_u64(&data["total"]) {
                expected_total = Some(total);
            }
            for row in rows {
                let Some(id) = number_u64(&row["wholeprocessrec_id"]).filter(|&id| id > 0) else {
                    continue;
                };
                if !seen_ids.insert(id) {
                    continue;
                }
                if !row["locoSno"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(loco) || loco_match_key(s) == loco_key)
                {
                    continue;
                }
                let Some(rec_start) = record_time(row, "startTime", "startTimeSec") else {
                    continue;
                };
                let rec_stop = record_time(row, "stopTime", "stopTimeSec");
                if rec_start > upper || rec_stop.is_some_and(|e| e < lower) {
                    continue;
                }
                let version = match number_u64(&row["devVer"]) {
                    Some(1) => Some("V1"),
                    Some(2) => Some("V2"),
                    Some(3) => Some("便携式"),
                    _ => None,
                };
                records.push(WholeRecord {
                    id,
                    start: rec_start,
                    stop: rec_stop,
                    version,
                });
            }
            if let Some(total) = expected_total {
                if seen_ids.len() as u64 >= total || rows.is_empty() {
                    break;
                }
            } else if rows.len() < PAGE_SIZE {
                break;
            }
        }
        Ok(records)
    }
}

struct WholeRecord {
    id: u64,
    start: NaiveDateTime,
    stop: Option<NaiveDateTime>,
    version: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocoCandidate {
    pub loco_number: String,
    pub dept_name: String,
    pub model: String,
    pub device_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncidentEvidence {
    pub device_version: Option<String>,
    pub version_status: String,
    pub pulse_time: Option<String>,
    pub pulse_status: String,
    pub pulse_candidate_count: usize,
}

fn number_u64(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn parse_dev_ver(v: &Value) -> Option<String> {
    if let Some(n) = number_u64(v) {
        return match n {
            1 => Some("V1".into()),
            2 => Some("V2".into()),
            3 => Some("便携式".into()),
            _ => None,
        };
    }
    let s = v.as_str()?.trim();
    match s {
        "1" | "V1" | "v1" => Some("V1".into()),
        "2" | "V2" | "v2" => Some("V2".into()),
        "3" | "便携式" => Some("便携式".into()),
        "" => None,
        other => Some(other.to_string()),
    }
}

fn jdf_time(raw: &str) -> Option<NaiveDateTime> {
    let raw = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(
            dt.with_timezone(&FixedOffset::east_opt(8 * 3600)?)
                .naive_local(),
        );
    }
    let raw = raw.replace('T', " ").replace('/', "-");
    ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|fmt| NaiveDateTime::parse_from_str(&raw, fmt).ok())
}

fn record_time(row: &Value, text_field: &str, seconds_field: &str) -> Option<NaiveDateTime> {
    if let Some(dt) = row[text_field].as_str().and_then(jdf_time) {
        return Some(dt);
    }
    let secs = i64::try_from(number_u64(&row[seconds_field])?).ok()?;
    if secs == 0 {
        return None;
    }
    Some(
        DateTime::from_timestamp(secs, 0)?
            .with_timezone(&FixedOffset::east_opt(8 * 3600)?)
            .naive_local(),
    )
}

pub fn test_endpoint_connection(ep: &ServiceEndpoint) -> Result<String, String> {
    let client = PlatformClient::connect(ep)?;
    let sample = client.query_locomotive_page("", 5)?;
    let label = if ep.label.trim().is_empty() {
        ep.name.trim()
    } else {
        ep.label.trim()
    };
    Ok(format!(
        "连接「{label}」成功！已验证平台接口可用（示例机车库返回 {} 条）。",
        sample.len()
    ))
}

struct LocoLookup {
    candidates: Vec<LocoCandidate>,
    exact: Option<usize>,
    allow_unique_fuzzy: bool,
}

fn lookup_loco_on_client(client: &PlatformClient, raw_loco: &str) -> Result<LocoLookup, String> {
    let cleaned = clean_loco_code(raw_loco);
    let alternate = alternate_df4(&cleaned);
    let model_only = matches!(cleaned.as_str(), "DF4" | "DF4B");
    let mut queries: Vec<String> = Vec::new();
    if !cleaned.is_empty() {
        queries.push(cleaned.clone());
    }
    if let Some(alias) = &alternate {
        queries.push(alias.clone());
    }
    let raw_trimmed = raw_loco.trim().to_ascii_uppercase();
    if !raw_trimmed.is_empty() && !queries.iter().any(|q| q == &raw_trimmed) {
        queries.push(raw_trimmed.clone());
    }
    if let Some(tail) = extract_numeric_tail(&cleaned) {
        if !queries.iter().any(|q| q == &tail) {
            queries.push(tail.clone());
        }
        let stripped = tail.trim_start_matches('0').to_string();
        if stripped.len() >= 2 && stripped != tail && !queries.iter().any(|q| q == &stripped) {
            queries.push(stripped);
        }
    }

    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for q in queries {
        let page = client.query_locomotive_page(&q, 30)?;
        for candidate in page {
            let number = candidate.loco_number.to_ascii_uppercase();
            if model_only && normalize_df4(&number).is_none() {
                continue;
            }
            if seen.insert(number) {
                candidates.push(candidate);
            }
        }
        // A partial hit (including another model with the same tail) must not
        // prevent looking up the other spelling. Model-only searches need both pages.
        if model_only || candidates.is_empty() {
            continue;
        }
        let exact = candidates
            .iter()
            .position(|c| {
                c.loco_number.eq_ignore_ascii_case(&cleaned)
                    || c.loco_number.eq_ignore_ascii_case(&raw_trimmed)
            })
            .or_else(|| {
                let alias = alternate.as_ref()?;
                candidates.iter().position(|c| {
                    normalize_df4(&c.loco_number).is_some_and(|code| code == cleaned || code == *alias)
                })
            });
        if exact.is_some() || alternate.is_none() {
            // A numeric-only query may still be completed from a unique candidate.
            // Do not turn an explicit DF4D (etc.) into DF4 just because the tail matches.
            let allow_unique_fuzzy = alternate.is_none()
                && !(cleaned.starts_with("DF4") && normalize_df4(&candidates[0].loco_number).is_some());
            return Ok(LocoLookup { candidates, exact, allow_unique_fuzzy });
        }
    }
    Ok(LocoLookup { candidates, exact: None, allow_unique_fuzzy: false })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyOptions {
    pub endpoint_name: String, // specific endpoint name, or "__auto__" to traverse configured endpoints
    pub include_evidence: bool,
    pub auto_apply: bool,
    #[serde(default)]
    pub hint_text: String,
}

fn endpoint_hint_score(ep: &ServiceEndpoint, hint: &str) -> i32 {
    let hint = hint.trim();
    if hint.is_empty() {
        return 0;
    }
    let label = ep.label.trim();
    if !label.is_empty() && hint.contains(label) {
        return 100;
    }
    // Check 2-char bureau/region prefixes (e.g. 广铁, 成都, 南宁, 太原, 株洲, 黑石铺)
    let chars: Vec<char> = label.chars().collect();
    if chars.len() >= 2 {
        let prefix2: String = chars[..2].iter().collect();
        if hint.contains(&prefix2) {
            return 60;
        }
    }
    0
}

/// Verify locomotive numbers (and optionally device version + pulse time) for the given records.
/// Mutates `records` in place (updating `loco_verification`, and if `auto_apply` is true,
/// standardizing `locomotive_no` and filling verified `device_version`).
pub fn verify_records_on_endpoints(
    records: &mut [FaultRecord],
    target_ids: &HashSet<String>,
    endpoints: &[ServiceEndpoint],
    opts: &VerifyOptions,
    mut on_progress: impl FnMut(usize, usize, &str),
) -> Result<Value, String> {
    if endpoints.is_empty() {
        return Err("尚未配置任何服务节点。请先在「模型与表格设置 → 服务节点」中新增节点，或一键从本机 his-sim-tools 导入。".into());
    }

    let ordered_eps: Vec<&ServiceEndpoint> = if opts.endpoint_name.trim().is_empty()
        || opts.endpoint_name.trim() == "__auto__"
    {
        let mut list: Vec<(usize, &ServiceEndpoint)> = endpoints
            .iter()
            .enumerate()
            .filter(|(_, ep)| ep.has_credentials())
            .collect();
        if list.is_empty() {
            return Err("所有服务节点均尚未配置账号和密码。请先在「模型与腾讯文档设置 → 服务节点」中填写账号密码，或点击「从 his-sim-tools 导入」。".into());
        }
        if !opts.hint_text.trim().is_empty() {
            list.sort_by(|(ia, a), (ib, b)| {
                let sa = endpoint_hint_score(a, &opts.hint_text);
                let sb = endpoint_hint_score(b, &opts.hint_text);
                sb.cmp(&sa).then_with(|| ia.cmp(ib))
            });
        }
        list.into_iter().map(|(_, ep)| ep).collect()
    } else {
        let ep = endpoints
            .iter()
            .find(|e| e.name == opts.endpoint_name.trim())
            .ok_or_else(|| format!("未找到服务节点「{}」", opts.endpoint_name))?;
        vec![ep]
    };

    // Lazily authenticate endpoints and cache clients for the batch.
    let mut clients: HashMap<String, Result<PlatformClient, String>> = HashMap::new();
    let get_client = |ep: &ServiceEndpoint,
                      cache: &mut HashMap<String, Result<PlatformClient, String>>|
     -> Result<PlatformClient, String> {
        cache
            .entry(ep.name.clone())
            .or_insert_with(|| PlatformClient::connect(ep))
            .clone()
    };

    let indices: Vec<usize> = records
        .iter()
        .enumerate()
        .filter(|(_, r)| target_ids.is_empty() || target_ids.contains(&r.id))
        .map(|(i, _)| i)
        .collect();

    let total = indices.len();
    let mut verified_count = 0usize;
    let mut fuzzy_count = 0usize;
    let mut not_found_count = 0usize;
    let mut error_count = 0usize;
    let mut version_filled = 0usize;
    let mut pulse_matched = 0usize;
    let checked_at = Local::now().format(STAMP).to_string();

    for (pos, idx) in indices.into_iter().enumerate() {
        let raw_loco = records[idx].locomotive_no.trim().to_string();
        let report_time = records[idx].occurred_at.trim().to_string();
        on_progress(
            pos + 1,
            total,
            if raw_loco.is_empty() {
                "空车号"
            } else {
                raw_loco.as_str()
            },
        );

        if raw_loco.is_empty() {
            not_found_count += 1;
            records[idx].loco_verification = Some(json!({
                "status": "not_found",
                "message": "记录缺少机车号",
                "checkedAt": checked_at,
            }));
            continue;
        }

        let mut best_match: Option<(
            &ServiceEndpoint,
            PlatformClient,
            String, // status: "verified" | "fuzzy"
            LocoCandidate,
            Vec<LocoCandidate>,
        )> = None;
        let mut all_candidates: Vec<Value> = Vec::new();
        let mut last_err: Option<String> = None;
        let mut any_ep_ok = false;

        for ep in &ordered_eps {
            let ep_label = if ep.label.trim().is_empty() {
                ep.name.as_str()
            } else {
                ep.label.as_str()
            };
            let client = match get_client(ep, &mut clients) {
                Ok(c) => c,
                Err(e) => {
                    last_err = Some(format!("{ep_label}：{e}"));
                    continue;
                }
            };

            match lookup_loco_on_client(&client, &raw_loco) {
                Ok(LocoLookup { candidates: cands, exact, allow_unique_fuzzy }) => {
                    any_ep_ok = true;
                    if cands.is_empty() {
                        continue;
                    }
                    if let Some(index) = exact {
                        best_match = Some((
                            ep,
                            client,
                            "verified".into(),
                            cands[index].clone(),
                            cands,
                        ));
                        break;
                    }
                    // Single unique fuzzy match on this endpoint
                    if allow_unique_fuzzy && cands.len() == 1 && ordered_eps.len() == 1 {
                        best_match = Some((
                            ep,
                            client,
                            "verified".into(),
                            cands[0].clone(),
                            cands,
                        ));
                        break;
                    }
                    for c in &cands {
                        all_candidates.push(json!({
                            "locoNumber": c.loco_number,
                            "deptName": c.dept_name,
                            "model": c.model,
                            "deviceVersion": c.device_version,
                            "endpoint": ep.name,
                            "endpointLabel": ep_label,
                        }));
                    }
                    if allow_unique_fuzzy && cands.len() == 1 && best_match.is_none() {
                        best_match = Some((
                            ep,
                            client,
                            "fuzzy".into(),
                            cands[0].clone(),
                            cands,
                        ));
                    }
                }
                Err(e) => {
                    last_err = Some(format!("{ep_label}：{e}"));
                }
            }
        }

        if let Some((ep, client, status, matched, cands)) = best_match {
            let ep_label = if ep.label.trim().is_empty() {
                ep.name.as_str()
            } else {
                ep.label.as_str()
            };
            // Only treat single-endpoint or exact match as verified; if auto-traversing found >1 candidate across endpoints, treat as fuzzy
            let final_status = if status == "verified" || (all_candidates.len() <= 1 && cands.len() == 1) {
                "verified"
            } else {
                "fuzzy"
            };

            let mut evidence_opt: Option<IncidentEvidence> = None;
            if opts.include_evidence && final_status == "verified" && !report_time.is_empty() {
                if let Ok(ev) = client.query_incident_evidence(&matched.loco_number, &report_time) {
                    if ev.pulse_status == "matched" {
                        pulse_matched += 1;
                    }
                    evidence_opt = Some(ev);
                }
            }

            let resolved_version = evidence_opt
                .as_ref()
                .and_then(|e| e.device_version.clone())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    (!matched.device_version.is_empty()).then(|| matched.device_version.clone())
                });

            if opts.auto_apply && final_status == "verified" {
                if !matched.loco_number.is_empty() {
                    records[idx].locomotive_no = matched.loco_number.clone();
                }
                if let Some(ref ver) = resolved_version {
                    if records[idx].device_version.trim().is_empty()
                        || evidence_opt
                            .as_ref()
                            .and_then(|e| e.device_version.as_ref())
                            .is_some()
                    {
                        records[idx].device_version = ver.clone();
                        version_filled += 1;
                    }
                }
            }

            if final_status == "verified" {
                verified_count += 1;
            } else {
                fuzzy_count += 1;
            }

            let cand_json: Vec<Value> = if !all_candidates.is_empty() {
                all_candidates.into_iter().take(8).collect()
            } else {
                cands
                    .into_iter()
                    .take(8)
                    .map(|c| {
                        json!({
                            "locoNumber": c.loco_number,
                            "deptName": c.dept_name,
                            "model": c.model,
                            "deviceVersion": c.device_version,
                            "endpoint": ep.name,
                            "endpointLabel": ep_label,
                        })
                    })
                    .collect()
            };

            records[idx].loco_verification = Some(json!({
                "status": final_status,
                "matchedLoco": matched.loco_number,
                "deptName": matched.dept_name,
                "model": matched.model,
                "deviceVersion": resolved_version,
                "pulseTime": evidence_opt.as_ref().and_then(|e| e.pulse_time.clone()),
                "pulseStatus": evidence_opt.as_ref().map(|e| e.pulse_status.clone()),
                "endpoint": ep.name,
                "endpointLabel": ep_label,
                "candidates": cand_json,
                "checkedAt": checked_at,
            }));
        } else if !all_candidates.is_empty() {
            fuzzy_count += 1;
            records[idx].loco_verification = Some(json!({
                "status": "fuzzy",
                "message": format!("匹配到 {} 个候选机车号，请点击选用", all_candidates.len()),
                "candidates": all_candidates.into_iter().take(10).collect::<Vec<_>>(),
                "checkedAt": checked_at,
            }));
        } else if !any_ep_ok {
            error_count += 1;
            records[idx].loco_verification = Some(json!({
                "status": "error",
                "message": last_err.unwrap_or_else(|| "无法连接所选服务节点".into()),
                "checkedAt": checked_at,
            }));
        } else {
            not_found_count += 1;
            let scope = if ordered_eps.len() == 1 {
                let ep = ordered_eps[0];
                if ep.label.trim().is_empty() {
                    ep.name.clone()
                } else {
                    ep.label.clone()
                }
            } else {
                format!("{} 个服务节点", ordered_eps.len())
            };
            records[idx].loco_verification = Some(json!({
                "status": "not_found",
                "message": format!("在 {scope} 机车库中未查到「{raw_loco}」"),
                "checkedAt": checked_at,
            }));
        }
    }

    Ok(json!({
        "total": total,
        "verified": verified_count,
        "fuzzy": fuzzy_count,
        "notFound": not_found_count,
        "errors": error_count,
        "versionFilled": version_filled,
        "pulseMatched": pulse_matched,
    }))
}

/// 自动核对沿用已选节点。若当前节点未填账号，或群名/地点明确指向其他已填账号节点，则扩大范围。
pub(crate) fn automatic_endpoint<'a>(active: &'a str, endpoints: &[ServiceEndpoint], hint: &str) -> &'a str {
    let Some(current) = endpoints.iter().find(|e| e.name == active && e.has_credentials()) else {
        return "__auto__";
    };
    if endpoint_hint_score(current, hint) == 0
        && endpoints
            .iter()
            .any(|e| e.has_credentials() && endpoint_hint_score(e, hint) > 0)
    {
        "__auto__"
    } else {
        active
    }
}

/// Interactive single search against an endpoint (or auto) for manual fuzzy lookup.
pub fn search_loco_candidates(
    endpoints: &[ServiceEndpoint],
    endpoint_name: &str,
    query: &str,
) -> Result<Vec<Value>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("请输入机车号或数字尾号进行查询".into());
    }
    if endpoints.is_empty() {
        return Err("尚未配置任何服务节点。".into());
    }
    let ordered: Vec<&ServiceEndpoint> = if endpoint_name.trim().is_empty()
        || endpoint_name.trim() == "__auto__"
    {
        let configured: Vec<&ServiceEndpoint> = endpoints
            .iter()
            .filter(|ep| ep.has_credentials())
            .collect();
        if configured.is_empty() {
            return Err("所有服务节点均尚未配置账号和密码，请先在设置中填写或从 his-sim-tools 导入。".into());
        }
        configured
    } else {
        let ep = endpoints
            .iter()
            .find(|e| e.name == endpoint_name.trim())
            .ok_or_else(|| format!("未找到服务节点「{endpoint_name}」"))?;
        vec![ep]
    };

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut last_err = None;
    let mut any_ok = false;

    for ep in ordered {
        let ep_label = if ep.label.trim().is_empty() {
            ep.name.as_str()
        } else {
            ep.label.as_str()
        };
        let client = match PlatformClient::connect(ep) {
            Ok(c) => {
                any_ok = true;
                c
            }
            Err(e) => {
                last_err = Some(format!("{ep_label}：{e}"));
                continue;
            }
        };
        if let Ok(lookup) = lookup_loco_on_client(&client, q) {
            for c in lookup.candidates {
                let key = format!("{}|{}", ep.name, c.loco_number.to_ascii_uppercase());
                if seen.insert(key) {
                    out.push(json!({
                        "locoNumber": c.loco_number,
                        "deptName": c.dept_name,
                        "model": c.model,
                        "deviceVersion": c.device_version,
                        "endpoint": ep.name,
                        "endpointLabel": ep_label,
                    }));
                }
            }
        }
    }
    if !any_ok {
        return Err(last_err.unwrap_or_else(|| "无法连接服务节点".into()));
    }
    Ok(out)
}

// ===== One-click local import from his-sim-tools (optional, read-only JSON/INI) =====

pub(crate) fn candidate_his_sim_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(p) = std::env::var_os("HIS_SIM_DESKTOP_DATA_ROOT") {
        dirs.push(PathBuf::from(p));
    }
    #[cfg(windows)]
    {
        if let Some(base) = std::env::var_os("APPDATA") {
            let b = PathBuf::from(base);
            dirs.push(b.join("his-sim-tools"));
            dirs.push(b.join("com.huerli.his-sim-tools"));
        }
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            let b = PathBuf::from(base);
            dirs.push(b.join("his-sim-tools"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("his-sim-tools"),
            );
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                dirs.push(PathBuf::from(xdg).join("his-sim-tools"));
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            let h = PathBuf::from(home);
            dirs.push(h.join(".local/share/his-sim-tools"));
            dirs.push(h.join(".config/his-sim-tools"));
        }
    }
    // Check sibling dev directory (e.g. tool_box/his-sim-tools)
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors().take(4) {
            let sib = anc.join("his-sim-tools");
            if sib.is_dir() {
                dirs.push(sib);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors().take(6) {
            let sib = anc.join("his-sim-tools");
            if sib.is_dir() {
                dirs.push(sib);
            }
        }
    }

    let mut unique = Vec::new();
    let mut seen = HashSet::new();
    for d in dirs {
        if d.is_dir() {
            let canon = fs::canonicalize(&d).unwrap_or(d);
            if seen.insert(canon.clone()) {
                unique.push(canon);
            }
        }
    }
    unique
}

fn parse_his_config_ini(path: &Path) -> Vec<ServiceEndpoint> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let text = match std::str::from_utf8(&bytes) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(_) => encoding_rs::GB18030.decode(&bytes).0.to_string(),
    };
    let mut data: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_string();
            data.entry(section.clone()).or_default();
        } else if let Some((k, v)) = line.split_once('=') {
            data.entry(section.clone())
                .or_default()
                .insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let get = |sec: &str, key: &str| -> String {
        data.get(sec)
            .and_then(|s| s.get(key))
            .cloned()
            .unwrap_or_default()
    };
    let explicit = data.get("Endpoints").is_some_and(|s| s.contains_key("list"));
    let names: Vec<String> = if explicit {
        get("Endpoints", "list")
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        data.keys()
            .filter_map(|s| s.strip_prefix("Endpoint:").map(str::to_string))
            .collect()
    };

    let mut out = Vec::new();
    for name in names {
        let sec = format!("Endpoint:{name}");
        if !data.contains_key(&sec) {
            continue;
        }
        let url = get(&sec, "api_url");
        if url.trim().is_empty() {
            continue;
        }
        let label = get(&sec, "box_name");
        let user = get(&sec, "api_user");
        let password = if get(&sec, "inherit_api_password") == "true" {
            let p = get("Settings", "api_password");
            if p.is_empty() {
                std::env::var("DF_API_PASS").unwrap_or_default()
            } else {
                p
            }
        } else {
            get(&sec, "api_password")
        };
        out.push(ServiceEndpoint {
            preset: toolbox_endpoints::is_preset_key(&name),
            name: name.clone(),
            label: if label.is_empty() { name } else { label },
            url,
            user,
            password,
        });
    }
    out
}

fn parse_his_online_targets(path: &Path) -> Vec<OnlineSheetTarget> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Some(sources) = val["ledger_sources"].as_array() {
        for s in sources {
            let url = s["url"].as_str().unwrap_or("").trim();
            if !url.starts_with("http://") && !url.starts_with("https://") {
                continue;
            }
            let sheet_name = s["sheet_name"].as_str().unwrap_or("").trim().to_string();
            let key = format!("{url}|{sheet_name}");
            if seen.insert(key) {
                let name = s["name"].as_str().unwrap_or("").trim();
                out.push(OnlineSheetTarget {
                    id: s["id"]
                        .as_str()
                        .filter(|id| !id.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("his-{}", uuid::Uuid::new_v4())),
                    name: if name.is_empty() {
                        if sheet_name.is_empty() {
                            url.to_string()
                        } else {
                            sheet_name.clone()
                        }
                    } else {
                        name.to_string()
                    },
                    url: url.to_string(),
                    sheet_name,
                    endpoint: s["endpoint"].as_str().unwrap_or("").trim().to_string(),
                });
            }
        }
    }

    if let Some(ledgers) = val["ledgers"].as_array() {
        for l in ledgers {
            let url = l["source"].as_str().unwrap_or("").trim();
            if !url.starts_with("http://") && !url.starts_with("https://") {
                continue;
            }
            let sheet_name = l["sheet_name"].as_str().unwrap_or("").trim().to_string();
            let key = format!("{url}|{sheet_name}");
            if seen.insert(key) {
                let name = l["name"]
                    .as_str()
                    .or_else(|| l["title"].as_str())
                    .unwrap_or("")
                    .trim();
                out.push(OnlineSheetTarget {
                    id: l["id"]
                        .as_str()
                        .filter(|id| !id.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("his-{}", uuid::Uuid::new_v4())),
                    name: if name.is_empty() {
                        if sheet_name.is_empty() {
                            url.to_string()
                        } else {
                            sheet_name.clone()
                        }
                    } else {
                        name.to_string()
                    },
                    url: url.to_string(),
                    sheet_name,
                    endpoint: l["endpoint"].as_str().unwrap_or("").trim().to_string(),
                });
            }
        }
    }
    out
}

pub struct HisSimImportData {
    pub endpoints: Vec<ServiceEndpoint>,
    pub online_targets: Vec<OnlineSheetTarget>,
    pub qqdocs_openapi: Option<Value>,
    pub source_dirs: Vec<String>,
}

pub fn discover_his_sim_tools_config() -> HisSimImportData {
    let dirs = candidate_his_sim_dirs();
    let mut endpoints = Vec::new();
    let mut seen_ep = HashSet::new();
    let mut online_targets = Vec::new();
    let mut seen_target = HashSet::new();
    let mut qqdocs_openapi: Option<Value> = None;
    let mut source_dirs = Vec::new();

    for dir in dirs {
        let mut hit = false;
        let ini_path = dir.join("config.ini");
        if ini_path.is_file() {
            for ep in parse_his_config_ini(&ini_path) {
                let key = ep.name.to_ascii_lowercase();
                if seen_ep.insert(key) {
                    endpoints.push(ep);
                    hit = true;
                }
            }
        }
        let ledger_path = dir.join("online_sheet_ledger.json");
        if ledger_path.is_file() {
            for t in parse_his_online_targets(&ledger_path) {
                let key = format!("{}|{}", t.url, t.sheet_name);
                if seen_target.insert(key) {
                    online_targets.push(t);
                    hit = true;
                }
            }
        }
        if qqdocs_openapi.is_none() {
            let cfg_path = dir.join("online_sheet_config.json");
            if let Ok(raw) = fs::read_to_string(&cfg_path) {
                if let Ok(val) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) {
                    if let Some(qq) = val.get("qqdocs_openapi").filter(|v| v.is_object()) {
                        let cid = qq["clientId"].as_str().unwrap_or("").trim();
                        if !cid.is_empty() {
                            qqdocs_openapi = Some(qq.clone());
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

    HisSimImportData {
        endpoints,
        online_targets,
        qqdocs_openapi,
        source_dirs,
    }
}
