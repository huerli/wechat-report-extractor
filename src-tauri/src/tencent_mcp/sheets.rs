use super::{
    account,
    transport::{Remote, CELL_DATA, SET_RANGE, SHEET_INFO},
};
use crate::{
    qqdocs,
    sheet_sync::{
        raw_rows_to_snapshot, SheetSnapshot, SyncPlan, MAX_COLS_PER_SHEET, MAX_FILE_BYTES,
        MAX_ROWS_PER_SHEET,
    },
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const MAX_READ: usize = 20_000;
const WRITE_BYTES: usize = 900 * 1024;
const INVALID: &str = "腾讯文档表格数据不完整，已停止同步，请核对工作表和权限";
const LIMIT: &str = "腾讯文档超出单表 50000 行、512 列或 32 MiB 的读取上限，请缩小范围";
const WRITE_ERR: &str =
    "写入结果尚未确认，可能已有部分内容生效。请核对总表并重新预览，程序不会自动重试";

fn number(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .or_else(|| v.as_str()?.parse().ok())
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| INVALID.into())
}

fn coordinate(v: &Value) -> Result<usize, String> {
    // Proto3 omits scalar fields whose value is zero.
    if v.is_null() {
        Ok(0)
    } else {
        number(v)
    }
}

fn numeric_text(n: &serde_json::Number) -> String {
    if n.is_f64() {
        // Tencent may serialize a numeric serial as 1460.0 next to a text "1460".
        return n.as_f64().unwrap().to_string();
    }
    n.to_string()
}

fn text(cell: &Value) -> Result<String, String> {
    let string = cell["string_value"].as_str();
    let value = match cell["value_type"].as_str().unwrap_or("") {
        "STRING" | "TIME_STRING" => string.unwrap_or("").to_owned(),
        "NUMBER" => match &cell["number_value"] {
            Value::Number(n) => numeric_text(n),
            Value::String(s) => s.clone(),
            Value::Null => "0".to_owned(),
            _ => return Err(INVALID.into()),
        },
        "BOOL" => if cell["bool_value"].as_bool().unwrap_or(false) {
            "TRUE"
        } else {
            "FALSE"
        }
        .into(),
        "FORMULA" => string
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .or_else(|| cell["number_value"].as_number().map(numeric_text))
            .or_else(|| cell["formula"].as_str().map(str::to_owned))
            .ok_or(INVALID)?,
        "RICH_STRING" | "ERROR" | "" => string.ok_or(INVALID)?.to_owned(),
        "EMPTY" => String::new(),
        _ => return Err("腾讯文档返回了暂不支持的单元格类型，已停止同步".into()),
    };
    Ok(value)
}

struct Sheet {
    file: String,
    id: String,
    name: String,
    rows: Vec<Vec<String>>,
    identity: [u8; 32],
}

impl Sheet {
    fn snapshot(self) -> SheetSnapshot {
        let mut snapshot = raw_rows_to_snapshot(self.rows, self.name);
        snapshot.mcp_identity = Some(self.identity);
        snapshot
    }
}

