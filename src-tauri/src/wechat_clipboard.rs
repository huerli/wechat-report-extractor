use super::ChatContent;
use chrono::{Local, NaiveDate, NaiveDateTime};
use regex::Regex;
use std::sync::LazyLock;

// Desktop WeChat copies the nickname and timestamp either on one line or on
// consecutive lines. The following lines belong to that message until the next header.
static MESSAGE_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?m)^(?P<sender>[^\S\n]*\S[^\n]*?)(?:[^\S\n]+|\n[^\S\n]*)",
        r"(?P<year>[0-9]{4})[年/-](?P<month>[0-9]{1,2})[月/-](?P<day>[0-9]{1,2})日?[^\S\n]+",
        r"(?:(?P<period_before>上午|下午)[^\S\n]*)?",
        r"(?P<hour>[0-9]{1,2}):(?P<minute>[0-9]{2})(?::(?P<second>[0-9]{2}))?",
        r"(?:[^\S\n]*(?P<period_after>AM|PM|上午|下午))?[^\S\n]*$",
    ))
    .expect("微信剪贴板消息头格式有效")
});

pub fn read_chat(
    start: &str,
    end: Option<&str>,
    sender: Option<&str>,
    copy_from_wechat: bool,
) -> Result<ChatContent, String> {
    let start = parse_input_time(start).ok_or("请选择有效的开始时间。")?;
    let end = end
        .filter(|time| !time.is_empty())
        .map(|time| parse_input_time(time).ok_or("请选择有效的截止时间。"))
        .transpose()?
        .unwrap_or_else(|| Local::now().naive_local());
    if end < start {
        return Err("截止时间不能早于开始时间。".into());
    }

    let text = if copy_from_wechat {
        super::x11::copy_selection()?
    } else {
        super::super::clipboard_watch::read_clipboard_text()
            .map_err(|e| format!("{e}。请在微信中多选消息，按 Ctrl+C 复制聊天记录。"))?
    };
    filter_chat(&text, start, end, sender)
}

fn parse_input_time(value: &str) -> Option<NaiveDateTime> {
    [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(value.trim(), format).ok())
}

fn message_time(header: &regex::Captures<'_>) -> Option<NaiveDateTime> {
    let date = NaiveDate::from_ymd_opt(
        header["year"].parse().ok()?,
        header["month"].parse().ok()?,
        header["day"].parse().ok()?,
    )?;
    let mut hour: u32 = header["hour"].parse().ok()?;
    if let Some(period) = header
        .name("period_before")
        .or_else(|| header.name("period_after"))
    {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour %= 12;
        if matches!(period.as_str(), "PM" | "下午") {
            hour += 12;
        }
    }
    let second = header.name("second").map_or("00", |value| value.as_str());
    date.and_hms_opt(hour, header["minute"].parse().ok()?, second.parse().ok()?)
}

fn filter_chat(
    text: &str,
    start: NaiveDateTime,
    end: NaiveDateTime,
    sender: Option<&str>,
) -> Result<ChatContent, String> {
    let senders: Vec<_> = sender
        .unwrap_or_default()
        .split([',', '，', '、'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    if sender.is_some_and(|value| !value.trim().is_empty()) && senders.is_empty() {
        return Err("请在分隔符之间填写发送者昵称。".into());
    }

    let text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut headers = MESSAGE_HEADER.captures_iter(&text).peekable();
    let mut matching_messages = Vec::new();
    let mut unavailable_images = 0;
    let mut found_timestamp = false;
    while let Some(header) = headers.next() {
        let body_start = header.get(0).unwrap().end();
        let body_end = headers
            .peek()
            .map_or(text.len(), |next| next.get(0).unwrap().start());
        let Some(time) = message_time(&header) else {
            continue;
        };
        found_timestamp = true;
        let name = header["sender"].trim();
        if time < start || time > end || (!senders.is_empty() && !senders.contains(&name)) {
            continue;
        }

        let body = text[body_start..body_end].trim();
        match body {
            "[图片]" | "[圖片]" | "[Image]" => unavailable_images += 1,
            "" | "[表情]" | "[动画表情]" | "[语音]" | "[视频]" => {}
            _ => matching_messages.push((time, format!("{name} {}\n{body}", time.format("%F %T")))),
        }
    }

    if !found_timestamp {
        return Err("剪贴板中没有带日期和时间的微信记录。请在微信中多选消息后按 Ctrl+C，或使用「读取剪贴板」载入普通文本。".into());
    }

    matching_messages.sort_by_key(|(time, _)| *time);
    Ok(ChatContent {
        count: matching_messages.len(),
        text_blocks: matching_messages
            .into_iter()
            .map(|(_, block)| block)
            .collect(),
        unavailable_images,
    })
}
