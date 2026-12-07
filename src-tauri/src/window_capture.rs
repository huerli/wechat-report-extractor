use crate::clipboard_watch::{read_clipboard_text, write_clipboard_text};
use crate::image_slice::{compute_slice_count, encode_jpeg_data_url, sha256_hex};
use crate::models::{ImageInspectResult, WindowEntry};
use chrono::Local;
use image::{DynamicImage, RgbaImage};
use std::thread;
use std::time::Duration;

fn is_self_window(title: &str, app_name: &str) -> bool {
    let t = title.to_lowercase();
    let a = app_name.to_lowercase();
    t.contains("微信报活提取器")
        || a.contains("wechat-report-extractor")
        || t.contains("wechat-report-extractor")
}

fn looks_like_wechat(title: &str, app_name: &str) -> bool {
    if is_self_window(title, app_name) {
        return false;
    }
    let t = title.trim().to_lowercase();
    let a = app_name.trim().to_lowercase();
    // 优先匹配微信客户端进程/窗口类名（Linux: wechat / weixin，Windows: 标题为 微信 / WeChat）
    let class_is_wechat = a.split_whitespace().any(|tok| {
        tok == "wechat"
            || tok == "weixin"
            || tok == "wechat.exe"
            || tok == "wechatappex"
            || tok.starts_with("wechat")
            || tok.starts_with("weixin")
    });
    let title_is_wechat = t == "微信" || t == "wechat" || t == "weixin";
    class_is_wechat || title_is_wechat
}

pub fn list_windows() -> Result<Vec<WindowEntry>, String> {
    let mut list = platform::list_windows()?;
    list.sort_by(|a, b| {
        b.is_wechat
            .cmp(&a.is_wechat)
            .then_with(|| (b.width * b.height).cmp(&(a.width * a.height)))
    });
    Ok(list)
}

fn resolve_target_window(
    window_id: Option<u64>,
    target_chat: Option<&str>,
) -> Result<(WindowEntry, bool), String> {
    let windows = list_windows()?;
    if let Some(id) = window_id {
        if let Some(found) = windows.into_iter().find(|w| w.id == id) {
            return Ok((found, false));
        }
        return Err("指定的窗口已关闭或不可见，请刷新窗口列表后重试。".into());
    }

    let chat_query = target_chat.map(str::trim).filter(|s| !s.is_empty());
    if let Some(query) = chat_query {
        let query_lower = query.to_lowercase();
        // 1. 若该群聊已通过「独立窗口」弹出，直接锁定该独立窗口，无需搜索切换
        if let Some(popout) = windows
            .iter()
            .find(|w| w.is_wechat && w.title.to_lowercase().contains(&query_lower))
        {
            return Ok((popout.clone(), false));
        }
        // 2. 否则定位微信主窗口，并标记需要通过 Ctrl+F 自动搜索切群
        let main_win = windows
            .iter()
            .find(|w| {
                w.is_wechat
                    && matches!(
                        w.title.trim().to_lowercase().as_str(),
                        "微信" | "wechat" | "weixin"
                    )
            })
            .or_else(|| windows.iter().find(|w| w.is_wechat))
            .cloned()
            .ok_or_else(|| {
                "未检测到正在运行的微信窗口，请先打开微信（不要最小化），或从下拉列表手动选择窗口。"
                    .to_string()
            })?;
        return Ok((main_win, true));
    }

    windows
        .into_iter()
        .find(|w| w.is_wechat)
        .map(|w| (w, false))
        .ok_or_else(|| {
            "未检测到正在运行的微信窗口，请先打开微信群聊窗口（不要最小化），或从下拉列表手动选择窗口。"
                .into()
        })
}

fn switch_wechat_to_chat(target: &WindowEntry, chat_name: &str) -> Result<(), String> {
    let prev_clip = read_clipboard_text().ok();
    platform::focus_window(target)?;
    thread::sleep(Duration::from_millis(280));

    write_clipboard_text(chat_name)?;
    platform::send_ctrl_key('f')?;
    thread::sleep(Duration::from_millis(240));
    platform::send_ctrl_key('a')?;
    thread::sleep(Duration::from_millis(70));
    platform::send_ctrl_key('v')?;
    thread::sleep(Duration::from_millis(520));
    platform::send_enter()?;
    thread::sleep(Duration::from_millis(480));

    if let Some(old) = prev_clip {
        let _ = write_clipboard_text(&old);
    }
    Ok(())
}

