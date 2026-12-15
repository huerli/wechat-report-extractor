//! Shared CLI report pipeline. Never infer a writable batch from an empty selection.
use super::*;
use crate::{models::AppSettings, sheet_sync};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Flow {
    save: bool,
    dry_run: bool,
    verify: Option<bool>,
    endpoint: Option<String>,
    pub(super) hint: Option<String>,
    no_evidence: bool,
    no_auto_apply: bool,
    push: PushOptions,
    local: bool,
}

impl Flow {
    pub(super) fn requires_records(&self) -> bool {
        self.save || self.push.push_sheet || self.push.push_webhook || self.verify == Some(true)
    }

    pub(super) fn parse(&mut self, args: &[String], i: &mut usize) -> CliResult<()> {
        let key = args[*i].as_str();
        let mut value = || take_arg(args, i, key).map(str::to_owned);
        match key {
            "--save" => self.save = true,
            "--dry-run" => self.dry_run = true,
            "--verify" if self.verify == Some(false) => {
                return Err(CliError::usage("不能同时指定核实和跳过核实。"))
            }
            "--verify" => self.verify = Some(true),
            "--no-verify" if self.endpoint.is_some() || self.verify == Some(true) => {
                return Err(CliError::usage("不能同时指定核实和跳过核实。"))
            }
            "--no-verify" => self.verify = Some(false),
            "--no-evidence" => self.no_evidence = true,
            "--no-auto-apply" => self.no_auto_apply = true,
            "--push-sheet" => self.push.push_sheet = true,
            "--push-webhook" => self.push.push_webhook = true,
            "--endpoint" if self.verify == Some(false) => {
                return Err(CliError::usage("--endpoint 不能与 --no-verify 同用。"))
            }
            "--endpoint" => {
                return value().map(|v| {
                    self.endpoint = Some(v);
                    self.verify = Some(true)
                })
            }
            "--sheet-target" => return value().map(|v| self.push.sheet_target = Some(v)),
            "--sheet-url" => return value().map(|v| self.push.sheet_url = Some(v)),
            "--sheet-name" => return value().map(|v| self.push.sheet_name = Some(v)),
            "--credentials" => return value().map(|v| self.push.credentials = Some(v.into())),
            "--webhook-url" => return value().map(|v| self.push.webhook_url = Some(v)),
            "--webhook-token" => return value().map(|v| self.push.webhook_token = Some(v)),
            _ => return Err(CliError::usage(format!("未知参数：{key}"))),
        }
        *i += 1;
        Ok(())
    }

