#[cfg(windows)]
use crate::models::ImageInspectResult;
#[cfg(windows)]
use crate::storage::APP_IDENTIFIER;

#[cfg(target_os = "linux")]
#[path = "wechat_clipboard.rs"]
pub mod clipboard;
#[cfg(target_os = "linux")]
#[path = "wechat_x11.rs"]
pub mod x11;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatContent {
    pub count: usize,
    pub text_blocks: Vec<String>,
    pub unavailable_images: usize,
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChatImageEvent {
    #[cfg(windows)]
    Image {
        image: ImageInspectResult,
        after_text: usize,
    },
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    Complete,
}

pub fn inspect_image_input(
    name: String,
    data_url: String,
    max_h: u32,
    overlap: u32,
) -> Result<crate::models::ImageInspectResult, String> {
    let bytes = crate::image_slice::decode_data_url(&data_url)?;
    let (width, height, slice_count, hash) =
        crate::image_slice::inspect_image_bytes(&bytes, max_h, overlap)?;
    Ok(crate::models::ImageInspectResult {
        name,
        width,
        height,
        slice_count,
        hash,
        data_url,
    })
}

#[cfg(windows)]
pub fn resolve_python_exe(
    app_local_data: &std::path::Path,
    explicit: Option<&std::path::Path>,
) -> std::ffi::OsString {
    use std::{env, path::PathBuf};

    if let Some(p) = explicit {
        if !p.as_os_str().is_empty() && p.is_file() {
            return p.as_os_str().to_os_string();
        }
    }
    if let Some(env_p) = env::var_os("WECHATAUTO_PYTHON") {
        if !env_p.is_empty() {
            return env_p;
        }
    }
    let mut candidates: Vec<PathBuf> = vec![app_local_data
        .join("wechatauto")
        .join("Scripts")
        .join("python.exe")];
    if let Some(base) = app_local_data.parent() {
        for dir in [
            APP_IDENTIFIER,
            "com.huerli.hissim",
            "his-sim-tools",
            "wechat-report-collector",
            "com.toolbox.wechat-report-collector",
        ] {
            candidates.push(base.join(dir).join("wechatauto").join("Scripts").join("python.exe"));
        }
    }
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        for dir in [APP_IDENTIFIER, "com.huerli.hissim", "his-sim-tools"] {
            candidates.push(base.join(dir).join("wechatauto").join("Scripts").join("python.exe"));
        }
    }

