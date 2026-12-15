use super::transport::{self, Remote, Service, LOGIN};
use crate::storage::default_local_data_dir;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

const ENV: &str = "TENCENT_DOCS_TOKEN";
const MAX_TOKEN: usize = 8192;
const EXPIRED: &str = "本次授权已过期或被取消，请重新点「前往腾讯授权」";
const ENV_SET: &str = "当前使用 TENCENT_DOCS_TOKEN 环境变量，请先移除环境变量再更改本机授权";
const LOCKED: &str = "正在处理腾讯文档授权，请稍候";
const SAVE_ERROR: &str = "无法保存腾讯文档授权，请检查当前用户的数据目录权限";
const TTL: Duration = Duration::from_secs(300);
static PENDING: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn path() -> PathBuf {
    let name = if cfg!(windows) {
        "tencent-docs-mcp.dpapi"
    } else {
        "tencent-docs-mcp.token"
    };
    default_local_data_dir().join(name)
}

fn env_token() -> Option<String> {
    std::env::var(ENV).ok().filter(|v| !v.trim().is_empty())
}

fn validate(raw: &str) -> Result<&str, String> {
    let t = raw.trim();
    if t.is_empty() || t.len() > MAX_TOKEN || !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("腾讯文档 Token 格式不正确，请使用个人 MCP Token".into());
    }
    Ok(t)
}

#[cfg(windows)]
fn protect(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // DPAPI returns a LocalAlloc buffer owned by this caller. The key is scoped to
    // the current Windows user (never CRYPTPROTECT_LOCAL_MACHINE).
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err("Windows 无法保护或读取本机腾讯文档授权，请用当前账号重新连接".into());
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = bytes.to_vec();
        bytes.fill(0);
        LocalFree(output.pbData.cast());
        Ok(copy)
    }
}

pub fn load() -> Result<String, String> {
    if let Some(v) = env_token() {
        return Ok(validate(&v)?.to_owned());
    }
    let path = path();
    let meta = fs::symlink_metadata(&path).map_err(|_| LOGIN)?;
    if !meta.is_file() || meta.len() > 16384 {
        return Err(LOGIN.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err("腾讯文档授权文件权限过宽，请重新授权或将权限设为 600".into());
        }
    }
    let data = fs::read(path).map_err(|_| LOGIN)?;
    #[cfg(windows)]
    let data = protect(&data, false)?;
    let s = String::from_utf8(data).map_err(|_| LOGIN)?;
    Ok(validate(&s)?.to_owned())
}

fn store(token: &str) -> Result<(), String> {
    let data = token.as_bytes();
    #[cfg(windows)]
    let data = protect(data, true)?;
    let path = path();
    let dir = path.parent().ok_or(SAVE_ERROR)?;
    fs::create_dir_all(dir).map_err(|_| SAVE_ERROR)?;
    // NamedTempFile is private (0600 on Unix). Replace only after validation
    // and a complete write, preserving the old connection on all failures.
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| SAVE_ERROR)?;
    temp.write_all(data.as_ref()).map_err(|_| SAVE_ERROR)?;
    temp.as_file().sync_all().map_err(|_| SAVE_ERROR)?;
    temp.persist(&path).map_err(|_| SAVE_ERROR)?;
    Ok(())
}

fn status(pending: bool) -> Value {
    let source = if env_token().is_some() {
        "env"
    } else if path().is_file() {
        "local"
    } else {
        "none"
    };
    json!({"configured":source!="none","source":source,"pending":pending,
            "storage":if cfg!(windows){"dpapi"}else{"private_file"}})
}

