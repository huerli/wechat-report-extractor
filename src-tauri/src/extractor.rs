use super::antigravity;
use super::image_slice::{decode_data_url, slice_image_for_vision, EncodedSlice};
use super::models::{
    sort_records_by_acquired_then_occurred, AiConfig, CodexStatus, ExtractionResult, FaultRecord,
    RuleConfig, WechatAiItem,
};
use chrono::{Datelike, Local};
use regex::Regex;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;
use uuid::Uuid;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn is_codex_cli(ai: &AiConfig) -> bool {
    ai.provider.trim() == "codex_cli"
}

fn is_agy_cli(ai: &AiConfig) -> bool {
    ai.provider.trim() == "agy_cli"
}

fn build_codex_command(bin: &str) -> Command {
    let trimmed = bin.trim();
    let program = if trimmed.is_empty() { "codex" } else { trimmed };
    #[cfg(target_os = "windows")]
    {
        let lower = program.to_ascii_lowercase();
        let mut cmd = if lower.ends_with(".exe") {
            Command::new(program)
        } else {
            let mut c = Command::new("cmd");
            c.args(["/C", program]);
            c
        };
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new(program)
    }
}

fn run_codex_exec(
    ai: &AiConfig,
    prompt: &str,
    image_paths: &[PathBuf],
) -> Result<String, String> {
    let temp_dir = std::env::temp_dir().join(format!("wre-codex-{}", Uuid::new_v4()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("创建临时目录失败：{e}"))?;
    let out_file = temp_dir.join("last_message.txt");

    let mut cmd = build_codex_command(&ai.codex_bin);
    cmd.args([
        "exec",
        "--skip-git-repo-check",
        "--sandbox",
        "read-only",
        "--output-last-message",
    ]);
    cmd.arg(&out_file);

    if !ai.codex_model.trim().is_empty() {
        cmd.args(["--model", ai.codex_model.trim()]);
    }
    for img in image_paths {
        cmd.arg("--image");
        cmd.arg(img);
    }
    cmd.arg("-");
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        let _ = fs::remove_dir_all(&temp_dir);
        format!(
            "无法启动 Codex CLI（{}）：{e}。请确认已安装 @openai/codex 并执行过 codex login。",
            ai.codex_bin.trim()
        )
    })?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }

    let output = child.wait_with_output().map_err(|e| {
        let _ = fs::remove_dir_all(&temp_dir);
        format!("等待 Codex CLI 执行失败：{e}")
    })?;

    let last_msg = fs::read_to_string(&out_file).ok().unwrap_or_default();
    let _ = fs::remove_dir_all(&temp_dir);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        let preview: String = detail.chars().take(320).collect();
        return Err(format!(
            "Codex CLI 执行失败（退出码 {}）：{}",
            output.status.code().unwrap_or(-1),
            if preview.is_empty() {
                "请检查是否已运行 codex login 完成 ChatGPT 订阅登录。"
            } else {
                &preview
            }
        ));
    }

    if !last_msg.trim().is_empty() {
        Ok(last_msg)
    } else {
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout.is_empty() {
            Err("Codex CLI 未返回任何内容。".into())
        } else {
            Ok(stdout)
        }
    }
}

