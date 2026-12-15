use super::{
    account,
    transport::{Remote, Service, CELL_DATA, SHEET_INFO},
};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    process::ExitCode,
};

const MAX_LINE: u64 = 2 * 1024 * 1024;
const MAX_OUTPUT: usize = 2 * 1024 * 1024;
const BAD: &str = "腾讯文档参数不完整或无效";

fn tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({"name":name,"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":read_only,"openWorldHint":true,"destructiveHint":!read_only}})
}

// A stable catalog lets the host start offline and picks up new authorization
// without keeping a copy of the token or a stale HTTP session in the MCP process.
fn catalog() -> Value {
    let service = json!({"type":"string","enum":["docs","sheet","doc","slide","form"],"description":"文档管理与智能表、电子表格、文字文档、演示文稿、收集表"});
    let file = json!({"type":"string","description":"腾讯文档 file_id 或 docs.qq.com 文档链接"});
    let index = json!({"type":"integer","minimum":0});
    json!({"tools":[
        tool("connection_status","查看腾讯文档连接状态。verify 为 true 时只检查腾讯官方工具列表，不读取文档。",json!({"verify":{"type":"boolean"}}),&[],true),
        tool("search_files","按标题关键词搜索已授权的腾讯文档。",json!({"keyword":{"type":"string"}}),&["keyword"],true),
        tool("get_content","读取腾讯文档正文。表格精确范围请使用 read_sheet_range。",json!({"file":file}),&["file"],true),
        tool("sheet_info","列出腾讯文档普通电子表格的工作表 ID、名称和大小。",json!({"file":file}),&["file"],true),
        tool("read_sheet_range","按工作表 ID 读取单元格，行列从 0 开始，包含结束位置，最多 20000 格。",json!({
            "file":file,"sheet_id":{"type":"string"},"start_row":index,"end_row":index,"start_col":index,"end_col":index
        }),&["file","sheet_id","start_row","end_row","start_col","end_col"],true),
        tool("find_tools","查询腾讯官方各服务的实时工具列表。指定 name 可查看精确的参数结构，调用前先核对。",json!({
            "service":service,"name":{"type":"string"}
        }),&["service"],true),
        tool("call_tool","按 find_tools 提供的服务、工具名和参数执行腾讯文档操作，包括创建、编辑和批量写表。仅在用户明确要求修改时将 confirm_write 设为 true，写入后回读核对。",json!({
            "service":service,"name":{"type":"string"},"arguments":{"type":"object","additionalProperties":true},"confirm_write":{"type":"boolean"}
        }),&["service","name","arguments"],false)
    ]})
}

fn arg<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BAD.into())
}

fn file_id(args: &Value) -> Result<String, String> {
    let file = arg(args, "file")?;
    if file.starts_with("https://") {
        let url = url::Url::parse(file).map_err(|_| BAD)?;
        let host = url.host_str().unwrap_or("");
        if host != "docs.qq.com" && !host.ends_with(".docs.qq.com") {
            return Err(BAD.into());
        }
        let mut path = url.path_segments().ok_or(BAD)?;
        let kind = path.next().ok_or(BAD)?;
        if !matches!(
            kind,
            "doc"
                | "sheet"
                | "slide"
                | "smartsheet"
                | "smartcanvas"
                | "mind"
                | "flowchart"
                | "form"
        ) {
            return Err("该链接类型请先用 search_files 获取 file_id".into());
        }
        return path
            .next()
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .ok_or_else(|| BAD.into());
    }
    if file.len() > 512
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(BAD.into());
    }
    Ok(file.to_owned())
}

fn text(v: Value) -> Value {
    json!({"content":[{"type":"text","text":v.to_string()}]})
}