    pub(super) fn finish(
        &self,
        cmd: &'static str,
        storage: &Storage,
        dir: Option<&Path>,
        pretty: bool,
        mut records: Vec<FaultRecord>,
        mut out: Value,
    ) -> CliResult<Value> {
        let settings = storage.load_settings();
        let verify = self.verify.unwrap_or_else(|| {
            matches!(cmd, "extract" | "wechat-read")
                && settings.rules.auto_verify_after_extract
                && !settings.endpoints.is_empty()
        });
        let mut summary = Value::Null;
        if verify && !records.is_empty() {
            let mut hint = self
                .hint
                .clone()
                .unwrap_or_else(|| settings.rules.target_chat_name.clone());
            for rec in &records {
                hint.push(' ');
                hint.push_str(&rec.location);
            }
            let active = report_config::active_endpoint(&settings);
            let endpoint_name = match self.endpoint.as_deref() {
                Some(name) => resolve_endpoint(&settings, name)?,
                None if matches!(cmd, "extract" | "wechat-read") => {
                    platform_client::automatic_endpoint(active, &settings.endpoints, &hint)
                        .to_string()
                }
                None => active.to_string(),
            };
            let opts = platform_client::VerifyOptions {
                endpoint_name,
                include_evidence: !self.no_evidence,
                auto_apply: !self.no_auto_apply,
                hint_text: hint,
            };
            summary = platform_client::verify_records_on_endpoints(
                &mut records,
                &HashSet::new(),
                &settings.endpoints,
                &opts,
                |_, _, _| {},
            )
            .map_err(CliError::runtime)?;
        }
        let saving = self.save && !self.dry_run && !records.is_empty();
        if self.push.push_sheet {
            let (url, _, _) = resolve_sheet_defaults(storage, &self.push)?;
            if url.is_empty() {
                return Err(CliError::usage(
                    "未配置在线表，请在界面保存目标或指定 --sheet-target。",
                ));
            }
        }
        let saved = if saving {
            save_batch(storage, &mut records, true, verify, cmd == "clean-locos")?
        } else {
            Value::Null
        };
        let mut sent = HashSet::new();
        let sending = self.push.push_sheet || self.push.push_webhook;
        let selected: Vec<_> = records
            .iter()
            .filter(|r| {
                sending
                    && (!verify || is_verified(r))
                    && !(r.synced && (saving || self.local))
                    && sent.insert(r.id.clone())
            })
            .cloned()
            .collect();
        let (push, deferred) = if !selected.is_empty() {
            execute_optional_pushes(storage, &selected, &self.push, self.dry_run)
                .map_err(|err| push_failure(err, saving))?
        } else {
            (None, None)
        };
        let mark = (saving || self.local) && !self.dry_run && !selected.is_empty();
        let marked = if mark && deferred.is_none() {
            let n = mark_synced(storage, &selected)?;
            for r in &mut records {
                if sent.contains(&r.id) {
                    r.synced = true;
                }
            }
            n
        } else {
            0
        };
        out["dryRun"] = json!(self.dry_run);
        out["summary"] = summary;
        out["recordCount"] = json!(records.len());
        out["saved"] = saved;
        out["push"] = json!(push);
        out["markedSynced"] = json!(marked);
        if sending {
            out["selectedForPush"] = json!(selected.len());
            out["skippedUnverified"] =
                json!(records.iter().filter(|r| verify && !is_verified(r)).count());
        }
        out["records"] = json!(records);
        if let Some(wv) = deferred {
            finish_with_webview_sheet_push(
                cmd,
                pretty,
                out,
                wv,
                mark.then(|| dir.map(Path::to_path_buf)),
            );
        }
        Ok(out)
    }
}

fn resolve_endpoint(settings: &AppSettings, name: &str) -> CliResult<String> {
    match name {
        "__auto__" | "auto" => Ok("__auto__".into()),
        "" => Err(CliError::usage("节点名不能为空。")),
        _ => report_config::endpoint(settings, name)
            .map(|ep| ep.name.clone())
            .map_err(CliError::usage),
    }
}

fn is_verified(row: &FaultRecord) -> bool {
    row.loco_verification
        .as_ref()
        .is_some_and(|v| v["status"] == "verified")
}

pub(super) fn push_failure(err: CliError, saved: bool) -> CliError {
    if saved {
        CliError::runtime(format!(
            "本批已保存到本地台账，在线同步未确认成功：{}",
            err.message
        ))
    } else {
        err
    }
}

pub(super) fn mark_synced(storage: &Storage, selected: &[FaultRecord]) -> CliResult<usize> {
    let ids: HashSet<_> = selected.iter().map(|r| r.id.as_str()).collect();
    storage
        .update_records(|all| {
            let mut n = 0;
            for r in all
                .iter_mut()
                .filter(|r| ids.contains(r.id.as_str()) && !r.synced)
            {
                r.synced = true;
                n += 1;
            }
            Ok(n)
        })
        .map_err(|e| CliError::runtime(format!("在线同步已成功，但本地标记失败：{e}")))
}