pub fn check_codex_status(codex_bin: &str) -> CodexStatus {
    let mut ver_cmd = build_codex_command(codex_bin);
    ver_cmd
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let ver_out = match ver_cmd.output() {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if s.is_empty() {
                String::from_utf8_lossy(&o.stderr).trim().to_string()
            } else {
                s
            }
        }
        _ => {
            return CodexStatus {
                installed: false,
                version: String::new(),
                logged_in: false,
                detail: "未检测到 codex 命令，请先在终端运行 npm i -g @openai/codex 安装。".into(),
            };
        }
    };

    let mut status_cmd = build_codex_command(codex_bin);
    status_cmd
        .args(["login", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    match status_cmd.output() {
        Ok(o) if o.status.success() => {
            let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            let msg = if !out.is_empty() { out } else { err };
            CodexStatus {
                installed: true,
                version: ver_out,
                logged_in: true,
                detail: if msg.is_empty() {
                    "已登录 ChatGPT 订阅，可直接识图提取。".into()
                } else {
                    msg
                },
            }
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let msg = if !err.is_empty() { err } else { out };
            CodexStatus {
                installed: true,
                version: ver_out,
                logged_in: false,
                detail: if msg.is_empty() {
                    "尚未登录 ChatGPT 账号，请点击「一键登录 ChatGPT 订阅」。".into()
                } else {
                    msg
                },
            }
        }
        Err(e) => CodexStatus {
            installed: true,
            version: ver_out,
            logged_in: false,
            detail: format!("检测登录状态失败：{e}"),
        },
    }
}

pub fn launch_codex_login(codex_bin: &str) -> Result<String, String> {
    let mut cmd = build_codex_command(codex_bin);
    cmd.arg("login")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn().map_err(|e| {
        format!(
            "启动 codex login 失败（{e}）。请确认已安装 @openai/codex（npm i -g @openai/codex）。"
        )
    })?;
    Ok("已启动官方 Codex 登录流程，请在弹出的浏览器中完成 ChatGPT 账号授权，完成后点击「检测登录状态」。".into())
}

fn build_system_prompt(extra_prompt: &str) -> String {
    let today = Local::now().format("%Y-%m-%d").to_string();
    let mut prompt = format!(
        r#"你是铁路机务与调防故障报活记录提取助手。用户会提供微信群聊截图（可能是长截图切片）或微信聊天文本，请你识别并提取其中所有有效的车辆/机车故障报活记录。

当前参考日期：{today}。

请严格输出合法的 JSON 对象，不要附加任何解释或 Markdown 代码块之外的多余文字，格式如下：
{{
  "records": [
    {{
      "locomotiveNo": "机车号，保留前导零，未知留空",
      "trainNo": "车次，未知留空",
      "occurredAt": "问题发生时间，格式 YYYY-MM-DD HH:MM:SS，未知留空",
      "location": "地点，未知留空",
      "problemDescription": "完整、客观地描述故障现象，合并同一故障的多条连续描述"
    }}
  ]
}}

提取要求：
1. 每条记录仅输出上述 5 个字段。忽略无关寒暄、厂家处理意见和责任分派。
2. 同一故障在多张切片中出现时只输出一次。
3. 不猜测机车号、车次或地点。聊天发送时间不等同于故障发生时间，未说明发生时间时留空；若正文只给出时分，可结合聊天日期，缺秒填 00。"#
    );

    if !extra_prompt.trim().is_empty() {
        prompt.push_str("\n\n用户补充规则：\n");
        prompt.push_str(extra_prompt.trim());
    }
    prompt
}

fn chat_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

fn is_deepseek_api(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https" && url.host_str() == Some("api.deepseek.com")
    })
}

fn chat_completion_request(
    client: &reqwest::Client,
    ai: &AiConfig,
    url: &str,
    mut body: Value,
) -> Result<reqwest::RequestBuilder, String> {
    let key = ai.api_key.trim();
    if is_deepseek_api(url) {
        if key.is_empty() {
            return Err("请先在「模型与表格设置」中填写 DeepSeek API Key。".into());
        }
        body["thinking"] = json!({ "type": "disabled" });
    }
    let request = client.post(url).json(&body);
    Ok(if key.is_empty() {
        request
    } else {
        request.bearer_auth(key)
    })
}

async fn request_completion(
    client: &reqwest::Client,
    ai: &AiConfig,
    url: &str,
    system_prompt: &str,
    user_content: Value,
) -> Result<String, String> {
    let body = json!({
        "model": ai.model.trim(),
        "temperature": ai.temperature,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_content }
        ]
    });
    let resp = chat_completion_request(client, ai, url, body)?
        .send()
        .await
        .map_err(|e| format!("调用大模型失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let preview: String = text.chars().take(300).collect();
        return Err(format!("大模型返回错误（HTTP {status}）：{preview}"));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("模型响应 JSON 解析失败：{e}"))?;
    extract_assistant_content(&value).ok_or_else(|| "模型未返回有效文本内容。".into())
}

