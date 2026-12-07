use crate::models::{FaultRecord, TencentDocsConfig, TENCENT_HEADERS};
use serde_json::json;
use std::time::Duration;

fn escape_tsv_cell(raw: &str) -> String {
    let clean = raw.replace("\r\n", "\n").replace('\r', "\n");
    if clean.contains('\t') || clean.contains('\n') || clean.contains('"') {
        format!("\"{}\"", clean.replace('"', "\"\""))
    } else {
        clean
    }
}

fn escape_csv_cell(raw: &str) -> String {
    let clean = raw.replace("\r\n", "\n").replace('\r', "\n");
    if clean.contains(',') || clean.contains('\n') || clean.contains('"') {
        format!("\"{}\"", clean.replace('"', "\"\""))
    } else {
        clean
    }
}

pub fn format_tencent_tsv(
    records: &[FaultRecord],
    include_header: bool,
    prepend_empty_seq_col: bool,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    if include_header {
        let mut cols: Vec<String> = Vec::with_capacity(11);
        if prepend_empty_seq_col {
            cols.push("序号".into());
        }
        for h in TENCENT_HEADERS {
            cols.push(escape_tsv_cell(h));
        }
        lines.push(cols.join("\t"));
    }

    for rec in records {
        let cells = rec.to_tencent_cells();
        let mut cols: Vec<String> = Vec::with_capacity(11);
        if prepend_empty_seq_col {
            cols.push(String::new());
        }
        for c in cells {
            cols.push(escape_tsv_cell(&c));
        }
        lines.push(cols.join("\t"));
    }

    lines.join("\n")
}

pub fn format_csv_utf8_bom(records: &[FaultRecord]) -> String {
    let mut lines: Vec<String> = Vec::with_capacity(records.len() + 1);
    let header = TENCENT_HEADERS
        .iter()
        .map(|h| escape_csv_cell(h))
        .collect::<Vec<_>>()
        .join(",");
    lines.push(header);

    for rec in records {
        let row = rec
            .to_tencent_cells()
            .iter()
            .map(|c| escape_csv_cell(c))
            .collect::<Vec<_>>()
            .join(",");
        lines.push(row);
    }

    format!("\u{FEFF}{}\r\n", lines.join("\r\n"))
}

pub async fn push_records_to_webhook(
    config: &TencentDocsConfig,
    records: &[FaultRecord],
) -> Result<String, String> {
    let url = config.webhook_url.trim();
    if url.is_empty() {
        return Err("请先在设置中填写腾讯文档 API / Webhook 写入地址。".into());
    }
    if records.is_empty() {
        return Err("没有可推送的报活记录。".into());
    }

    let rows: Vec<Vec<String>> = records
        .iter()
        .map(|r| r.to_tencent_cells().to_vec())
        .collect();

    let payload = json!({
        "source": "wechat-report-extractor",
        "docUrl": config.doc_url,
        "headers": TENCENT_HEADERS,
        "rows": rows,
        "records": records,
    });

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;

    let mut req = client.post(url).json(&payload);
    if !config.webhook_token.trim().is_empty() {
        req = req.bearer_auth(config.webhook_token.trim());
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("推送到在线表格接口失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let preview: String = text.chars().take(240).collect();
        return Err(format!("在线表格接口返回错误（HTTP {status}）：{preview}"));
    }

    Ok(format!("已成功推送 {} 条记录到在线表格接口。", records.len()))
}