fn duplicate_key(rec: &FaultRecord) -> Option<String> {
    if rec.source_type == "register" && !rec.raw_excerpt.is_empty() {
        if let Ok(mut row) = serde_json::from_str::<Value>(&rec.raw_excerpt) {
            for k in ["机车型号", "机车号"] {
                if let Some(v) = row[k].as_str().and_then(platform_client::normalize_df4) {
                    row[k] = json!(platform_client::loco_match_key(&v));
                }
            }
            return Some(row.to_string());
        }
    }
    let desc = rec.problem_description.trim();
    if desc.is_empty() {
        return None;
    }
    Some(
        json!([
            platform_client::loco_match_key(&rec.locomotive_no),
            rec.occurred_at.trim(),
            desc.chars().take(24).collect::<String>()
        ])
        .to_string(),
    )
}

// Always return actual ledger IDs. Retrying a sync must not send the same row twice
// or mark an unrelated pending record as synced.
pub(super) fn save_batch(
    storage: &Storage,
    incoming: &mut [FaultRecord],
    dedup: bool,
    verify: bool,
    clean: bool,
) -> CliResult<Value> {
    storage
        .update_records(|all| {
            let mut ids: HashMap<String, usize> = all
                .iter()
                .enumerate()
                .map(|(i, r)| (r.id.clone(), i))
                .collect();
            let mut keys: HashMap<String, usize> = all
                .iter()
                .enumerate()
                .filter_map(|(i, r)| duplicate_key(r).map(|key| (key, i)))
                .collect();
            let mut added = 0;
            let mut updated = 0;
            for r in incoming.iter_mut() {
                let key = duplicate_key(r);
                let index = ids.get(&r.id).copied().or_else(|| {
                    if dedup {
                        key.as_ref().and_then(|k| keys.get(k).copied())
                    } else {
                        None
                    }
                });
                if let Some(i) = index {
                    let existing = &mut all[i];
                    if verify || clean {
                        if verify || (clean && r.locomotive_no != existing.locomotive_no) {
                            existing.loco_verification = r.loco_verification.clone();
                        }
                        if clean || is_verified(r) {
                            existing.locomotive_no = r.locomotive_no.clone();
                            if verify && !r.device_version.trim().is_empty() {
                                existing.device_version = r.device_version.clone();
                            }
                        }
                        updated += 1;
                    }
                    r.clone_from(existing);
                } else {
                    ids.insert(r.id.clone(), all.len());
                    if let Some(k) = key {
                        keys.insert(k, all.len());
                    }
                    all.push(r.clone());
                    added += 1;
                }
            }
            Ok(json!({"added":added,"updated":updated,"deduplicated":incoming.len()-added}))
        })
        .map_err(CliError::runtime)
}