    for c in candidates {
        if c.is_file() {
            return c.into_os_string();
        }
    }
    "python.exe".into()
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub fn read_chat(
    app_local_data: std::path::PathBuf,
    python_exe: Option<std::path::PathBuf>,
    chat: String,
    start: String,
    end: Option<String>,
    sender: Option<String>,
    max_h: u32,
    overlap: u32,
    on_image: impl FnMut(ChatImageEvent) -> Result<(), String>,
) -> Result<ChatContent, String> {
    use std::{
        io::BufReader,
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };

    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let chat = chat.trim();
    if chat.is_empty() {
        return Err("请输入目标群聊或联系人名称。".into());
    }
    if start.trim().is_empty() {
        return Err("请选择开始时间。".into());
    }

    let python = resolve_python_exe(&app_local_data, python_exe.as_deref());

    let mut child = Command::new(&python)
        .args([
            "-I",
            "-X",
            "utf8",
            "-c",
            include_str!("wechatauto_read.py"),
            chat,
            &start,
            end.as_deref().unwrap_or(""),
            sender.as_deref().unwrap_or("").trim(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            format!(
                "无法启动 Python（{}：{e}）。请安装 Windows 微信读取依赖（wechatauto-replica）或配置 WECHATAUTO_PYTHON。",
                python.to_string_lossy()
            )
        })?;
    let stdout = child.stdout.take().expect("读取进程已配置标准输出管道");
    let result = read_output(BufReader::new(stdout), max_h, overlap, on_image);
    let status = child
        .wait()
        .map_err(|e| format!("无法等待微信读取进程结束：{e}"))?;
    if result.is_ok() && !status.success() {
        return Err("微信读取进程异常退出。请检查 Python 和 wechatauto-replica 环境。".into());
    }
    result
}

#[cfg(windows)]
fn read_output(
    output: impl std::io::BufRead,
    max_h: u32,
    overlap: u32,
    mut on_image: impl FnMut(ChatImageEvent) -> Result<(), String>,
) -> Result<ChatContent, String> {
    use crate::models::ImageInput;
    #[derive(serde::Deserialize)]
    #[serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )]
    enum Response {
        Image {
            image: ImageInput,
            after_text: usize,
        },
        Complete {
            count: usize,
            text_blocks: Vec<String>,
            unavailable_images: usize,
        },
        Error {
            error: String,
        },
    }

    let mut failed_images = 0;
    for line in output.lines() {
        let line = line.map_err(|e| format!("无法读取微信进程输出：{e}"))?;
        let message = serde_json::from_str(&line)
            .map_err(|_| "微信读取进程返回了无法解析的结果。".to_string())?;
        match message {
            Response::Image { image, after_text } => {
                match inspect_image_input(image.name, image.data_url, max_h, overlap) {
                    Ok(image) => on_image(ChatImageEvent::Image { image, after_text })?,
                    Err(_) => failed_images += 1,
                }
            }
            Response::Complete {
                count,
                text_blocks,
                unavailable_images,
            } => {
                on_image(ChatImageEvent::Complete)?;
                return Ok(ChatContent {
                    count,
                    text_blocks,
                    unavailable_images: unavailable_images + failed_images,
                });
            }
            Response::Error { error } => return Err(error),
        }
    }
    Err("微信读取进程提前退出，未返回完整结果。".into())
}

#[cfg(windows)]
fn notification_python(config_path: std::path::PathBuf) -> std::ffi::OsString {
    let config = std::fs::read(config_path)
        .ok()
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok());
    let explicit = config
        .as_ref()
        .and_then(|cfg| cfg["pythonExe"].as_str())
        .map(std::path::Path::new);
    resolve_python_exe(&crate::storage::default_local_data_dir(), explicit)
}

#[cfg(windows)]
pub fn send_report_notification(request: &serde_json::Value) -> &'static str {
    use std::{
        io::{Read, Write},
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let Ok(cache) = tempfile::Builder::new().prefix("report-notify-").tempdir() else {
        return "dependency";
    };
    // This command must never migrate collector settings or write connector logs
    // into the invoking bot's directory. The parent owns all temporary files.
    let root = crate::storage::default_local_data_dir();
    let python = notification_python(root.join("collector.local.json"));
    let script = include_str!("wechat_notify.py").trim_start_matches('\u{feff}');
    let Ok(mut child) = Command::new(python)
        .args(["-I", "-B", "-X", "utf8", "-c", script, "--report"])
        .current_dir(cache.path())
        .env("WECHATAUTO_KEYS_DIR", cache.path().join("keys"))
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return "dependency";
    };
    let start = Instant::now();
    let written = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(request.to_string().as_bytes()).is_ok());
    while written && start.elapsed() < Duration::from_secs(120) {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
            Ok(Some(status)) => {
                let mut raw = String::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(128).read_to_string(&mut raw);
                }
                return match (status.code(), raw.trim()) {
                    (Some(0), "checked") => "checked",
                    (Some(0), "sent") => "sent",
                    (Some(1), "recipient") => "recipient",
                    (Some(1), "window") => "window",
                    (Some(1), "dependency") => "dependency",
                    _ => "unknown",
                };
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    "unknown"
}

#[cfg(windows)]
pub fn send_sync_notification(chat: &str, message: &str) -> Result<(), String> {
    use std::{
        io::Read,
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    static SENDER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SENDER.lock().map_err(|_| "微信发送器不可用")?;
    let python = notification_python(crate::storage::default_collector_config_path());
    let script = include_str!("wechat_notify.py").trim_start_matches('\u{feff}');
    let mut child = Command::new(python)
        .args(["-I", "-X", "utf8", "-c", script, chat, message])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动微信发送器：{e}"))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let mut raw = String::new();
            if let Some(mut stdout) = child.stdout.take() {
                let _ = stdout.read_to_string(&mut raw);
            }
            let detail = raw
                .lines()
                .rev()
                .find_map(|line| {
                    serde_json::from_str::<serde_json::Value>(line.trim())
                        .ok()
                        .and_then(|v| v["error"].as_str().map(str::trim).map(str::to_string))
                        .filter(|s| !s.is_empty())
                });
            return match status.code() {
                Some(0) => Ok(()),
                Some(2) => Err("请在微信读取器的 Python 环境安装 wechatauto-replica 及发送依赖".into()),
                _ => Err(detail.unwrap_or_else(|| "请检查微信登录、目标会话名称及桌面是否解锁".into())),
            };
        }
        if start.elapsed() >= Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("等待微信发送超时，请在会话中核对".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(not(windows))]
pub fn send_sync_notification(_: &str, _: &str) -> Result<(), String> {
    Err("微信群通知需要 Windows 桌面微信".into())
}
