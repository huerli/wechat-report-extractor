use crate::image_slice::{decode_data_url, slice_image_for_vision};
use crate::models::{AiConfig, CodexStatus, ExtractionResult, FaultRecord, ImageInput, RuleConfig};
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
      "locomotiveNo": "机车号（如 HXD3C-0123、DF4D-1234、0123 等，未知留空）",
      "deviceVersion": "设备版本（如 V2.3.1、STP-V3 等，未知留空）",
      "trainNo": "车次（如 K123、21004、调1 等，未知留空）",
      "occurredAt": "问题发生时间，严格格式 YYYY-MM-DD HH:MM:SS（如 2025-12-30 10:30:20；若截图仅显示时分，结合聊天日期栏或当前日期补全，秒未知补 00）",
      "location": "地点（车站、股道、调车场、区间、机务段等，未知留空）",
      "problemDescription": "问题详细描述（完整、客观还原报活故障现象，合并同一故障的多条连续消息）",
      "problemType": "问题类型（如 通信故障、定位异常、车载主机、显示终端、调防报警、传感器、供电异常、软件故障、制动接口、其他，按内容归纳）",
      "vendorAnalysis": "厂家原因分析及处理意见（若群内有厂家回复分析则提取，否则留空）",
      "owner": "责任人（若群内明确指派或提及则提取，否则留空）",
      "handlingStatus": "处理情况（如 已恢复、待处理、已更换模块、跟踪观察等，若未提及可留空）",
      "rawExcerpt": "该条记录对应的核心原始聊天摘录（简要）"
    }}
  ]
}}

提取要求：
1. 忽略无关寒暄、收到、表情包、单纯的“好的”等非报活消息；如果同一故障由报活消息和后续厂家回复/处理结果组成，请合并到同一条记录的对应字段中。
2. 如果多张切片因为重叠区域出现了同一条故障记录，请只输出一条，不要重复。
3. 严禁编造聊天中不存在的机车号、车次或原因分析，未提及字段统一输出空字符串 ""。
4. occurredAt 必须尽量标准化为 YYYY-MM-DD HH:MM:SS。"#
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

pub async fn test_ai_connection(ai: &AiConfig) -> Result<String, String> {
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

    let mut req = client.post(&url).json(&body);
    if !ai.api_key.trim().is_empty() {
        req = req.bearer_auth(ai.api_key.trim());
    }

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

fn extract_from_images_codex(
    ai: &AiConfig,
    rules: &RuleConfig,
    images: &[ImageInput],
) -> Result<ExtractionResult, String> {
    let mut all_slices: Vec<(String, crate::image_slice::EncodedSlice)> = Vec::new();
    for img in images {
        let raw_bytes = decode_data_url(&img.data_url)?;
        let slices = slice_image_for_vision(&raw_bytes, ai.max_slice_height, ai.slice_overlap)?;
        for s in slices {
            all_slices.push((img.name.clone(), s));
        }
    }

    let total_slices = all_slices.len();
    let system_prompt = build_system_prompt(&ai.extra_prompt);
    let mut extracted: Vec<FaultRecord> = Vec::new();
    let mut raw_outputs: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for (batch_idx, chunk) in all_slices.chunks(4).enumerate() {
        let batch_dir = std::env::temp_dir().join(format!("wre-codex-imgs-{}", Uuid::new_v4()));
        fs::create_dir_all(&batch_dir).map_err(|e| format!("创建临时截图目录失败：{e}"))?;

        let mut img_paths: Vec<PathBuf> = Vec::with_capacity(chunk.len());
        let mut slice_desc_lines: Vec<String> = Vec::with_capacity(chunk.len());
        let mut write_err: Option<String> = None;

        for (i, (name, slice)) in chunk.iter().enumerate() {
            match decode_data_url(&slice.data_url) {
                Ok(bytes) => {
                    let path = batch_dir.join(format!("slice_{}.jpg", i + 1));
                    if let Err(e) = fs::write(&path, bytes) {
                        write_err = Some(format!("写入临时切片文件失败：{e}"));
                        break;
                    }
                    img_paths.push(path);
                    slice_desc_lines.push(format!(
                        "- 图 {}：{}（第 {}/{} 片，{}x{}）",
                        i + 1,
                        name,
                        slice.index,
                        slice.total,
                        slice.width,
                        slice.height
                    ));
                }
                Err(e) => {
                    write_err = Some(e);
                    break;
                }
            }
        }

        if let Some(err) = write_err {
            let _ = fs::remove_dir_all(&batch_dir);
            return Err(err);
        }

        let prompt = format!(
            "{system_prompt}\n\n请仔细查看附带的 {} 张微信报活群聊截图切片（按从上到下顺序排列），提取所有故障报活记录并严格按要求输出 JSON：\n{}",
            chunk.len(),
            slice_desc_lines.join("\n")
        );

        let exec_res = run_codex_exec(ai, &prompt, &img_paths);
        let _ = fs::remove_dir_all(&batch_dir);

        let content = exec_res?;
        raw_outputs.push(content.clone());

        let source_label = chunk
            .first()
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| "微信截图".into());
        match parse_records_from_model_output(&content, "screenshot", &source_label, rules) {
            Ok(mut recs) => extracted.append(&mut recs),
            Err(err) => warnings.push(format!("第 {} 批解析告警：{err}", batch_idx + 1)),
        }
    }

    let model_label = if ai.codex_model.trim().is_empty() {
        "ChatGPT 订阅默认模型"
    } else {
        ai.codex_model.trim()
    };

    Ok(ExtractionResult {
        records: deduplicate_records(extracted),
        raw_model_output: raw_outputs.join("\n\n---\n\n"),
        slice_count: total_slices,
        mode: format!("Codex CLI 视觉提取（{model_label}）"),
        warnings,
    })
}