fn run_codex_with_slices<'a>(
    ai: &AiConfig,
    prompt: &str,
    slices: impl IntoIterator<Item = &'a EncodedSlice>,
) -> Result<String, String> {
    let dir = std::env::temp_dir().join(format!("wre-codex-imgs-{}", Uuid::new_v4()));
    fs::create_dir(&dir).map_err(|e| format!("创建临时截图目录失败：{e}"))?;
    let result = (|| {
        let mut paths = Vec::new();
        for (i, slice) in slices.into_iter().enumerate() {
            let path = dir.join(format!("slice_{}.jpg", i + 1));
            fs::write(&path, decode_data_url(&slice.data_url)?)
                .map_err(|e| format!("写入临时切片文件失败：{e}"))?;
            paths.push(path);
        }
        run_codex_exec(ai, prompt, &paths)
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

pub async fn test_ai_connection(ai: &AiConfig) -> Result<String, String> {
    if is_agy_cli(ai) {
        let ai = ai.clone();
        return tauri::async_runtime::spawn_blocking(move || {
            antigravity::usage(&ai.agy_bin)?;
            let reply = antigravity::analyze(
                &ai.agy_bin,
                &ai.agy_model,
                Duration::from_secs(ai.timeout_secs.clamp(15, 300)),
                "请只回复 OK。",
                Vec::new(),
            )?;
            Ok(format!("Antigravity CLI 连接成功：{}", reply.trim()))
        }).await.map_err(|e| format!("连接测试任务异常：{e}"))?;
    }
    if is_codex_cli(ai) {
        let ai_clone = ai.clone();
        return tauri::async_runtime::spawn_blocking(move || {
            let reply = run_codex_exec(&ai_clone, "请只回复 OK，不要输出其他内容。", &[])?;
            let model_label = if ai_clone.codex_model.trim().is_empty() {
                "订阅默认模型"
            } else {
                ai_clone.codex_model.trim()
            };
            Ok(format!(
                "Codex CLI 连接成功（{}）：{}",
                model_label,
                reply.trim()
            ))
        })
        .await
        .map_err(|e| format!("测试任务异常：{e}"))?;
    }

    if ai.base_url.trim().is_empty() || ai.model.trim().is_empty() {
        return Err("请先填写模型 Base URL 和模型名称。".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(ai.timeout_secs.clamp(10, 180)))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;

    let url = chat_completions_url(&ai.base_url);
    let body = json!({
        "model": ai.model.trim(),
        "messages": [
            { "role": "user", "content": "请回复 OK" }
        ],
        "max_tokens": 16,
        "temperature": 0
    });

    let req = chat_completion_request(&client, ai, &url, body)?;

    let resp = req
        .send()
        .await
        .map_err(|e| format!("请求模型接口失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let preview: String = text.chars().take(280).collect();
        return Err(format!("模型接口返回错误（HTTP {status}）：{preview}"));
    }

    let val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("模型响应不是有效 JSON：{e}"))?;
    let reply = extract_assistant_content(&val).unwrap_or_else(|| "连接正常".into());
    Ok(format!("连接成功（{}）：{}", ai.model.trim(), reply.trim()))
}

enum ChatPart {
    Text(String),
    Image { name: String, slice: EncodedSlice },
}

#[derive(Default)]
struct ChatBatch {
    parts: Vec<ChatPart>,
    text_bytes: usize,
    image_bytes: usize,
    images: usize,
}

fn prepare_chat_batches(
    ai: &AiConfig,
    items: Vec<WechatAiItem>,
) -> Result<Vec<ChatBatch>, String> {
    const TEXT_BYTES_PER_BATCH: usize = 18_000;
    const AGY_IMAGE_BYTES_PER_BATCH: usize = 8 * 1024 * 1024;
    let use_agy = is_agy_cli(ai);
    let images_per_batch = if use_agy { 8 } else { 4 };

    let mut batches = Vec::new();
    let mut batch = ChatBatch::default();
    for item in items {
        match item {
            WechatAiItem::Text { text } => {
                let mut text = text.trim();
                while !text.is_empty() {
                    if !batch.parts.is_empty()
                        && ((!use_agy && batch.images == images_per_batch)
                            || batch.text_bytes + text.len() > TEXT_BYTES_PER_BATCH)
                    {
                        batches.push(std::mem::take(&mut batch));
                    }
                    let mut end = text.len().min(TEXT_BYTES_PER_BATCH);
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    let (part, rest) = text.split_at(end);
                    batch.parts.push(ChatPart::Text(part.to_owned()));
                    batch.text_bytes += part.len();
                    text = rest;
                }
            }
            WechatAiItem::Image { image } => {
                let bytes = decode_data_url(&image.data_url)?;
                for slice in slice_image_for_vision(&bytes, ai.max_slice_height, ai.slice_overlap)? {
                    let image_bytes = slice.data_url.len();
                    if batch.images == images_per_batch
                        || (use_agy && batch.images > 0
                            && batch.image_bytes + image_bytes > AGY_IMAGE_BYTES_PER_BATCH)
                    {
                        batches.push(std::mem::take(&mut batch));
                    }
                    batch.parts.push(ChatPart::Image { name: image.name.clone(), slice });
                    batch.images += 1;
                    batch.image_bytes += image_bytes;
                }
            }
        }
    }
    if !batch.parts.is_empty() {
        batches.push(batch);
    }
    Ok(batches)
}

fn chat_batch_content(batch: &ChatBatch) -> (Vec<Value>, String, Vec<&EncodedSlice>) {
    let intro = "以下是按发送时间排列的微信消息和附件。结合文字与图片理解同一故障，互补字段合成一条记录，避免重复。图片标注的是发送时间，不代表故障发生时间。";
    let mut content = vec![json!({ "type": "text", "text": intro })];
    let mut prompt = String::from(intro);
    let mut slices = Vec::new();
    for part in &batch.parts {
        let text = match part {
            ChatPart::Text(text) => format!("文字消息：\n{text}"),
            ChatPart::Image { name, slice } => {
                slices.push(slice);
                format!(
                    "图片附件 {}：{name}（第 {}/{} 片，{}×{}）",
                    slices.len(), slice.index, slice.total, slice.width, slice.height
                )
            }
        };
        content.push(json!({ "type": "text", "text": text }));
        prompt.push_str("\n\n");
        prompt.push_str(&text);
        if let ChatPart::Image { slice, .. } = part {
            content.push(json!({ "type": "image_url", "image_url": { "url": slice.data_url } }));
        }
    }
    (content, prompt, slices)
}

pub async fn extract_from_wechat_ai(
    ai: AiConfig,
    items: Vec<WechatAiItem>,
    mut on_batch: impl FnMut(usize, usize),
) -> Result<ExtractionResult, String> {
    if items.is_empty() {
        return Err("请先读取一批微信消息。".into());
    }
    let has_images = items.iter().any(|item| matches!(item, WechatAiItem::Image { .. }));
    let use_agy = is_agy_cli(&ai);
    let url = chat_completions_url(&ai.base_url);
    let client = if use_agy || is_codex_cli(&ai) {
        None
    } else {
        if ai.base_url.trim().is_empty() || ai.model.trim().is_empty() {
            return Err("请先在「模型与表格设置」中配置 AI 模型。".into());
        }
        if has_images && is_deepseek_api(&url) && ai.model.trim() == "deepseek-v4-pro" {
            return Err("这批消息包含图片，请在设置中选择 DeepSeek Flash 或其他视觉模型。".into());
        }
        Some(reqwest::Client::builder()
            .timeout(Duration::from_secs(ai.timeout_secs.clamp(20, 300)))
            .build()
            .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?)
    };
    let build_ai = ai.clone();
    let batches = tauri::async_runtime::spawn_blocking(move || prepare_chat_batches(&build_ai, items))
        .await
        .map_err(|e| format!("微信分析任务异常：{e}"))??;
    if batches.is_empty() {
        return Err("本次读取没有可分析的文字或图片。".into());
    }
    let system_prompt = build_system_prompt(&ai.extra_prompt);
    let total = batches.len();
    let mut records = Vec::new();
    let mut outputs = Vec::new();
    let mut slice_count = 0;
    if use_agy {
        let bin = ai.agy_bin.clone();
        tauri::async_runtime::spawn_blocking(move || antigravity::usage(&bin))
            .await
            .map_err(|e| format!("查询 Gemini 额度失败：{e}"))??;
    }
    for (index, batch) in batches.into_iter().enumerate() {
        on_batch(index + 1, total);
        let (parts, prompt, slices) = chat_batch_content(&batch);
        slice_count += slices.len();
        let output = if use_agy {
            let ai = ai.clone();
            let instruction = system_prompt.clone();
            tauri::async_runtime::spawn_blocking(move || {
                antigravity::analyze(
                    &ai.agy_bin,
                    &ai.agy_model,
                    Duration::from_secs(ai.timeout_secs.clamp(15, 300)),
                    &instruction,
                    parts,
                )
            }).await.map_err(|e| format!("Antigravity CLI 分析任务异常：{e}"))?
        } else if let Some(client) = &client {
            let content = if slices.is_empty() { json!(prompt) } else { json!(parts) };
            request_completion(client, &ai, &url, &system_prompt, content).await
        } else {
            let ai = ai.clone();
            let prompt = format!("{system_prompt}\n\n{prompt}");
            let slices: Vec<_> = batch.parts.into_iter().filter_map(|part| match part {
                ChatPart::Image { slice, .. } => Some(slice),
                ChatPart::Text(_) => None,
            }).collect();
            tauri::async_runtime::spawn_blocking(move || run_codex_with_slices(&ai, &prompt, &slices))
                .await
                .map_err(|e| format!("Codex CLI 提取任务异常：{e}"))?
        }
        .map_err(|e| format!("第 {}/{total} 批微信图文分析失败：{e}", index + 1))?;
        records.extend(parse_records_from_model_output(&output, "wechat", "微信图文联合分析")
            .map_err(|e| format!("第 {}/{total} 批分析结果解析失败：{e}", index + 1))?);
        outputs.push(output);
    }
    let acquired_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    for rec in &mut records {
        rec.created_at = acquired_at.clone();
    }
    Ok(ExtractionResult {
        records: deduplicate_records(records),
        raw_model_output: outputs.join("\n\n---\n\n"),
        slice_count,
        mode: "AI 图文联合分析".into(),
        warnings: Vec::new(),
    })
}

fn extract_assistant_content(resp: &Value) -> Option<String> {
    let content = resp
        .get("choices")?
        .as_array()?
        .first()?
        .get("message")?
        .get("content")?;

    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    if let Some(arr) = content.as_array() {
        let joined: Vec<&str> = arr
            .iter()
            .filter_map(|part| part.get("text").and_then(|t| t.as_str()))
            .collect();
        if !joined.is_empty() {
            return Some(joined.join("\n"));
        }
    }
    None
}

fn strip_code_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .find('\n')
            .map(|idx| &rest[idx + 1..])
            .unwrap_or(rest);
        if let Some(end_idx) = after_lang.rfind("```") {
            return after_lang[..end_idx].trim().to_string();
        }
    }
    trimmed.to_string()
}

fn extract_json_slice(raw: &str) -> Option<String> {
    let cleaned = strip_code_fences(raw);
    if serde_json::from_str::<Value>(&cleaned).is_ok() {
        return Some(cleaned);
    }
    let start = cleaned.find(['{', '['])?;
    let open = cleaned.as_bytes()[start] as char;
    let close = if open == '{' { '}' } else { ']' };
    let end = cleaned.rfind(close)?;
    if end > start {
        Some(cleaned[start..=end].to_string())
    } else {
        None
    }
}

fn read_str_field(obj: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            if let Some(s) = v.as_str() {
                let t = s.trim();
                if !t.is_empty() && t != "null" && t != "无" && t != "未知" {
                    return t.to_string();
                }
            } else if v.is_number() {
                return v.to_string();
            }
        }
    }
    String::new()
}