fn rgba_to_inspect(
    rgba: RgbaImage,
    label: String,
    max_slice_height: u32,
    overlap: u32,
) -> Result<ImageInspectResult, String> {
    let width = rgba.width();
    let height = rgba.height();
    let hash = sha256_hex(rgba.as_raw());
    let dyn_img = DynamicImage::ImageRgba8(rgba);
    let data_url = encode_jpeg_data_url(&dyn_img, 90)?;
    let slice_count = compute_slice_count(height, max_slice_height, overlap);
    Ok(ImageInspectResult {
        name: label,
        width,
        height,
        slice_count,
        hash,
        data_url,
    })
}

pub fn capture_window_once(
    window_id: Option<u64>,
    target_chat: Option<String>,
    max_slice_height: u32,
    overlap: u32,
) -> Result<ImageInspectResult, String> {
    let (target, need_switch) = resolve_target_window(window_id, target_chat.as_deref())?;
    if need_switch {
        if let Some(chat) = target_chat.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            switch_wechat_to_chat(&target, chat)?;
        }
    }
    let rgba = platform::capture_window(&target)?;
    let prefix = target_chat
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(12).collect::<String>())
        .unwrap_or_else(|| "微信抓图".into());
    let name = format!("{}_{}.jpg", prefix, Local::now().format("%H%M%S"));
    rgba_to_inspect(rgba, name, max_slice_height, overlap)
}