pub async fn extract_from_images_ai(
    ai: &AiConfig,
    rules: &RuleConfig,
    images: &[ImageInput],
) -> Result<ExtractionResult, String> {
    if images.is_empty() {
        return Err("请先添加至少一张微信截图。".into());
    }
    if is_codex_cli(ai) {
        let ai_clone = ai.clone();
        let rules_clone = rules.clone();
        let images_clone = images.to_vec();
        return tauri::async_runtime::spawn_blocking(move || {
            extract_from_images_codex(&ai_clone, &rules_clone, &images_clone)
        })
        .await
        .map_err(|e| format!("Codex CLI 提取任务异常：{e}"))?;
    }
    if ai.base_url.trim().is_empty() || ai.model.trim().is_empty() {
        return Err("请先在「模型与表格设置」中配置视觉大模型 Base URL 与模型名称。".into());
    }

    let mut all_slices: Vec<(String, crate::image_slice::EncodedSlice)> = Vec::new();
    for img in images {
        let raw_bytes = decode_data_url(&img.data_url)?;
        let slices = slice_image_for_vision(&raw_bytes, ai.max_slice_height, ai.slice_overlap)?;
        for s in slices {
            all_slices.push((img.name.clone(), s));
        }
    }

    let total_slices = all_slices.len();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(ai.timeout_secs.clamp(20, 300)))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;

    let url = chat_completions_url(&ai.base_url);
    let system_prompt = build_system_prompt(&ai.extra_prompt);

    let mut extracted: Vec<FaultRecord> = Vec::new();
    let mut raw_outputs: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // 每批最多发送 4 张切片，兼顾上下文连续性与视觉清晰度
    for (batch_idx, chunk) in all_slices.chunks(4).enumerate() {
        let mut content_parts: Vec<Value> = Vec::new();
        let source_names: Vec<String> = chunk.iter().map(|(n, _)| n.clone()).collect();
        content_parts.push(json!({
            "type": "text",
            "text": format!(
                "以下为第 {} 批微信报活群聊截图（共 {} 张切片，按从上到下顺序排列），请提取所有故障报活记录并按要求输出 JSON：",
                batch_idx + 1,
                chunk.len()
            )
        }));

        for (name, slice) in chunk {
            content_parts.push(json!({
                "type": "text",
                "text": format!("截图：{name}（第 {}/{} 片，{}x{}）", slice.index, slice.total, slice.width, slice.height)
            }));
            content_parts.push(json!({
                "type": "image_url",
                "image_url": {
                    "url": slice.data_url
                }
            }));
        }

        let body = json!({
            "model": ai.model.trim(),
            "temperature": ai.temperature,
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": content_parts }
            ]
        });

        let mut req = client.post(&url).json(&body);
        if !ai.api_key.trim().is_empty() {
            req = req.bearer_auth(ai.api_key.trim());
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("调用视觉大模型失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let preview: String = text.chars().take(300).collect();
            return Err(format!("视觉大模型返回错误（HTTP {status}）：{preview}"));
        }

        let val: Value = serde_json::from_str(&text)
            .map_err(|e| format!("模型响应 JSON 解析失败：{e}"))?;
        let content = extract_assistant_content(&val)
            .ok_or_else(|| "模型未返回有效文本内容。".to_string())?;
        raw_outputs.push(content.clone());

        let source_label = source_names.first().cloned().unwrap_or_else(|| "微信截图".into());
        match parse_records_from_model_output(&content, "screenshot", &source_label, rules) {
            Ok(mut recs) => extracted.append(&mut recs),
            Err(err) => warnings.push(format!("第 {} 批解析告警：{err}", batch_idx + 1)),
        }
    }

    let deduped = deduplicate_records(extracted);
    Ok(ExtractionResult {
        records: deduped,
        raw_model_output: raw_outputs.join("\n\n---\n\n"),
        slice_count: total_slices,
        mode: format!("AI 视觉提取（{}）", ai.model.trim()),
        warnings,
    })
}