fn parse_records_from_model_output(
    raw: &str,
    source_type: &str,
    source_name: &str,
) -> Result<Vec<FaultRecord>, String> {
    let json_text =
        extract_json_slice(raw).ok_or_else(|| "未能从模型输出中定位到 JSON 数据。".to_string())?;
    let val: Value =
        serde_json::from_str(&json_text).map_err(|e| format!("模型输出 JSON 格式异常：{e}"))?;

    let items: Vec<Value> = if let Some(arr) = val.get("records").and_then(|v| v.as_array()) {
        arr.clone()
    } else if let Some(arr) = val.as_array() {
        arr.clone()
    } else if val.is_object() {
        vec![val]
    } else {
        Vec::new()
    };

    let mut out = Vec::new();
    for item in items {
        let locomotive_no = read_str_field(&item, &["locomotiveNo", "locomotive_no", "机车号", "车号"]);
        let train_no = read_str_field(&item, &["trainNo", "train_no", "车次"]);
        let raw_time = read_str_field(
            &item,
            &["occurredAt", "occurred_at", "问题发生时间", "时间"],
        );
        let occurred_at = normalize_timestamp(&raw_time);
        let location = read_str_field(&item, &["location", "地点"]);
        let problem_description = read_str_field(
            &item,
            &["problemDescription", "problem_description", "问题详细描述", "问题描述"],
        );
        if locomotive_no.is_empty()
            && train_no.is_empty()
            && occurred_at.is_empty()
            && location.is_empty()
            && problem_description.is_empty()
        {
            continue;
        }
        out.push(FaultRecord {
            locomotive_no,
            train_no,
            occurred_at,
            location,
            problem_description,
            source_type: source_type.to_string(),
            source_name: source_name.to_string(),
            ..FaultRecord::empty()
        });
    }

    Ok(out)
}

