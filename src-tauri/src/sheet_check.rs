use crate::{models::FaultRecord, platform_client, qqdocs, sheet_sync};
use serde_json::{json, Value};

#[derive(PartialEq)]
pub(crate) struct Incident {
    loco: String,
    train: String,
    day: String,
    description: String,
}

fn compact(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '\u{200b}')
        .map(|ch| match ch {
            '！'..='～' => char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch),
            c => c,
        })
        .collect::<String>()
        .to_ascii_uppercase()
}

impl Incident {
    fn new(loco: &str, train: &str, time: &str, description: &str) -> Self {
        let loco = compact(loco);
        let loco = if loco.contains(['/', '+', '、', ',']) {
            loco
        } else {
            platform_client::loco_match_key(&platform_client::clean_loco_code(&loco))
        };
        let day = sheet_sync::normalize_sheet_time(time)
            .or_else(|| {
                let date = time.trim().get(..10)?;
                chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                    .ok()
                    .map(|d| d.to_string())
            })
            .and_then(|dt| dt.get(..10).map(str::to_owned))
            .unwrap_or_default();
        Self {
            loco,
            train: compact(train).trim_end_matches('次').to_owned(),
            day,
            description: compact(description)
                .trim_end_matches(['。', '.'])
                .to_owned(),
        }
    }

    pub(crate) fn record(r: &FaultRecord) -> Self {
        Self::new(
            &r.locomotive_no,
            &r.train_no,
            &r.occurred_at,
            &r.problem_description,
        )
    }

    pub(crate) fn row(cols: &qqdocs::ResolvedLedgerColumns, row: &[String]) -> Self {
        let value = |idx: Option<usize>| idx.and_then(|i| row.get(i)).map_or("", String::as_str);
        let combined = value(cols.combined_vehicle);
        let (loco, train) = combined
            .split_once(['/', '／', '+', '＋'])
            .unwrap_or((combined, ""));
        let field = |i: usize, fallback| {
            let v = value(cols.fields[i]);
            if v.trim().is_empty() {
                fallback
            } else {
                v
            }
        };
        Self::new(
            field(0, loco),
            field(2, train),
            value(cols.fields[3]),
            value(cols.fields[5]),
        )
    }

    fn complete(&self) -> bool {
        !self.loco.is_empty()
            && !self.train.is_empty()
            && !self.day.is_empty()
            && !self.description.is_empty()
    }

    // A missing field is never positive evidence. Keep ambiguous matches for human review.
    pub(crate) fn candidate(&self, other: &Self) -> bool {
        let loco = !self.loco.is_empty() && self.loco == other.loco;
        let train = !self.train.is_empty() && self.train == other.train;
        let day = !self.day.is_empty() && self.day == other.day;
        let desc = !self.description.is_empty() && self.description == other.description;
        let missing_train = self.train.is_empty() || other.train.is_empty();
        let missing_loco = self.loco.is_empty() || other.loco.is_empty();
        (day && (loco || train) && desc)
            || (loco && train && (day || desc))
            || (day && ((loco && missing_train) || (train && missing_loco)))
    }
}

pub(crate) fn inspect(
    rows: &[Vec<String>],
    header: usize,
    records: &[FaultRecord],
    min_last: usize,
) -> Result<Value, String> {
    let cols = qqdocs::resolve_ledger_columns(rows.first().ok_or("未读到原表表头。")?)?;
    if cols.fields[3].is_none()
        || cols.fields[5].is_none()
        || (cols.combined_vehicle.is_none()
            && (cols.fields[0].is_none() || cols.fields[2].is_none()))
    {
        return Err("原表必须包含车号、车次、发生日期和问题描述列。".into());
    }
    let entries: Vec<_> = rows
        .iter()
        .enumerate()
        .skip(1)
        .map(|(i, row)| (header + i + 1, Incident::row(&cols, row)))
        .collect();
    let last = entries
        .iter()
        .rev()
        .find(|(_, e)| !e.description.is_empty())
        .map_or(0, |(n, _)| *n);
    if last == 0 || last < min_last {
        return Err(format!(
            "原表最后一条描述在第 {last} 行，未达到最低要求，已停止查重。"
        ));
    }
    let mut counts = [0usize; 4];
    for (_, e) in &entries {
        for (n, v) in counts
            .iter_mut()
            .zip([&e.loco, &e.train, &e.day, &e.description])
        {
            *n += usize::from(!v.is_empty());
        }
    }
    if counts.contains(&0) {
        return Err("原表关键列为空或无法解析，已停止查重。".into());
    }
    let mut batch = Vec::new();
    let mut items = Vec::new();
    for (i, record) in records.iter().enumerate() {
        let key = Incident::record(record);
        let mut exact = Vec::new();
        let mut review = Vec::new();
        for (n, existing) in &entries {
            if key.complete() && &key == existing {
                exact.push(*n);
            } else if key.candidate(existing) {
                review.push(*n);
            }
        }
        let earlier: Vec<_> = batch
            .iter()
            .enumerate()
            .filter_map(|(j, k)| key.candidate(k).then_some(j + 1))
            .collect();
        let status = if !key.complete() {
            "incomplete"
        } else if exact.len() == 1 {
            "duplicate"
        } else if exact.len() > 1 || !review.is_empty() || !earlier.is_empty() {
            "review"
        } else {
            "no_match"
        };
        items.push(json!({"input":i+1,"status":status,"matchedRows":exact,"reviewRows":review,"earlierInputs":earlier}));
        batch.push(key);
    }
    Ok(
        json!({"readOnly":true,"headerRow":header+1,"lastDescriptionRow":last,
        "lastContentRow":header+rows.len(),"fieldCounts":{"locomotive":counts[0],"train":counts[1],"date":counts[2],"description":counts[3]},
        "items":items}),
    )
}
