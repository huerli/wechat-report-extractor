//! The bot can supply counts, never a destination, arbitrary text or a sheet task.
use super::{CliError, CliResult};
use serde_json::Value;
use std::path::Path;

pub(super) fn run(args: &[String], dir: Option<&Path>) -> CliResult<Value> {
    if dir.is_some()
        || args.len() != 1
        || !matches!(args[0].as_str(), "--check" | "--dry-run" | "--send")
    {
        return Err(CliError::usage(
            "wechat-notify 只接受 --check、--dry-run 或 --send，不支持 --data-dir。",
        ));
    }
    #[cfg(windows)]
    return windows::run(&args[0]);
    #[cfg(not(windows))]
    Err(CliError::runtime("个人报活通知需要 Windows 桌面微信。"))
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::{storage::default_local_data_dir, wechatauto};
    use chrono::{Datelike, Duration, FixedOffset, NaiveDateTime, Timelike, Utc};
    use serde::Deserialize;
    use serde_json::json;
    use std::{
        fs,
        io::{self, Read, Write},
    };

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Summary {
        from: String,
        to: String,
        verified: Value,
        added: Value,
        duplicate: Value,
        written: Value,
        review: Value,
        issues: Vec<String>,
    }

    fn count(v: &Value) -> CliResult<String> {
        if v.is_null() {
            return Ok("未确认".into());
        }
        v.as_u64()
            .filter(|n| *n <= 999_999)
            .map(|n| n.to_string())
            .ok_or_else(|| CliError::usage("统计值须为非负整数或 null。"))
    }

    fn now() -> NaiveDateTime {
        Utc::now()
            .with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
            .naive_local()
    }

    fn summary(send: bool) -> CliResult<(String, String)> {
        let mut bytes = Vec::new();
        io::stdin()
            .take(4097)
            .read_to_end(&mut bytes)
            .map_err(|_| CliError::usage("无法读取统计。"))?;
        if bytes.len() > 4096 {
            return Err(CliError::usage("统计过长。"));
        }
        let s: Summary = serde_json::from_slice(&bytes)
            .map_err(|_| CliError::usage("请按说明传入完整的报活统计 JSON。"))?;
        let parse = |s: &str| {
            NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M")
                .map_err(|_| CliError::usage("时段使用北京时间 YYYY-MM-DDTHH:MM。"))
        };
        let (from, to) = (parse(&s.from)?, parse(&s.to)?);
        let valid = if to.weekday().number_from_monday() <= 5 {
            matches!(to.hour(), 12 | 20)
        } else {
            to.hour() == 23
        };
        let slot = to.format("%Y-%m-%dT%H").to_string();
        let current = now();
        if !valid
            || from >= to
            || (send && (to > current || current.format("%Y-%m-%dT%H").to_string() != slot))
        {
            return Err(CliError::usage(
                "非有效报活时段或时段与当前轮次不符，未发送。",
            ));
        }
        let mut notes = Vec::new();
        for issue in &s.issues {
            let note = match issue.as_str() {
                "read" => "读取异常",
                "coverage" => "时段可能遗漏",
                "image" => "图片缺失或识别异常",
                "verify" => "核实异常",
                "dedup" => "查重不完整",
                "target" => "目标不符",
                "preflight" => "预检未通过",
                "save" => "入库异常",
                "write" => "写表异常",
                "readback" => "回读未确认",
                "timeout" => "超时",
                "other" => "处理异常",
                _ => return Err(CliError::usage("异常只能用预设类别。")),
            };
            if !notes.contains(&note) {
                notes.push(note);
            }
        }
        let fields = [&s.verified, &s.added, &s.duplicate, &s.written, &s.review];
        if notes.is_empty() && fields.iter().any(|v| v.is_null()) {
            return Err(CliError::usage("有未确认统计时请说明异常类别。"));
        }
        let issue = if notes.is_empty() {
            "无".to_string()
        } else {
            notes.join("、")
        };
        let message = format!(
            "报活 {} 至 {}（北京）｜核实{}，新增{}，重复{}，实写{}，待复核{}。异常：{}",
            from.format("%Y-%m-%d %H:%M"),
            to.format("%Y-%m-%d %H:%M"),
            count(&s.verified)?,
            count(&s.added)?,
            count(&s.duplicate)?,
            count(&s.written)?,
            count(&s.review)?,
            issue
        );
        Ok((slot, message))
    }

    pub(super) fn run(action: &str) -> CliResult<Value> {
        let send = action == "--send";
        let (slot, message) = if action == "--check" {
            (String::new(), String::new())
        } else {
            summary(send)?
        };
        let root = default_local_data_dir().join("report-notify");
        let recipient = fs::read(root.join("recipient.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v["wechatId"].is_string() && v["binding"].is_string())
            .ok_or_else(|| CliError::runtime("缺少本机通知绑定，未发送。"))?;

        // Reserve before starting the bridge. A crash (including an empty file)
        // must never release the slot for a second attempt.
        let mut receipt = if send {
            let path = root.join(format!("{slot}.status"));
            let mut file = match fs::File::create_new(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let status = fs::read_to_string(path).unwrap_or_default();
                    return match status.as_str() {
                        "pending\nsent\n" => {
                            Ok(json!({"status":"duplicate","previous":"sent","slot":slot}))
                        }
                        "pending\nblocked\n" => Err(CliError::runtime("本时段已拦截，未重发。")),
                        _ => Err(CliError::runtime("本时段有未确认的发送记录，禁止重试。")),
                    };
                }
                Err(_) => return Err(CliError::runtime("无法保存通知状态，未发送。")),
            };
            file.write_all(b"pending\n")
                .and_then(|_| file.sync_all())
                .map_err(|_| CliError::runtime("无法锁定通知时段，未发送。"))?;
            Some(file)
        } else {
            None
        };

        let request = json!({"recipient":recipient,"slot":slot,"send":send,"message":message});
        let outcome = wechatauto::send_report_notification(&request);
        if let Some(file) = receipt.as_mut() {
            let state = match outcome {
                "sent" => "sent",
                "unknown" => "unknown",
                _ => "blocked",
            };
            writeln!(file, "{state}")
                .and_then(|_| file.sync_all())
                .map_err(|_| CliError::runtime("通知状态落盘失败，禁止重试。"))?;
            // Even if cleaning up fails, keep the current and previous slots.
            if let Ok(entries) = fs::read_dir(&root) {
                for item in entries.flatten() {
                    let path = item.path();
                    if path.extension().is_some_and(|ext| ext == "status") {
                        if let Some(then) =
                            path.file_stem().and_then(|s| s.to_str()).and_then(|s| {
                                NaiveDateTime::parse_from_str(&format!("{s}:00"), "%Y-%m-%dT%H:%M")
                                    .ok()
                            })
                        {
                            if then < now() - Duration::days(90) {
                                let _ = fs::remove_file(path);
                            }
                        }
                    }
                }
            }
        }
        match outcome {
            "checked" if !send => {
                Ok(json!({"status":"checked","recipientVerified":true,"preview":message}))
            }
            "sent" if send => Ok(json!({"status":"sent","recipientVerified":true,"slot":slot})),
            "recipient" => Err(CliError::runtime(
                "微信号、账号绑定或唯一个人会话未通过核实，未发送。",
            )),
            "window" => Err(CliError::runtime(
                "无法确认微信窗口、会话或输入框，未发送。",
            )),
            "dependency" => Err(CliError::runtime("本机微信通知环境不可用，未发送。")),
            _ => Err(CliError::runtime(
                "微信发送结果未确认，请核对会话，禁止重试。",
            )),
        }
    }
}