pub fn extract_from_text_local(raw_text: &str, rules: &RuleConfig) -> Result<ExtractionResult, String> {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return Err("请先粘贴微信聊天记录文本。".into());
    }

    let blocks = split_chat_blocks(trimmed);
    let mut records: Vec<FaultRecord> = Vec::new();
    let now = Local::now();
    let mut last_date_context = now.format("%Y-%m-%d").to_string();
    let acquired_at = now.format("%Y-%m-%d %H:%M:%S").to_string();

    let custom_loco_re = if !rules.custom_locomotive_regex.trim().is_empty() {
        Regex::new(rules.custom_locomotive_regex.trim()).ok()
    } else {
        None
    };

    for block in blocks {
        let block_clean = block.trim();
        if block_clean.is_empty() {
            continue;
        }

        if let Some(d) = extract_date_only(block_clean) {
            last_date_context = d;
        }

        let locomotive_no = extract_locomotive(block_clean, custom_loco_re.as_ref());
        let train_no = extract_train_no(block_clean);
        let problem_description = clean_problem_description(block_clean);
        let occurred_at = extract_datetime_with_context(&problem_description, &last_date_context);
        let location = extract_location(block_clean);

        // 跳过纯寒暄/无车辆且过短的非报活消息
        if locomotive_no.is_empty() && train_no.is_empty() && problem_description.chars().count() < 8 {
            continue;
        }

        records.push(FaultRecord {
            locomotive_no,
            train_no,
            occurred_at,
            location,
            problem_description,
            source_type: "text".into(),
            source_name: "微信文本(离线规则)".into(),
            raw_excerpt: block_clean.chars().take(160).collect(),
            created_at: acquired_at.clone(),
            ..FaultRecord::empty()
        });
    }

    Ok(ExtractionResult {
        records: deduplicate_records(records),
        raw_model_output: String::new(),
        slice_count: 0,
        mode: "离线本地规则引擎".into(),
        warnings: Vec::new(),
    })
}