pub fn check(token: &str) -> Result<Value, String> {
    // Document access and spreadsheet capabilities are independent. Keep a
    // verified grant even when this account has only one of the two services.
    let docs = Remote::inspect(Service::Docs, token);
    // The sheet service may advertise tools before authenticating. An explicit
    // denial by the credential-checking endpoint must never replace a grant.
    if let Err(err) = &docs {
        if err == &transport::error(401) {
            return Err(err.clone());
        }
    }
    let sheet = Remote::inspect(Service::Sheet, token);
    let notice = match (&docs, &sheet) {
        (Err(_), Err(err)) => return Err(err.clone()),
        (Err(err), _) => Some(("通用文档", err)),
        (_, Err(err)) => Some(("电子表格", err)),
        _ => None,
    }
    .map(|(service, err)| {
        if transport::transient(err) {
            format!("{service}服务暂时无法连接")
        } else {
            format!("{service}服务未通过验证（{err}）")
        }
    });
    let allow_docs_sheet = sheet.as_ref().err().is_none_or(|e| transport::transient(e));
    let docs = docs.unwrap_or_default();
    let sheet = sheet.unwrap_or_default();
    if docs.len() + sheet.len() == 0 {
        return Err(notice.unwrap_or_else(|| "腾讯文档未返回可用的工具，本机授权未变更".into()));
    }
    let source = if sheet.readable() {
        Some(&sheet)
    } else if allow_docs_sheet && docs.readable() {
        Some(&docs)
    } else {
        None
    };
    Ok(json!({
        "docs": docs.len(), "sheet": sheet.len(), "read": source.is_some(),
        "write": source.is_some_and(|c| c.resolve(transport::SET_RANGE).is_some()),
        "notice": notice, "sheet_tools": sheet.sheet_names()
    }))
}

fn open_auth_page(code: &str) -> Result<(), String> {
    let url=format!("https://docs.qq.com/scenario/open-claw.html?nlc=1&authType=1&code={code}&mcp_source=desktop");
    let err = "无法打开浏览器，可改用个人 MCP Token";
    #[cfg(windows)]
    {
        use std::ptr::null;
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let url: Vec<u16> = url.encode_utf16().chain([0]).collect();
        // Use the browser registered with Windows. Never interpolate a URL into a shell.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                null(),
                url.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize <= 32 {
            return Err(err.into());
        }
    }
    #[cfg(not(windows))]
    {
        let command = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        if !std::process::Command::new(command)
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Err(err.into());
        }
    }
    Ok(())
}

fn redeem(code: &str) -> Result<String, String> {
    let err = "腾讯文档授权结果暂时不可用，请检查网络后重新确认";
    let resp = transport::client()?
        .get("https://docs.qq.com/oauth/v2/mcp/token/get")
        .query(&[("code", code)])
        .timeout(Duration::from_secs(18))
        .send()
        .map_err(|_| err)?;
    if !resp.status().is_success() {
        return Err(transport::error(resp.status().as_u16() as i64));
    }
    let mut bytes = Vec::new();
    resp.take(65537).read_to_end(&mut bytes).map_err(|_| err)?;
    if bytes.len() > 65536 {
        return Err(err.into());
    }
    let obj: Value = serde_json::from_slice(&bytes).map_err(|_| err)?;
    if obj["data"]["expired"] == true {
        return Err(EXPIRED.into());
    }
    let ret = transport::code(&obj["ret"]);
    if ret != 0 {
        return Err(transport::error(ret));
    }
    Ok(validate(obj["data"]["token"].as_str().ok_or(err)?)?.to_owned())
}

pub fn manage(action: &str, token: Option<String>) -> Result<Value, String> {
    let mut pending = PENDING.try_lock().map_err(|_| LOCKED)?;
    if pending
        .as_ref()
        .is_some_and(|(_, time)| time.elapsed() >= TTL)
    {
        *pending = None;
    }
    if action == "status" {
        return Ok(status(pending.is_some()));
    }
    if action == "cancel" {
        *pending = None;
        return Ok(status(false));
    }
    if action != "check" && env_token().is_some() {
        return Err(ENV_SET.into());
    }
    match action {
        "start" => {
            // Keep the pending one-time grant in this process. No background polling.
            let random = uuid::Uuid::new_v4().simple().to_string();
            let code = format!("{}{}", &random[..8], &random[24..]);
            open_auth_page(&code)?;
            *pending = Some((code, Instant::now()));
        }
        "finish" | "save" | "check" => {
            let value = match action {
                "finish" => redeem(&pending.as_ref().ok_or(EXPIRED)?.0)?,
                "save" => validate(token.as_deref().unwrap_or(""))?.to_owned(),
                _ => load()?,
            };
            let caps = check(&value)?;
            if action != "check" {
                store(&value)?;
                *pending = None;
            }
            let mut res = status(pending.is_some());
            res["capabilities"] = caps;
            return Ok(res);
        }
        "forget" => {
            *pending = None;
            if let Err(e) = fs::remove_file(path()) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err("未能移除本机授权，请检查文件权限".into());
                }
            }
        }
        _ => return Err("未知的腾讯文档连接操作".into()),
    }
    Ok(status(pending.is_some()))
}