pub fn capture_window_scroll(
    window_id: Option<u64>,
    target_chat: Option<String>,
    pages: u32,
    scroll_ticks: i32,
    delay_ms: u64,
    max_slice_height: u32,
    overlap: u32,
) -> Result<Vec<ImageInspectResult>, String> {
    let (target, need_switch) = resolve_target_window(window_id, target_chat.as_deref())?;
    let page_count = pages.clamp(1, 15);
    let ticks = scroll_ticks.clamp(1, 20);
    let wait = Duration::from_millis(delay_ms.clamp(250, 3000));

    let mut results: Vec<ImageInspectResult> = Vec::with_capacity(page_count as usize);
    let mut prev_hash: Option<String> = None;

    if need_switch {
        if let Some(chat) = target_chat.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            switch_wechat_to_chat(&target, chat)?;
        }
    } else {
        // 先激活目标窗口，确保滚动事件送达聊天消息区
        let _ = platform::focus_window(&target);
        thread::sleep(Duration::from_millis(220));
    }

    let stamp = Local::now().format("%H%M%S").to_string();
    let prefix = target_chat
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(10).collect::<String>())
        .unwrap_or_else(|| "微信连抓".into());
    for idx in 0..page_count {
        let rgba = platform::capture_window(&target)?;
        let item = rgba_to_inspect(
            rgba,
            format!("{}_{}_第{}屏.jpg", prefix, stamp, idx + 1),
            max_slice_height,
            overlap,
        )?;
        if prev_hash.as_deref() == Some(item.hash.as_str()) {
            // 画面未再变化，说明已滚到聊天记录顶部，自动提前停止
            break;
        }
        prev_hash = Some(item.hash.clone());
        results.push(item);

        if idx + 1 < page_count {
            // 鼠标定位到微信右侧聊天内容区域（避开左侧会话列表），向上滚屏
            let scroll_x = target.x + ((target.width as f64) * 0.65) as i32;
            let scroll_y = target.y + ((target.height as f64) * 0.52) as i32;
            platform::scroll_up_at(scroll_x, scroll_y, ticks)?;
            thread::sleep(wait);
        }
    }

    // 微信向上滚动抓取时，最新消息在第 1 屏，越早消息越靠后；反转为时间从早到晚顺序便于 AI 理解上下文
    results.reverse();
    Ok(results)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{is_self_window, looks_like_wechat};
    use crate::models::WindowEntry;
    use image::RgbaImage;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, ImageFormat, MapState,
        CLIENT_MESSAGE_EVENT,
    };
    use x11rb::protocol::xtest::ConnectionExt as XTestExt;
    use x11rb::rust_connection::RustConnection;

    fn intern(conn: &RustConnection, name: &[u8]) -> Result<u32, String> {
        conn.intern_atom(false, name)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())
            .map(|r| r.atom)
    }

    fn get_u32_prop(conn: &RustConnection, win: u32, atom: u32) -> Option<u32> {
        let reply = conn
            .get_property(false, win, atom, AtomEnum::CARDINAL, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let val = reply.value32()?.next();
        val
    }

    fn get_string_prop(conn: &RustConnection, win: u32, atom: u32) -> String {
        let Ok(cookie) = conn.get_property(false, win, atom, AtomEnum::ANY, 0, 1024) else {
            return String::new();
        };
        let Ok(reply) = cookie.reply() else {
            return String::new();
        };
        if reply.value.is_empty() {
            return String::new();
        }
        String::from_utf8_lossy(&reply.value)
            .trim_matches('\0')
            .replace('\0', " ")
            .trim()
            .to_string()
    }

    pub fn list_windows() -> Result<Vec<WindowEntry>, String> {
        let (conn, screen_num) = RustConnection::connect(None)
            .map_err(|e| format!("无法连接 X11 显示服务（请确认桌面环境支持 X11/XWayland）：{e}"))?;
        let root = conn.setup().roots[screen_num].root;

        let atom_client_list = intern(&conn, b"_NET_CLIENT_LIST")?;
        let atom_net_wm_name = intern(&conn, b"_NET_WM_NAME")?;
        let atom_wm_name = intern(&conn, b"WM_NAME")?;
        let atom_wm_class = intern(&conn, b"WM_CLASS")?;
        let atom_wm_pid = intern(&conn, b"_NET_WM_PID")?;
        let self_pid = std::process::id();

        let prop = conn
            .get_property(false, root, atom_client_list, AtomEnum::WINDOW, 0, 1024)
            .map_err(|e| format!("读取窗口列表失败：{e}"))?
            .reply()
            .map_err(|e| format!("读取窗口列表失败：{e}"))?;

        let Some(win_ids) = prop.value32() else {
            return Ok(Vec::new());
        };

        let mut out = Vec::new();
        for wid in win_ids {
            if get_u32_prop(&conn, wid, atom_wm_pid) == Some(self_pid) {
                continue;
            }
            let Ok(attrs) = conn.get_window_attributes(wid).and_then(|c| Ok(c.reply())) else {
                continue;
            };
            let Ok(attrs) = attrs else {
                continue;
            };
            if attrs.map_state != MapState::VIEWABLE {
                continue;
            }
            let Ok(geom_cookie) = conn.get_geometry(wid) else {
                continue;
            };
            let Ok(geom) = geom_cookie.reply() else {
                continue;
            };
            if geom.width < 120 || geom.height < 120 {
                continue;
            }
            let Ok(trans) = conn.translate_coordinates(wid, root, 0, 0) else {
                continue;
            };
            let Ok(trans) = trans.reply() else {
                continue;
            };

            let mut title = get_string_prop(&conn, wid, atom_net_wm_name);
            if title.is_empty() {
                title = get_string_prop(&conn, wid, atom_wm_name);
            }
            let app_name = get_string_prop(&conn, wid, atom_wm_class);
            if (title.is_empty() && app_name.is_empty()) || is_self_window(&title, &app_name) {
                continue;
            }
            let is_wechat = looks_like_wechat(&title, &app_name);
            out.push(WindowEntry {
                id: wid as u64,
                title: if title.is_empty() {
                    app_name.clone()
                } else {
                    title
                },
                app_name,
                x: trans.dst_x as i32,
                y: trans.dst_y as i32,
                width: geom.width as u32,
                height: geom.height as u32,
                is_wechat,
            });
        }
        Ok(out)
    }

    pub fn focus_window(target: &WindowEntry) -> Result<(), String> {
        let (conn, screen_num) =
            RustConnection::connect(None).map_err(|e| format!("连接 X11 失败：{e}"))?;
        let root = conn.setup().roots[screen_num].root;
        let atom_active = intern(&conn, b"_NET_ACTIVE_WINDOW")?;
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: target.id as u32,
            type_: atom_active,
            data: [1u32, 0, 0, 0, 0].into(),
        };
        let _ = conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        );
        let _ = conn.flush();
        Ok(())
    }

    pub fn capture_window(target: &WindowEntry) -> Result<RgbaImage, String> {
        let (conn, screen_num) =
            RustConnection::connect(None).map_err(|e| format!("连接 X11 失败：{e}"))?;
        let root = conn.setup().roots[screen_num].root;
        let screen_w = conn.setup().roots[screen_num].width_in_pixels as i32;
        let screen_h = conn.setup().roots[screen_num].height_in_pixels as i32;

        // 优先直接抓取目标窗口（若失败则回退到根窗口对应矩形）
        let wid = target.id as u32;
        let direct = conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                wid,
                0,
                0,
                target.width as u16,
                target.height as u16,
                u32::MAX,
            )
            .ok()
            .and_then(|c| c.reply().ok());

        let (raw, width, height) = if let Some(img) = direct {
            (img.data, target.width, target.height)
        } else {
            let x = target.x.clamp(0, screen_w.saturating_sub(1));
            let y = target.y.clamp(0, screen_h.saturating_sub(1));
            let w = (target.width as i32).min(screen_w - x).max(1) as u32;
            let h = (target.height as i32).min(screen_h - y).max(1) as u32;
            let reply = conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    root,
                    x as i16,
                    y as i16,
                    w as u16,
                    h as u16,
                    u32::MAX,
                )
                .map_err(|e| format!("抓取窗口画面失败：{e}"))?
                .reply()
                .map_err(|e| format!("读取窗口像素失败：{e}"))?;
            (reply.data, w, h)
        };

        let pixel_count = (width as usize) * (height as usize);
        if raw.len() < pixel_count * 4 {
            return Err("窗口截图色彩深度不受支持，请改用微信自带截屏。".into());
        }

        // X11 ZPixmap 32-bit 默认为 BGRA/BGRX，转换为 RGBA
        let mut rgba = Vec::with_capacity(pixel_count * 4);
        for chunk in raw.chunks_exact(4).take(pixel_count) {
            rgba.push(chunk[2]);
            rgba.push(chunk[1]);
            rgba.push(chunk[0]);
            rgba.push(255);
        }

        RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| "构造窗口截图缓冲区失败。".to_string())
    }

    pub fn scroll_up_at(x: i32, y: i32, ticks: i32) -> Result<(), String> {
        let (conn, screen_num) =
            RustConnection::connect(None).map_err(|e| format!("连接 X11 失败：{e}"))?;
        let root = conn.setup().roots[screen_num].root;
        conn.warp_pointer(0u32, root, 0, 0, 0, 0, x as i16, y as i16)
            .map_err(|e| format!("移动指针到微信窗口失败：{e}"))?;
        // X11 Button 4 = 向上滚轮
        for _ in 0..ticks {
            conn.xtest_fake_input(4, 4, 0, root, 0, 0, 0)
                .map_err(|e| format!("发送滚轮事件失败：{e}"))?;
            conn.xtest_fake_input(5, 4, 0, root, 0, 0, 0)
                .map_err(|e| format!("发送滚轮事件失败：{e}"))?;
        }
        conn.flush().map_err(|e| format!("刷新 X11 事件失败：{e}"))?;
        Ok(())
    }

    pub fn send_ctrl_key(ch: char) -> Result<(), String> {
        let combo = format!("ctrl+{}", ch.to_ascii_lowercase());
        let status = std::process::Command::new("xdotool")
            .args(["key", "--clearmodifiers", &combo])
            .status()
            .map_err(|e| format!("发送快捷键失败（请确认已安装 xdotool）：{e}"))?;
        if !status.success() {
            return Err(format!("xdotool 发送 {combo} 失败。"));
        }
        Ok(())
    }

    pub fn send_enter() -> Result<(), String> {
        let status = std::process::Command::new("xdotool")
            .args(["key", "--clearmodifiers", "Return"])
            .status()
            .map_err(|e| format!("发送回车键失败（请确认已安装 xdotool）：{e}"))?;
        if !status.success() {
            return Err("xdotool 发送 Return 失败。".into());
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{is_self_window, looks_like_wechat};
    use crate::models::WindowEntry;
    use image::RgbaImage;
    use std::ffi::OsString;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        keybd_event, mouse_event, KEYEVENTF_KEYUP, MOUSEEVENTF_WHEEL, VK_CONTROL, VK_RETURN,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, PrintWindow, SetCursorPos,
        SetForegroundWindow,
    };

    const PW_RENDERFULLCONTENT: u32 = 2;

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return 1;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == std::process::id() {
            return 1;
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return 1;
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if copied <= 0 {
            return 1;
        }
        let title = OsString::from_wide(&buf[..copied as usize])
            .to_string_lossy()
            .trim()
            .to_string();
        if title.is_empty() {
            return 1;
        }

        let mut cls_buf = [0u16; 128];
        let cls_len = GetClassNameW(hwnd, cls_buf.as_mut_ptr(), cls_buf.len() as i32);
        let class_name = if cls_len > 0 {
            OsString::from_wide(&cls_buf[..cls_len as usize])
                .to_string_lossy()
                .trim()
                .to_string()
        } else {
            String::new()
        };

        if is_self_window(&title, &class_name) {
            return 1;
        }

        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let width = (rect.right - rect.left).max(0) as u32;
        let height = (rect.bottom - rect.top).max(0) as u32;
        if width < 120 || height < 120 {
            return 1;
        }

        let list = &mut *(lparam as *mut Vec<WindowEntry>);
        let is_wechat = looks_like_wechat(&title, &class_name)
            || class_name == "WeChatMainWndForPC"
            || class_name == "ChatWnd"
            || class_name.contains("WeChat");
        list.push(WindowEntry {
            id: hwnd as usize as u64,
            title,
            app_name: class_name,
            x: rect.left,
            y: rect.top,
            width,
            height,
            is_wechat,
        });
        1
    }

    pub fn list_windows() -> Result<Vec<WindowEntry>, String> {
        let mut list: Vec<WindowEntry> = Vec::new();
        unsafe {
            EnumWindows(Some(enum_cb), (&mut list as *mut Vec<WindowEntry>) as LPARAM);
        }
        Ok(list)
    }

    pub fn focus_window(target: &WindowEntry) -> Result<(), String> {
        unsafe {
            SetForegroundWindow(target.id as usize as HWND);
        }
        Ok(())
    }

    pub fn capture_window(target: &WindowEntry) -> Result<RgbaImage, String> {
        let hwnd = target.id as usize as HWND;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            if GetWindowRect(hwnd, &mut rect) == 0 {
                return Err("获取微信窗口位置失败。".into());
            }
        }
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;

        unsafe {
            let screen_dc = GetDC(std::ptr::null_mut());
            if screen_dc.is_null() {
                return Err("获取屏幕设备上下文失败。".into());
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmp = CreateCompatibleBitmap(screen_dc, width as i32, height as i32);
            let old = SelectObject(mem_dc, bmp);

            let ok = PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT) != 0;
            if !ok {
                let _ = BitBlt(
                    mem_dc,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    screen_dc,
                    rect.left,
                    rect.top,
                    SRCCOPY,
                );
            }

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed()],
            };

            let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
            let lines = GetDIBits(
                mem_dc,
                bmp,
                0,
                height,
                bgra.as_mut_ptr() as *mut _,
                &mut bmi,
                DIB_RGB_COLORS,
            );

            SelectObject(mem_dc, old);
            DeleteObject(bmp);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);

            if lines == 0 {
                return Err("读取窗口像素数据失败。".into());
            }

            let mut rgba = Vec::with_capacity(bgra.len());
            for chunk in bgra.chunks_exact(4) {
                rgba.push(chunk[2]);
                rgba.push(chunk[1]);
                rgba.push(chunk[0]);
                rgba.push(255);
            }
            RgbaImage::from_raw(width, height, rgba)
                .ok_or_else(|| "构造窗口截图缓冲区失败。".to_string())
        }
    }

    pub fn scroll_up_at(x: i32, y: i32, ticks: i32) -> Result<(), String> {
        unsafe {
            SetCursorPos(x, y);
            let delta = (ticks * 120) as u32;
            mouse_event(MOUSEEVENTF_WHEEL, 0, 0, delta, 0);
        }
        Ok(())
    }

    pub fn send_ctrl_key(ch: char) -> Result<(), String> {
        let vk = ch.to_ascii_uppercase() as u8;
        unsafe {
            keybd_event(VK_CONTROL as u8, 0, 0, 0);
            keybd_event(vk, 0, 0, 0);
            keybd_event(vk, 0, KEYEVENTF_KEYUP, 0);
            keybd_event(VK_CONTROL as u8, 0, KEYEVENTF_KEYUP, 0);
        }
        Ok(())
    }

    pub fn send_enter() -> Result<(), String> {
        unsafe {
            keybd_event(VK_RETURN as u8, 0, 0, 0);
            keybd_event(VK_RETURN as u8, 0, KEYEVENTF_KEYUP, 0);
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use crate::models::WindowEntry;
    use image::RgbaImage;

    pub fn list_windows() -> Result<Vec<WindowEntry>, String> {
        Err("当前系统暂不支持自动抓取窗口，请使用剪贴板粘贴或拖拽截图。".into())
    }

    pub fn focus_window(_target: &WindowEntry) -> Result<(), String> {
        Ok(())
    }

    pub fn capture_window(_target: &WindowEntry) -> Result<RgbaImage, String> {
        Err("当前系统暂不支持自动抓取窗口，请使用剪贴板粘贴或拖拽截图。".into())
    }

    pub fn scroll_up_at(_x: i32, _y: i32, _ticks: i32) -> Result<(), String> {
        Err("当前系统暂不支持自动滚屏。".into())
    }

    pub fn send_ctrl_key(_ch: char) -> Result<(), String> {
        Err("当前系统暂不支持自动切换微信群聊。".into())
    }

    pub fn send_enter() -> Result<(), String> {
        Err("当前系统暂不支持自动切换微信群聊。".into())
    }
}