fn split_chat_blocks(text: &str) -> Vec<String> {
    // 支持空行分段、微信复制消息头（如 "张三 2025-12-30 10:30:20" 或 "张三 10:30"）以及编号列表
    let header_re = Regex::new(
        r"^[^\s:：]{1,24}\s+(?:\d{4}[-/年]\d{1,2}[-/月]\d{1,2}日?\s+)?\d{1,2}:\d{2}(?::\d{2})?\s*$",
    )
    .unwrap();
    let numbered_re = Regex::new(r"^\s*\d+[.、)）]\s*\S").unwrap();

    let mut blocks: Vec<String> = Vec::new();
    let mut current: Vec<String> = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                blocks.push(current.join("\n"));
                current.clear();
            }
            continue;
        }
        if (header_re.is_match(trimmed) || numbered_re.is_match(trimmed)) && !current.is_empty() {
            blocks.push(current.join("\n"));
            current.clear();
        }
        current.push(trimmed.to_string());
    }
    if !current.is_empty() {
        blocks.push(current.join("\n"));
    }
    blocks
}

fn extract_locomotive(text: &str, custom: Option<&Regex>) -> String {
    if let Some(re) = custom {
        if let Some(m) = re.find(text) {
            return m.as_str().trim().to_string();
        }
    }
    // A Chinese word next to the code defeats the generic \b pattern, and in
    // "DF4B-0733机车 09:00" the label pattern would otherwise pick up "09".
    let df4 = crate::platform_client::find_df4_code(text);
    let patterns = [
        r"(?:机车号|机车|车号)\s*[:：]?\s*([A-Za-z0-9\-]+)",
        r"\b((?:HXD|FXD|DF|SS|ND|CRH|CR)\d[A-Za-z0-9]?-?\d{2,5})\b",
        r"(\d{3,5})\s*(?:号机车|号车|机车)",
    ];
    for p in patterns {
        if let Ok(re) = Regex::new(p) {
            if let Some(cap) = re.captures(text) {
                if let Some(m) = cap.get(1) {
                    let m = df4.filter(|code| code.start() <= m.start()).unwrap_or(m);
                    return m.as_str().trim().to_string();
                }
            }
        }
    }
    df4.map(|code| code.as_str().to_owned()).unwrap_or_default()
}