pub(super) fn batch(
    cmd: &str,
    args: &[String],
    dir: Option<&Path>,
    pretty: bool,
) -> CliResult<Value> {
    let mut flow = Flow::default();
    let mut input = None;
    let mut ids = HashSet::<String>::new();
    let mut scope = None;
    let mut loco = None;
    let mut operations = Vec::new();
    let register = cmd == "parse-register";
    let mut i = usize::from(register);
    while i < args.len() {
        let key = args[i].as_str();
        match key {
            "--input" if !register => input = Some(take_arg(args, &mut i, key)?),
            "--operation" if register => operations.push(take_arg(args, &mut i, key)?),
            "--loco" if cmd == "verify" => loco = Some(take_arg(args, &mut i, key)?),
            "--ids" if !register => {
                let raw = take_arg(args, &mut i, key)?;
                ids.extend(
                    raw.split([',', '，'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                );
                if ids.is_empty() {
                    return Err(CliError::usage("--ids 不能为空。"));
                }
            }
            "--unsynced" | "--all" if !register && scope.is_none() => {
                scope = Some(key);
                i += 1;
            }
            _ => flow.parse(args, &mut i)?,
        }
    }
    let storage = Storage::open_default(dir);
    if !register
        && [
            input.is_some(),
            loco.is_some(),
            !ids.is_empty(),
            scope.is_some(),
        ]
        .iter()
        .filter(|&&v| v)
        .count()
            != 1
    {
        return Err(CliError::usage(
            "请选择一个记录来源：--input、--ids、--unsynced、--all 或 verify --loco。",
        ));
    }
    let mut out = json!({});
    let mut records = if register {
        let path = args.first().ok_or_else(|| {
            CliError::usage("用法：parse-register <登记表路径> [--operation 操作] [--save]")
        })?;
        let mut rows = sheet_sync::parse_register(path).map_err(CliError::runtime)?;
        let mut counts = std::collections::BTreeMap::new();
        for row in &rows {
            *counts.entry(&row.problem_type).or_insert(0usize) += 1;
        }
        out["operations"] = json!(counts);
        out["total"] = json!(rows.len());
        rows.retain(|r| operations.is_empty() || operations.contains(&r.problem_type.as_str()));
        rows
    } else if let Some(path) = input {
        parse_records_json_input(&read_text_source(path)?)?
    } else if let Some(code) = loco {
        if flow.save || flow.push.push_sheet || flow.push.push_webhook || code.trim().is_empty() {
            return Err(CliError::usage(
                "--loco 仅用于预览核实，保存或同步请提供完整报活记录。",
            ));
        }
        let mut row = FaultRecord::empty();
        row.locomotive_no = code.trim().into();
        row.occurred_at.clear();
        vec![row]
    } else {
        flow.local = true;
        let rows: Vec<_> = storage
            .load_records()
            .into_iter()
            .filter(|r| match scope {
                Some("--all") => true,
                Some("--unsynced") => !r.synced,
                _ => ids.contains(&r.id),
            })
            .collect();
        if !ids.is_empty() && ids.len() != rows.len() {
            return Err(CliError::usage("部分台账 ID 不存在，请刷新后重试。"));
        }
        rows
    };
    let name = match cmd {
        "verify" => {
            if flow.verify == Some(false) {
                return Err(CliError::usage("verify 不能与 --no-verify 同用。"));
            }
            flow.verify = Some(true);
            "verify"
        }
        "clean-locos" => {
            let mut count = 0;
            for row in &mut records {
                let cleaned = platform_client::clean_loco_code(&row.locomotive_no);
                if !cleaned.is_empty() && cleaned != row.locomotive_no {
                    row.locomotive_no = cleaned;
                    row.loco_verification = None;
                    count += 1;
                }
            }
            out["changed"] = json!(count);
            "clean-locos"
        }
        _ => "parse-register",
    };
    flow.finish(name, &storage, dir, pretty, records, out)
}

pub(super) fn inspect(
    cmd: &str,
    args: &[String],
    dir: Option<&Path>,
    pretty: bool,
) -> CliResult<Value> {
    let storage = Storage::open_default(dir);
    let settings = storage.load_settings();
    let active = report_config::active_endpoint(&settings);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match (cmd, args.as_slice()) {
        ("config" | "settings", [] | ["show"]) => {
            let cfg =
                report_config::load_json_obj(&storage.collector_path).map_err(CliError::runtime)?;
            let (chat, sender) = report_config::wechat_defaults(&settings, &cfg);
            let (url, tab, creds) = resolve_sheet_defaults(&storage, &PushOptions::default())?;
            let eps: Vec<_> = settings
                .endpoints
                .iter()
                .map(|e| json!({"name":e.name,"label":e.label}))
                .collect();
            let targets: Vec<_> = settings
                .tencent_docs
                .online_targets
                .iter()
                .map(|t| {
                    json!({
                        "id":t.id,"name":t.name,"sheetName":t.sheet_name,"endpoint":t.endpoint,
                        "selected":t.url.trim()==url && t.sheet_name.trim()==tab
                    })
                })
                .collect();
            Ok(json!({
                "activeEndpoint":active,
                "activeEndpointLabel":settings.endpoints.iter().find(|e|e.name==active).map(|e|&e.label),
                "endpoints":eps,
                "autoVerifyAfterExtract":settings.rules.auto_verify_after_extract,
                "wechat":{"chat":chat,"senderCount":sender.split([',','，',';','；']).filter(|s|!s.trim().is_empty()).count()},
                "onlineSheet":{"configured":!url.is_empty(),"sheetName":tab,"targets":targets,
                   "hasOpenApi":qqdocs::Credentials::open(creds).is_ok(),"hasWebviewProfile":dir.is_none() && sheet_webview::has_saved_webview_profile()},
                "collectorConfigured":storage.collector_path.is_file(),
                "webhookEnabled":settings.tencent_docs.webhook_enabled,
                "ai":{"provider":settings.ai.provider,"model":match settings.ai.provider.as_str(){
                    "codex_cli"=>&settings.ai.codex_model,"agy_cli"=>&settings.ai.agy_model,_=>&settings.ai.model}}
            }))
        }
        ("check", ["ai"]) => block_on_async(extractor::test_ai_connection(&settings.ai))?
            .map(|msg| json!({"message":msg}))
            .map_err(CliError::runtime),
        ("check", ["endpoint"] | ["endpoint", _]) => {
            let ep = report_config::endpoint(&settings, args.get(1).copied().unwrap_or(active))
                .map_err(CliError::usage)?;
            platform_client::test_endpoint_connection(ep)
                .map(|msg| json!({"message":msg}))
                .map_err(CliError::runtime)
        }
        ("loco-search", [q] | [q, "--endpoint", _]) if !q.trim().is_empty() => {
            let name = resolve_endpoint(&settings, args.get(2).copied().unwrap_or(active))?;
            platform_client::search_loco_candidates(&settings.endpoints, &name, q)
                .map(|items| json!({"candidates":items}))
                .map_err(CliError::runtime)
        }
        ("sheet-sync", _) => sync_tasks(&args, dir, pretty),
        _ => Err(CliError::usage(format!(
            "请运行 --help 查看 {cmd} 的参数。"
        ))),
    }
}

fn sync_tasks(args: &[&str], dir: Option<&Path>, pretty: bool) -> CliResult<Value> {
    if dir.is_some() {
        return Err(CliError::usage(
            "多表同步使用界面保存的任务，请勿指定 --data-dir。",
        ));
    }
    let tasks = sheet_sync::load_tasks();
    match args {
        ["list"] => Ok(
            json!({"tasks":tasks.iter().map(|t|json!({"id":t.id,"name":t.name,"sources":t.sources.len(),"notify":!t.notify_chat.is_empty()})).collect::<Vec<_>>()}),
        ),
        [action @ ("preview" | "run"), id] => {
            let task = tasks.into_iter().find(|t| &t.id == id).ok_or_else(|| {
                CliError::usage("找不到同步任务，请用 sheet-sync list 查看任务 ID。")
            })?;
            let path = report_config::collector_path(None);
            let cfg = report_config::load_json_obj(&path).map_err(CliError::runtime)?;
            let creds = report_config::credentials_path(&path, &cfg).map_err(CliError::runtime)?;
            let preview = *action == "preview";
            sheet_webview::run_headless_cli_op(pretty, move |app| {
                let plan = sheet_sync::build_plan_from_sources(
                    &app,
                    &creds,
                    &task,
                    false,
                    if preview {
                        sheet_sync::PreviewMode::Full
                    } else {
                        sheet_sync::PreviewMode::None
                    },
                    |_| {},
                );
                let res = if preview {
                    plan.and_then(|p| serde_json::to_value(p).map_err(|e| e.to_string()))
                } else {
                    plan.and_then(|p| {
                        sheet_sync::apply_plan_to_target(
                            &app,
                            &creds,
                            &task,
                            &p,
                            "cli",
                            false,
                            |_| {},
                        )
                    })
                };
                match res {
                    Ok(v) => (0, json!({"ok":true,"command":"sheet-sync","result":v})),
                    Err(err) => {
                        if !preview {
                            sheet_sync::record_failed_sync(&task, "cli", &err);
                        }
                        (1, json!({"ok":false,"command":"sheet-sync","error":err}))
                    }
                }
            })
        }
        _ => Err(CliError::usage(
            "sheet-sync list | preview <任务ID> | run <任务ID>",
        )),
    }
}
