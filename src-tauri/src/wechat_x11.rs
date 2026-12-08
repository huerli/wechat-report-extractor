use std::{
    error::Error,
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{
        res::ConnectionExt as _,
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::{
            Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, KeyButMask, Window,
            KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
        },
        xtest::ConnectionExt as _,
        Event,
    },
    rust_connection::RustConnection,
    CURRENT_TIME, NONE,
};

type XResult<T> = Result<T, Box<dyn Error>>;

pub fn is_available() -> bool {
    std::env::var_os("DISPLAY").is_some()
        && std::env::var("XDG_SESSION_TYPE").as_deref() != Ok("wayland")
}

pub fn copy_selection() -> Result<String, String> {
    if !is_available() {
        return Err("自动读取已选消息需要 X11 桌面。当前可使用「从剪贴板导入」。".into());
    }
    copy_selection_x11().map_err(|error| format!("读取微信已选消息失败：{error}"))
}

fn copy_selection_x11() -> XResult<String> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let active = atom(&conn, b"_NET_ACTIVE_WINDOW")?;
    let stacking = atom(&conn, b"_NET_CLIENT_LIST_STACKING")?;
    let wm_name = atom(&conn, b"_NET_WM_NAME")?;
    let clipboard = atom(&conn, b"CLIPBOARD")?;
    let previous = active_window(&conn, root, active)?;
    let desktop = atom(&conn, b"_NET_CURRENT_DESKTOP")?;
    let window_desktop = atom(&conn, b"_NET_WM_DESKTOP")?;
    let current_desktop = read_number(&conn, root, desktop, AtomEnum::CARDINAL)?;

    let windows = conn
        .get_property(false, root, stacking, AtomEnum::WINDOW, 0, 1024)?
        .reply()?;
    let mut candidates: Vec<_> = windows.value32().into_iter().flatten().collect();
    candidates.retain(|&window| window != previous);
    candidates.push(previous);
    let wechat = candidates
        .into_iter()
        .rev()
        .find(|&window| {
            window != NONE
                && on_desktop(&conn, window, window_desktop, current_desktop)
                && is_chat_window(&conn, window, wm_name).unwrap_or(false)
        })
        .ok_or("请在当前桌面打开微信，在目标会话中多选要读取的消息。")?;

    let clients = conn.res_query_clients()?.reply()?.clients;
    let client = clients
        .iter()
        .find(|client| wechat & !client.resource_mask == client.resource_base)
        .ok_or("无法确认微信窗口所属的 X11 客户端。")?;
    conn.xfixes_query_version(5, 0)?.reply()?;
    conn.xfixes_select_selection_input(root, clipboard, SelectionEventMask::SET_SELECTION_OWNER)?
        .check()?;
    let (control, letter) = copy_keycodes(&conn)?;

    if previous != wechat {
        activate(&conn, root, active, wechat, previous)?;
        if !wait_for(Duration::from_millis(750), || {
            Ok(active_window(&conn, root, active)? == wechat)
        })? {
            return Err("无法切换到微信窗口。请确认微信窗口可见后重试。".into());
        }
    }

    let captured = (|| -> XResult<String> {
        let pointer = conn.query_pointer(root)?.reply()?;
        if (u16::from(pointer.mask)
            & u16::from(
                KeyButMask::SHIFT | KeyButMask::CONTROL | KeyButMask::MOD1 | KeyButMask::MOD4,
            ))
            != 0
        {
            return Err("请先松开键盘上的修饰键，再读取已选消息。".into());
        }
        while conn.poll_for_event()?.is_some() {}
        if active_window(&conn, root, active)? != wechat {
            return Err("微信窗口已失去焦点，请重试。".into());
        }
        for (event, keycode) in [
            (KEY_PRESS_EVENT, control),
            (KEY_PRESS_EVENT, letter),
            (KEY_RELEASE_EVENT, letter),
            (KEY_RELEASE_EVENT, control),
        ] {
            conn.xtest_fake_input(event, keycode, CURRENT_TIME, NONE, 0, 0, 0)?;
        }
        conn.flush()?;

        let mut owner = NONE;
        if !wait_for(Duration::from_millis(1400), || {
            while let Some(event) = conn.poll_for_event()? {
                if let Event::XfixesSelectionNotify(event) = event {
                    if event.selection == clipboard
                        && event.owner != NONE
                        && event.owner & !client.resource_mask == client.resource_base
                    {
                        owner = event.owner;
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })? {
            return Err("微信未复制新内容。请使用微信的「多选」勾选消息；若出现复制提示，请先在微信中确认。".into());
        }

        if conn.get_selection_owner(clipboard)?.reply()?.owner != owner {
            return Err("剪贴板在读取时被其他程序替换，请重试。".into());
        }
        let text = super::super::clipboard_watch::read_clipboard_text()?;
        if conn.get_selection_owner(clipboard)?.reply()?.owner != owner {
            return Err("剪贴板在读取时被其他程序替换，请重试。".into());
        }
        Ok(text)
    })();

    // 用户在这段时间内切到其他窗口时，不改变其焦点。
    if previous != NONE
        && previous != wechat
        && active_window(&conn, root, active).ok() == Some(wechat)
    {
        let _ = activate(&conn, root, active, previous, wechat);
    }
    captured
}

fn atom(conn: &RustConnection, name: &[u8]) -> XResult<Atom> {
    Ok(conn.intern_atom(false, name)?.reply()?.atom)
}

fn read_number(
    conn: &RustConnection,
    window: Window,
    atom: Atom,
    kind: AtomEnum,
) -> XResult<Option<u32>> {
    let value = conn
        .get_property(false, window, atom, kind, 0, 1)?
        .reply()?;
    Ok(value.value32().and_then(|mut values| values.next()))
}

fn active_window(conn: &RustConnection, root: Window, active: Atom) -> XResult<Window> {
    Ok(read_number(conn, root, active, AtomEnum::WINDOW)?.unwrap_or(NONE))
}

fn on_desktop(conn: &RustConnection, window: Window, property: Atom, current: Option<u32>) -> bool {
    match read_number(conn, window, property, AtomEnum::CARDINAL) {
        Ok(Some(desktop)) => Some(desktop) == current || desktop == u32::MAX,
        _ => false,
    }
}

fn is_chat_window(conn: &RustConnection, window: Window, wm_name: Atom) -> XResult<bool> {
    let attributes = conn.get_window_attributes(window)?.reply()?;
    if attributes.map_state != x11rb::protocol::xproto::MapState::VIEWABLE {
        return Ok(false);
    }
    let class = conn
        .get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)?
        .reply()?;
    if !class
        .value
        .split(|&byte| byte == 0)
        .any(|part| part.eq_ignore_ascii_case(b"wechat"))
    {
        return Ok(false);
    }
    let name = conn
        .get_property(false, window, wm_name, AtomEnum::ANY, 0, 64)?
        .reply()?;
    Ok(matches!(
        std::str::from_utf8(&name.value),
        Ok("微信" | "WeChat" | "搜索聊天记录" | "Search Chat History")
    ))
}

fn activate(
    conn: &RustConnection,
    root: Window,
    active: Atom,
    target: Window,
    previous: Window,
) -> XResult<()> {
    let event = ClientMessageEvent::new(32, target, active, [2, CURRENT_TIME, previous, 0, 0]);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )?
    .check()?;
    conn.flush()?;
    Ok(())
}

fn copy_keycodes(conn: &RustConnection) -> XResult<(u8, u8)> {
    let setup = conn.setup();
    let first = setup.min_keycode;
    let keys = conn
        .get_keyboard_mapping(first, setup.max_keycode - first + 1)?
        .reply()?;
    let keycode = |symbols: &[u32]| {
        keys.keysyms
            .chunks(usize::from(keys.keysyms_per_keycode))
            .position(|key| key.iter().any(|symbol| symbols.contains(symbol)))
            .map(|index| first + index as u8)
    };
    Ok((
        keycode(&[0xffe3]).ok_or("找不到左 Ctrl 键。")?,
        keycode(&[u32::from(b'c'), u32::from(b'C')]).ok_or("找不到 C 键。")?,
    ))
}

fn wait_for(timeout: Duration, mut ready: impl FnMut() -> XResult<bool>) -> XResult<bool> {
    let deadline = Instant::now() + timeout;
    while !ready()? {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(true)
}