fn extract_train_no(text: &str) -> String {
    let patterns = [
        r"车次\s*[:：]?\s*([A-Za-z0-9\u4e00-\u9fa5]+)",
        r"\b([GDCZTKYL]\d{1,5})\b",
        r"(\d{3,6})\s*次",
        r"(调\d{1,3})",
    ];
    for p in patterns {
        if let Ok(re) = Regex::new(p) {
            if let Some(cap) = re.captures(text) {
                if let Some(m) = cap.get(1) {
                    return m.as_str().trim().to_string();
                }
            }
        }
    }
    String::new()
}

fn extract_location(text: &str) -> String {
    if let Some(v) = extract_labeled_value(text, &["地点", "位置", "车站", "站场"]) {
        return v;
    }
    if let Ok(re) = Regex::new(
        r"([\u4e00-\u9fa5]{2,8}(?:[一二三四五六]?场\d{1,3}道|站\d{1,3}道|站|南站|北站|东站|西站|编组站|机务段|折返段|运用车间|货运车间|调车场|股道|区间))",
    ) {
        if let Some(cap) = re.captures(text) {
            if let Some(m) = cap.get(1) {
                return m.as_str().trim().to_string();
            }
        }
    }
    String::new()
}

fn extract_labeled_value(text: &str, labels: &[&str]) -> Option<String> {
    for label in labels {
        let pat = format!(r"{label}\s*[:：]\s*([^\n；;]+)");
        if let Ok(re) = Regex::new(&pat) {
            if let Some(cap) = re.captures(text) {
                if let Some(m) = cap.get(1) {
                    let val = m.as_str().trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

fn clean_problem_description(block: &str) -> String {
    let header_re = Regex::new(
        r"^[^\s:：]{1,24}\s+(?:\d{4}[-/年]\d{1,2}[-/月]\d{1,2}日?\s+)?\d{1,2}:\d{2}(?::\d{2})?\s*$",
    )
    .unwrap();
    let other_field = Regex::new(
        r"^(?:设备版本|软件版本|版本号|问题类型|故障类型|厂家原因分析及处理意见|厂家原因分析|原因分析|处理意见|责任人|负责人|处理情况|处理结果|当前状态)\s*[:：]",
    )
    .unwrap();
    let lines: Vec<&str> = block
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !header_re.is_match(l) && !other_field.is_match(l))
        .collect();
    lines.join(" ")
}

fn extract_date_only(text: &str) -> Option<String> {
    let ymd = Regex::new(r"(\d{4})[-/年](\d{1,2})[-/月](\d{1,2})").unwrap();
    if let Some(c) = ymd.captures(text) {
        let y: u32 = c[1].parse().ok()?;
        let m: u32 = c[2].parse().ok()?;
        let d: u32 = c[3].parse().ok()?;
        return Some(format!("{y:04}-{m:02}-{d:02}"));
    }
    let md = Regex::new(r"(\d{1,2})月(\d{1,2})日").unwrap();
    if let Some(c) = md.captures(text) {
        let y = Local::now().year();
        let m: u32 = c[1].parse().ok()?;
        let d: u32 = c[2].parse().ok()?;
        return Some(format!("{y:04}-{m:02}-{d:02}"));
    }
    None
}

fn extract_datetime_with_context(text: &str, date_ctx: &str) -> String {
    let full =
        Regex::new(r"(\d{4})[-/年](\d{1,2})[-/月](\d{1,2})日?\s+(\d{1,2}):(\d{2})(?::(\d{2}))?")
            .unwrap();
    if let Some(c) = full.captures(text) {
        let y: u32 = c[1].parse().unwrap_or(2025);
        let mo: u32 = c[2].parse().unwrap_or(1);
        let d: u32 = c[3].parse().unwrap_or(1);
        let h: u32 = c[4].parse().unwrap_or(0);
        let mi: u32 = c[5].parse().unwrap_or(0);
        let s: u32 = c.get(6).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        return format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}");
    }

    let md_hm = Regex::new(r"(\d{1,2})[-/月](\d{1,2})日?\s+(\d{1,2}):(\d{2})(?::(\d{2}))?").unwrap();
    if let Some(c) = md_hm.captures(text) {
        let y = Local::now().year();
        let mo: u32 = c[1].parse().unwrap_or(1);
        let d: u32 = c[2].parse().unwrap_or(1);
        let h: u32 = c[3].parse().unwrap_or(0);
        let mi: u32 = c[4].parse().unwrap_or(0);
        let s: u32 = c.get(5).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        return format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}");
    }

    let hm = Regex::new(r"\b(\d{1,2}):(\d{2})(?::(\d{2}))?\b").unwrap();
    if let Some(c) = hm.captures(text) {
        let h: u32 = c[1].parse().unwrap_or(0);
        let mi: u32 = c[2].parse().unwrap_or(0);
        let s: u32 = c.get(3).and_then(|v| v.as_str().parse().ok()).unwrap_or(0);
        return format!("{date_ctx} {h:02}:{mi:02}:{s:02}");
    }

    String::new()
}

fn normalize_timestamp(raw: &str) -> String {
    let today = Local::now().format("%Y-%m-%d").to_string();
    extract_datetime_with_context(raw.trim(), &today)
}

fn deduplicate_records(records: Vec<FaultRecord>) -> Vec<FaultRecord> {
    let mut out: Vec<FaultRecord> = Vec::new();
    for mut rec in records {
        if let Some(code) = crate::platform_client::normalize_df4(&rec.locomotive_no) {
            rec.locomotive_no = code;
        }
        let key_loco = crate::platform_client::loco_match_key(&rec.locomotive_no);
        let key_time = rec.occurred_at.trim().to_string();
        let key_desc: String = rec.problem_description.trim().chars().take(24).collect();
        let is_dup = out.iter().any(|existing| {
            let e_loco = crate::platform_client::loco_match_key(&existing.locomotive_no);
            let e_desc: String = existing
                .problem_description
                .trim()
                .chars()
                .take(24)
                .collect();
            !key_desc.is_empty()
                && e_loco == key_loco
                && existing.occurred_at.trim() == key_time
                && e_desc == key_desc
                && (!key_time.is_empty()
                    || (existing.train_no.trim() == rec.train_no.trim()
                        && existing.location.trim() == rec.location.trim()))
        });
        if !is_dup {
            out.push(rec);
        }
    }
    sort_records_by_acquired_then_occurred(&mut out);
    out
}