fn fetch(
    remote: &mut Remote,
    token: &str,
    url: &str,
    name: &str,
    changes: &[Change<'_>],
) -> Result<Sheet, String> {
    let (file, tab) = qqdocs::extract_encoded_id_and_tab(url)?;
    let meta = remote.data(SHEET_INFO, json!({"file_id":file}))?;
    let sheets = meta["sheets"].as_array().ok_or(INVALID)?;
    let name = name.trim();
    let chosen = if !name.is_empty() {
        sheets
            .iter()
            .find(|s| s["sheet_name"] == name)
            .or_else(|| sheets.iter().find(|s| s["sheet_id"] == name))
    } else if let Some(tab) = tab {
        sheets.iter().find(|s| s["sheet_id"] == tab)
    } else {
        sheets.iter().find(|s| s["hidden"] != true)
    }
    .ok_or("腾讯文档找不到指定工作表，请核对链接中的 tab 或填写工作表名称")?;
    if chosen["sheet_type"]
        .as_str()
        .is_some_and(|t| !t.eq_ignore_ascii_case("worksheet"))
    {
        return Err("多表同步仅支持普通电子表格，请选择普通工作表".into());
    }
    let id = chosen["sheet_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)?;
    let title = chosen["sheet_name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)?;
    let used = chosen
        .get("used_range")
        .filter(|v| v.get("row_count").is_some() && v.get("col_count").is_some());
    let size = used.unwrap_or(chosen);
    let mut height = number(&size["row_count"])?;
    let mut width = number(&size["col_count"])?;
    if (height == 0) != (width == 0) {
        return Err(INVALID.into());
    }
    let expect_content = used.is_some() && height > 0;
    // Rows or columns which looked blank in get_sheet_info may already have
    // been filled by a collaborator. Include every planned cell in the existing
    // grid in both the pre-write snapshot and the read-back.
    if used.is_some() && !changes.is_empty() {
        let grid_rows = chosen
            .get("row_count")
            .map(number)
            .transpose()?
            .unwrap_or(MAX_ROWS_PER_SHEET);
        let grid_cols = chosen
            .get("col_count")
            .map(number)
            .transpose()?
            .unwrap_or(MAX_COLS_PER_SHEET);
        if height > grid_rows || width > grid_cols {
            return Err(INVALID.into());
        }
        for change in changes {
            if change.row < grid_rows && change.col < grid_cols {
                height = height.max(change.row + 1);
                width = width.max(change.col + 1);
            }
        }
    }
    if height > MAX_ROWS_PER_SHEET || width > MAX_COLS_PER_SHEET {
        return Err(LIMIT.into());
    }
    let mut rows = vec![Vec::new(); height];
    let step = MAX_READ / width.max(1);
    let mut total = 0u64;
    for start in (0..height).step_by(step) {
        let end = (start + step).min(height);
        let data = remote.data(
            CELL_DATA,
            json!({
                "file_id":file,"sheet_id":id,"start_row":start,"end_row":end-1,
                "start_col":0,"end_col":width-1,"return_csv":false
            }),
        )?;
        let Some(cells) = data["cells"].as_array() else {
            // Empty blocks can omit the repeated cells field and only carry RPC metadata.
            if data.as_object().is_some_and(|m| {
                m.keys()
                    .all(|k| matches!(k.as_str(), "trace_id" | "error" | "ret" | "code"))
            }) {
                continue;
            }
            return Err(INVALID.into());
        };
        let mut seen = HashSet::new();
        for cell in cells {
            let row = coordinate(&cell["row"])?;
            let col = coordinate(&cell["col"])?;
            if !(start..end).contains(&row) || col >= width || !seen.insert((row, col)) {
                return Err(INVALID.into());
            }
            let value = text(cell)?;
            if !value.is_empty() {
                total += value.len() as u64;
                if total > MAX_FILE_BYTES {
                    return Err(LIMIT.into());
                }
                if rows[row].len() <= col {
                    rows[row].resize(col + 1, String::new());
                }
                rows[row][col] = value;
            }
        }
    }
    if expect_content && total == 0 {
        return Err(INVALID.into());
    }
    // A new account or a replacement tab of the same name invalidates the preview.
    let identity = Sha256::new()
        .chain_update(token)
        .chain_update([0])
        .chain_update(&file)
        .chain_update([0])
        .chain_update(id)
        .finalize()
        .into();
    Ok(Sheet {
        file,
        id: id.into(),
        name: title.into(),
        rows,
        identity,
    })
}

pub fn read(url: &str, name: &str) -> Result<SheetSnapshot, String> {
    let token = account::load()?;
    let mut remote = Remote::spreadsheet(&token)?;
    Ok(fetch(&mut remote, &token, url, name, &[])?.snapshot())
}

struct Change<'a> {
    row: usize,
    col: usize,
    value: &'a str,
    size: usize,
}

impl<'a> Change<'a> {
    fn new(row: usize, col: usize, value: &'a str) -> Result<Self, String> {
        let size = serde_json::to_vec(value).map_err(|_| INVALID)?.len() + 96;
        if row >= MAX_ROWS_PER_SHEET || col >= MAX_COLS_PER_SHEET || size > WRITE_BYTES {
            return Err("待写入行列或单元格大小超出腾讯文档限制，本次未写入".into());
        }
        Ok(Self {
            row,
            col,
            value,
            size,
        })
    }

    fn cell(&self) -> Value {
        json!({"row":self.row,"col":self.col,"value_type":"STRING","string_value":self.value})
    }
}

pub fn write(
    url: &str,
    name: &str,
    plan: &SyncPlan,
    headers: &[Value],
    patches: &[Value],
    append: &[Value],
) -> Result<(), String> {
    let mut changes = Vec::new();
    for cell in headers.iter().chain(patches) {
        changes.push(Change::new(
            number(&cell["row"])?,
            number(&cell["col"])?,
            cell["value"].as_str().ok_or(INVALID)?,
        )?);
    }
    for line in append {
        let row = number(&line["row"])?;
        for (col, val) in line["values"].as_array().ok_or(INVALID)?.iter().enumerate() {
            let text = val.as_str().ok_or(INVALID)?;
            if !text.is_empty() {
                changes.push(Change::new(row, col, text)?);
            }
        }
    }
    if changes.is_empty() {
        return Err(INVALID.into());
    }
    let token = account::load()?;
    let mut remote = Remote::spreadsheet(&token)?;
    if remote.catalog.resolve(SET_RANGE).is_none() {
        return Err("腾讯文档授权未提供表格写入工具，本次未写入".into());
    }
    let before = fetch(&mut remote, &token, url, name, &changes)?;
    let file = before.file.clone();
    let id = before.id.clone();
    let identity = before.identity;
    plan.verify_target(&before.snapshot())?;
    let send = |remote: &mut Remote, values: Vec<Value>| -> Result<(), String> {
        let args = json!({"file_id":file,"sheet_id":id,"values":values});
        remote
            .data(SET_RANGE, args)
            .map_err(|err| format!("{err}。{WRITE_ERR}"))?;
        Ok(())
    };
    let mut batch = Vec::new();
    let mut size = 0;
    for change in &changes {
        if size + change.size > WRITE_BYTES || batch.len() >= 2000 {
            send(&mut remote, std::mem::take(&mut batch))?;
            size = 0;
        }
        size += change.size;
        batch.push(change.cell());
    }
    if !batch.is_empty() {
        send(&mut remote, batch)?;
    }
    let after = fetch(&mut remote, &token, url, name, &changes)
        .map_err(|err| format!("{err}。{WRITE_ERR}"))?;
    if after.identity != identity {
        return Err(WRITE_ERR.into());
    }
    for change in &changes {
        let actual = after
            .rows
            .get(change.row)
            .and_then(|r| r.get(change.col))
            .map(String::as_str)
            .unwrap_or("");
        if actual != change.value {
            return Err(format!(
                "腾讯文档第 {} 行第 {} 列回读不一致。{WRITE_ERR}",
                change.row + 1,
                change.col + 1
            ));
        }
    }
    Ok(())
}