fn call(name: &str, args: &Value) -> Result<Value, String> {
    if name == "connection_status" {
        let mut status = account::manage("status", None)?;
        if status["configured"] == false {
            status["next_step"]=json!("请在微信报活提取器的「多表同步 → 腾讯文档连接」中授权，或打开 tencent-docs-login。不要在聊天中发送 Token。");
        } else if args["verify"] == true {
            status["capabilities"] = account::check(&account::load()?)?;
        }
        return Ok(text(status));
    }
    let token = account::load()?;
    let (service, method, params) = match name {
        "search_files" => (
            Service::Docs,
            "manage.search_file",
            json!({"search_key":arg(args,"keyword")?}),
        ),
        "get_content" => (
            Service::Docs,
            "get_content",
            json!({"file_id":file_id(args)?}),
        ),
        "sheet_info" => (
            Service::Sheet,
            SHEET_INFO,
            json!({"file_id":file_id(args)?}),
        ),
        "read_sheet_range" => {
            let mut params = json!({"file_id":file_id(args)?,"sheet_id":arg(args,"sheet_id")?,"return_csv":false});
            let mut count = 1u64;
            for (start, end) in [("start_row", "end_row"), ("start_col", "end_col")] {
                let a = args[start].as_u64().ok_or(BAD)?;
                let b = args[end].as_u64().ok_or(BAD)?;
                if a > b || b > i32::MAX as u64 {
                    return Err(BAD.into());
                }
                count *= b - a + 1;
                params[start] = json!(a);
                params[end] = json!(b);
            }
            if count > 20000 {
                return Err("请将范围拆成每次最多 20000 格".into());
            }
            (Service::Sheet, CELL_DATA, params)
        }
        "find_tools" | "call_tool" => {
            let service = match arg(args, "service")? {
                "docs" => Service::Docs,
                "doc" => Service::Doc,
                "sheet" => Service::Sheet,
                "slide" => Service::Slide,
                "form" => Service::Form,
                _ => return Err(BAD.into()),
            };
            let (mut remote, list) = Remote::discover(service, &token)?;
            let requested = args["name"].as_str().unwrap_or("").trim();
            if name == "find_tools" && requested.is_empty() {
                return Ok(text(json!(list
                    .iter()
                    .map(|v| json!({"name":v["name"],"description":v["description"]}))
                    .collect::<Vec<_>>())));
            }
            let t = list
                .into_iter()
                .find(|v| v["name"] == requested)
                .ok_or("当前服务没有该工具，请用 find_tools 核对")?;
            if name == "find_tools" {
                return Ok(text(t));
            }
            if !args["arguments"].is_object() {
                return Err(BAD.into());
            }
            let read_only = t["annotations"]["readOnlyHint"] == true;
            if !read_only && args["confirm_write"] != true {
                return Err(
                    "此工具可能修改腾讯文档，须先确认用户授权的对象与操作，再设置 confirm_write"
                        .into(),
                );
            }
            return remote
                .call(requested, args["arguments"].clone())
                .map_err(|err| {
                    if read_only {
                        err
                    } else {
                        format!("{err}。请先检查文档当前状态，不要直接重复提交")
                    }
                });
        }
        _ => return Err("未知的腾讯文档工具".into()),
    };
    let mut remote = match service {
        Service::Sheet => Remote::spreadsheet(&token)?,
        _ => Remote::connect(service, &token)?,
    };
    remote.known_call(method, params)
}

fn rpc_error(id: &Value, code: i32, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})
}

fn handle(request: Value) -> Option<Value> {
    let id = request.get("id")?;
    let params = &request["params"];
    let result = match request["method"].as_str().unwrap_or("") {
        "initialize" => {
            let version = match params["protocolVersion"].as_str() {
                Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25")) => v,
                _ => "2025-06-18",
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{}},
                "serverInfo":{"name":"tencent-docs","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => catalog(),
        "tools/call" => {
            let result = call(params["name"].as_str().unwrap_or(""), &params["arguments"]);
            match result {
                Ok(v) if v.to_string().len() <= MAX_OUTPUT => v,
                v => {
                    let err = v.err().unwrap_or_else(|| {
                        "响应超过 2 MiB，请缩小读取范围。若操作包含写入，请先回读确认".into()
                    });
                    json!({"content":[{"type":"text","text":err}],"isError":true})
                }
            }
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn run() -> io::Result<()> {
    let mut reader = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        if n as u64 > MAX_LINE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let response = match serde_json::from_slice(&buf) {
            Ok(req) => handle(req),
            Err(_) => Some(rpc_error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(res) = response {
            serde_json::to_writer(&mut output, &res)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
    Ok(())
}

pub fn serve() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