pub async fn extract_from_text_ai(
    ai: &AiConfig,
    rules: &RuleConfig,
    raw_text: &str,
) -> Result<ExtractionResult, String> {
    if raw_text.trim().is_empty() {
        return Err("请先粘贴微信聊天记录文本。".into());
    }
    if is_codex_cli(ai) {
        let ai_clone = ai.clone();
        let rules_clone = rules.clone();
        let text_owned = raw_text.trim().to_string();
        return tauri::async_runtime::spawn_blocking(move || {
            let prompt = format!(
                "{}\n\n以下是复制自微信群的聊天记录，请提取所有故障报活记录：\n\n{}",
                build_system_prompt(&ai_clone.extra_prompt),
                text_owned
            );
            let content = run_codex_exec(&ai_clone, &prompt, &[])?;
            let recs = parse_records_from_model_output(
                &content,
                "text",
                "微信文本(Codex CLI)",
                &rules_clone,
            )?;
            Ok(ExtractionResult {
                records: deduplicate_records(recs),
                raw_model_output: content,
                slice_count: 0,
                mode: "Codex CLI 文本提取（ChatGPT 订阅）".into(),
                warnings: Vec::new(),
            })
        })
        .await
        .map_err(|e| format!("Codex CLI 提取任务异常：{e}"))?;
    }
    if ai.base_url.trim().is_empty() || ai.model.trim().is_empty() {
        return Err("请先在「模型与表格设置」中配置大模型 Base URL 与模型名称。".into());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(ai.timeout_secs.clamp(20, 300)))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;

    let url = chat_completions_url(&ai.base_url);
    let system_prompt = build_system_prompt(&ai.extra_prompt);

    let body = json!({
        "model": ai.model.trim(),
        "temperature": ai.temperature,
        "messages": [
            { "role": "system", "content": system_prompt },
            {
                "role": "user",
                "content": format!("以下是复制自微信群的聊天记录，请提取所有故障报活记录：\n\n{}", raw_text.trim())
            }
        ]
    });

    let mut req = client.post(&url).json(&body);
    if !ai.api_key.trim().is_empty() {
        req = req.bearer_auth(ai.api_key.trim());
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("调用大模型失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let preview: String = text.chars().take(300).collect();
        return Err(format!("大模型返回错误（HTTP {status}）：{preview}"));
    }

    let val: Value = serde_json::from_str(&text)
        .map_err(|e| format!("模型响应 JSON 解析失败：{e}"))?;
    let content = extract_assistant_content(&val)
        .ok_or_else(|| "模型未返回有效文本内容。".to_string())?;
    let recs = parse_records_from_model_output(&content, "text", "微信文本(AI)", rules)?;

    Ok(ExtractionResult {
        records: deduplicate_records(recs),
        raw_model_output: content,
        slice_count: 0,
        mode: format!("AI 文本提取（{}）", ai.model.trim()),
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
    rules: &RuleConfig,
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

    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut out = Vec::new();
    for item in items {
        let locomotive_no = read_str_field(&item, &["locomotiveNo", "locomotive_no", "机车号"]);
        let mut device_version =
            read_str_field(&item, &["deviceVersion", "device_version", "设备版本"]);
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
        let mut problem_type = read_str_field(&item, &["problemType", "problem_type", "问题类型"]);
        let vendor_analysis = read_str_field(
            &item,
            &[
                "vendorAnalysis",
                "vendor_analysis",
                "厂家原因分析及处理意见",
                "原因分析",
            ],
        );
        let mut owner = read_str_field(&item, &["owner", "责任人"]);
        let mut handling_status =
            read_str_field(&item, &["handlingStatus", "handling_status", "处理情况"]);
        let raw_excerpt = read_str_field(&item, &["rawExcerpt", "raw_excerpt"]);

        if locomotive_no.is_empty() && problem_description.is_empty() {
            continue;
        }
        if device_version.is_empty() && !rules.default_device_version.trim().is_empty() {
            device_version = rules.default_device_version.trim().to_string();
        }
        if owner.is_empty() && !rules.default_owner.trim().is_empty() {
            owner = rules.default_owner.trim().to_string();
        }
        if handling_status.is_empty() && !rules.default_handling_status.trim().is_empty() {
            handling_status = rules.default_handling_status.trim().to_string();
        }
        if problem_type.is_empty() && !problem_description.is_empty() {
            problem_type = classify_problem_type(&problem_description);
        }

        out.push(FaultRecord {
            id: Uuid::new_v4().to_string(),
            locomotive_no,
            device_version,
            train_no,
            occurred_at,
            location,
            problem_description,
            problem_type,
            vendor_analysis,
            owner,
            handling_status,
            source_type: source_type.to_string(),
            source_name: source_name.to_string(),
            raw_excerpt,
            synced: false,
            created_at: now.clone(),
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
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut records: Vec<FaultRecord> = Vec::new();
    let mut last_date_context = Local::now().format("%Y-%m-%d").to_string();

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
        let device_version = extract_device_version(block_clean)
            .unwrap_or_else(|| rules.default_device_version.trim().to_string());
        let occurred_at = extract_datetime_with_context(block_clean, &last_date_context);
        let location = extract_location(block_clean);
        let vendor_analysis = extract_labeled_value(
            block_clean,
            &["厂家原因分析及处理意见", "厂家原因分析", "原因分析", "处理意见"],
        );
        let owner = extract_labeled_value(block_clean, &["责任人", "负责人"])
            .or_else(|| {
                let d = rules.default_owner.trim();
                if d.is_empty() {
                    None
                } else {
                    Some(d.to_string())
                }
            })
            .unwrap_or_default();
        let handling_status = extract_labeled_value(block_clean, &["处理情况", "处理结果", "当前状态"])
            .or_else(|| infer_handling_status(block_clean))
            .unwrap_or_else(|| rules.default_handling_status.trim().to_string());

        let problem_description = clean_problem_description(block_clean);
        let problem_type = extract_labeled_value(block_clean, &["问题类型", "故障类型"])
            .unwrap_or_else(|| classify_problem_type(&problem_description));

        // 跳过纯寒暄/无车辆且过短的非报活消息
        if locomotive_no.is_empty() && train_no.is_empty() && problem_description.chars().count() < 8 {
            continue;
        }

        records.push(FaultRecord {
            id: Uuid::new_v4().to_string(),
            locomotive_no,
            device_version,
            train_no,
            occurred_at,
            location,
            problem_description,
            problem_type,
            vendor_analysis: vendor_analysis.unwrap_or_default(),
            owner,
            handling_status,
            source_type: "text".into(),
            source_name: "微信文本(离线规则)".into(),
            raw_excerpt: block_clean.chars().take(160).collect(),
            synced: false,
            created_at: now.clone(),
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
    let patterns = [
        r"(?:机车号|机车|车号)\s*[:：]?\s*([A-Za-z0-9\-]+)",
        r"\b((?:HXD|FXD|DF|SS|ND|CRH|CR)\d[A-Za-z0-9]?-?\d{2,5})\b",
        r"(\d{3,5})\s*(?:号机车|号车|机车)",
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

fn extract_device_version(text: &str) -> Option<String> {
    let patterns = [
        r"(?:设备版本|软件版本|版本号|版本)\s*[:：]?\s*([A-Za-z0-9._\-]+)",
        r"\b([Vv]\d+\.\d+(?:\.\d+)*)\b",
    ];
    for p in patterns {
        if let Ok(re) = Regex::new(p) {
            if let Some(cap) = re.captures(text) {
                if let Some(m) = cap.get(1) {
                    return Some(m.as_str().trim().to_string());
                }
            }
        }
    }
    None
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

fn infer_handling_status(text: &str) -> Option<String> {
    for (kw, status) in [
        ("已恢复", "已恢复"),
        ("已解决", "已解决"),
        ("已处理", "已处理"),
        ("已更换", "已更换处理"),
        ("重启正常", "重启后恢复"),
        ("待处理", "待处理"),
        ("待排查", "待排查"),
    ] {
        if text.contains(kw) {
            return Some(status.to_string());
        }
    }
    None
}

fn clean_problem_description(block: &str) -> String {
    let header_re = Regex::new(
        r"^[^\s:：]{1,24}\s+(?:\d{4}[-/年]\d{1,2}[-/月]\d{1,2}日?\s+)?\d{1,2}:\d{2}(?::\d{2})?\s*$",
    )
    .unwrap();
    let lines: Vec<&str> = block
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !header_re.is_match(l))
        .collect();
    if lines.is_empty() {
        block.trim().to_string()
    } else {
        lines.join(" ")
    }
}

fn classify_problem_type(desc: &str) -> String {
    let rules: [(&[&str], &str); 9] = [
        (&["通信", "断网", "离线", "丢包", "信号中断", "4G", "无线"], "通信故障"),
        (&["定位", "GPS", "北斗", "漂移", "丢星", "卫星"], "定位异常"),
        (&["黑屏", "花屏", "白屏", "死机", "卡顿", "触摸", "显示屏", "DMI"], "显示终端"),
        (&["主机", "重启", "板卡", "死机", "蓝屏", "启动失败"], "车载主机"),
        (&["报警", "误报", "漏报", "调防", "站防", "越界", "防冒", "防溜"], "调防报警"),
        (&["传感器", "测速", "压力", "速度异常"], "传感器故障"),
        (&["制动", "排风", "常用", "紧急制动", "放风"], "制动接口"),
        (&["电源", "断电", "电压", "供电", "保险"], "供电异常"),
        (&["软件", "升级", "版本", "崩溃", "弹窗", "报错"], "软件故障"),
    ];
    for (keywords, label) in rules {
        if keywords.iter().any(|kw| desc.contains(kw)) {
            return label.to_string();
        }
    }
    "其他".to_string()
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

    format!("{date_ctx} 00:00:00")
}

pub fn normalize_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    }
    let today = Local::now().format("%Y-%m-%d").to_string();
    extract_datetime_with_context(trimmed, &today)
}

fn deduplicate_records(records: Vec<FaultRecord>) -> Vec<FaultRecord> {
    let mut out: Vec<FaultRecord> = Vec::new();
    for rec in records {
        let key_loco = rec.locomotive_no.trim().to_uppercase();
        let key_time = rec.occurred_at.trim().to_string();
        let key_desc: String = rec.problem_description.trim().chars().take(24).collect();
        let is_dup = out.iter().any(|existing| {
            let e_loco = existing.locomotive_no.trim().to_uppercase();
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
        });
        if !is_dup {
            out.push(rec);
        }
    }
    out
}
