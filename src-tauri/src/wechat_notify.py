import contextlib
import json
import os
import sys

output = sys.stdout


def emit(payload):
    print(json.dumps(payload, ensure_ascii=False), file=output, flush=True)


# Windows Restart Manager is used only to query which process has the
# session/contact databases open. Never close or restart applications.
def owners(paths):
    import ctypes as ct
    from ctypes import wintypes as wt

    class Info(ct.Structure):
        _fields_ = [
            ("pid", wt.DWORD), ("started", wt.FILETIME), ("name", wt.WCHAR * 256),
            ("service", wt.WCHAR * 64), ("kind", wt.DWORD), ("status", wt.DWORD),
            ("sid", wt.DWORD), ("restart", wt.BOOL),
        ]

    rm = ct.WinDLL("rstrtmgr")
    handle = wt.DWORD()
    if rm.RmStartSession(ct.byref(handle), 0, ct.create_unicode_buffer(33)):
        raise RuntimeError()
    try:
        files = (wt.LPCWSTR * len(paths))(*paths)
        if rm.RmRegisterResources(handle, len(paths), files, 0, None, 0, None):
            raise RuntimeError()
        needed, count, flags = wt.UINT(), wt.UINT(32), wt.DWORD()
        info = (Info * count.value)()
        if rm.RmGetList(handle, ct.byref(needed), ct.byref(count), info, ct.byref(flags)):
            raise RuntimeError()
        return {i.pid for i in info[:count.value]}
    finally:
        rm.RmEndSession(handle)


def active_wechat():
    # Bind even a tray-hidden desktop window. Never select another application
    # by its title or guess the logged-in account from the newest directory.
    import psutil
    import win32gui
    import win32process
    from pathlib import Path
    from wechatauto.db import auto_detect_db_dir, _find_account_dirs

    windows = []

    def collect(hwnd, _):
        if (win32gui.GetWindowText(hwnd) in ("微信", "Weixin", "WeChat")
                and win32gui.GetClassName(hwnd).endswith("QWindowIcon")):
            left, top, right, bottom = win32gui.GetWindowRect(hwnd)
            pid = win32process.GetWindowThreadProcessId(hwnd)[1]
            if (right - left >= 350 and bottom - top >= 350
                    and psutil.Process(pid).name().lower() == "weixin.exe"):
                windows.append((hwnd, pid))
        return True

    win32gui.EnumWindows(collect, None)
    (hwnd, pid), = windows
    root = auto_detect_db_dir()
    if not root:
        raise ValueError()
    active = []
    for directory in _find_account_dirs(root):
        files = [str(p) for p in (Path(directory) / "db_storage").glob("*/*.db")
                 if p.name in ("contact.db", "session.db")]
        if files and pid in owners(files):
            active.append(os.path.basename(directory))
    account, = active
    return hwnd, pid, root, account


def resolve_recipient(db, recipient):
    import hashlib
    alias = recipient["wechatId"]
    if not alias or alias != alias.strip() or "@" in alias:
        raise ValueError()
    with contextlib.closing(db._contact_conn()) as conn:
        row, = conn.execute(
            "SELECT username,alias,remark,nick_name,local_type,delete_flag,verify_flag,flag "
            "FROM contact WHERE alias=? COLLATE BINARY OR username=? COLLATE BINARY",
            (alias, alias),
        )
        uid = row["username"]
        display = row["remark"] or row["nick_name"]
        if (not uid or not display or uid == db.wxid or "@" in uid or row["alias"] != alias
                or row["local_type"] != 1 or row["delete_flag"] != 0
                or row["verify_flag"] != 0 or not (row["flag"] & 1)):
            raise ValueError()
        pin = hashlib.sha256(b"\0".join(x.encode() for x in (db.wxid, uid, alias))).hexdigest()
        if pin != recipient["binding"]:
            raise ValueError()
        # Display names only disqualify ambiguous chats. They never identify a recipient.
        if conn.execute(
            "SELECT 1 FROM contact WHERE username<>? AND (nick_name IN (?,?) OR "
            "remark IN (?,?) OR alias IN (?,?) OR username IN (?,?)) LIMIT 1",
            (uid,) + (display, alias) * 4,
        ).fetchone():
            raise ValueError()
    return uid, display


def session(db, uid):
    rel, = [r for r, path, _ in db._db_files if os.path.basename(path) == "session.db"]
    with contextlib.closing(db._open(rel)) as conn:
        row, = conn.execute(
            "SELECT type,is_hidden,draft,last_msg_locald_id,last_timestamp,"
            "last_msg_sender,summary FROM SessionTable WHERE username=? COLLATE BINARY",
            (uid,),
        )
        if row["type"] != 0 or row["is_hidden"] != 0 or row["draft"]:
            raise ValueError()
        return row


def open_recipient(ui, alias, uid, display):
    import time
    if not ui.back_to_chat_tab():
        raise ValueError()
    box = ui._search_box(ui._win, expand=True)
    if box is None or ui._read_edit_value(box) != "" or not ui._set_text(box, alias):
        raise ValueError()
    time.sleep(0.8)
    # Do not use quick_send/open_chat here: both can choose the first fuzzy hit.
    # Only the bound personal contact may be selected. No OCR fallback.
    rows = ui._collect_results(alias)
    def exact(row):
        import re
        if row["section"] != "联系人":
            return False
        if row["aid"] == "search_item_" + uid and row["name"] == display:
            return True
        # Some versions expose the ID on the same line, some on a second line.
        return re.fullmatch(re.escape(display) + r"\s+微信号[:：]\s*" + re.escape(alias),
                            row["cell"].Name.strip()) is not None

    match, = [r for r in rows if exact(r)]
    if not ui._click_ctrl(match["cell"]):
        raise ValueError()
    time.sleep(0.8)
    if ui.current_chat() != display:
        raise ValueError()


def deliver(request, db, target, uid, display):
    import time
    import win32gui
    import win32con
    from datetime import datetime, timezone, timedelta
    from wechatauto.uia_driver import WeChatUIA, _clean_chat_name

    class BoundWindow(WeChatUIA):
        def _auto_login(self):
            return False

    hwnd = target[0]
    hidden = not win32gui.IsWindowVisible(hwnd)
    minimized = win32gui.IsIconic(hwnd)
    ui = BoundWindow(hwnd=hwnd)
    text = request["message"]
    attempted = False
    try:
        if hidden or minimized:
            win32gui.ShowWindow(hwnd, win32con.SW_RESTORE)
        if not ui.ensure_window() or ui.window_kind() != "main" or not ui._force_foreground(hwnd):
            return "window"
        open_recipient(ui, request["recipient"]["wechatId"], uid, display)
        if active_wechat() != target or resolve_recipient(db, request["recipient"]) != (uid, display):
            return "recipient"
        before = session(db, uid)
        edit = ui._chat_input()
        if (not edit or edit.AutomationId.split(".")[-1] != "chat_input_field"
                or _clean_chat_name(edit.Name) != display or ui._read_edit_value(edit) != ""):
            return "window"
        if not ui._click_ctrl(edit) or not edit.HasKeyboardFocus or not ui._set_text(edit, text):
            return "window"
        # Check the actual input and focus immediately before the only Enter.
        if (ui._read_edit_value(edit) != text or _clean_chat_name(edit.Name) != display
                or win32gui.GetForegroundWindow() != hwnd or not edit.HasKeyboardFocus
                or datetime.now(timezone(timedelta(hours=8))).strftime("%Y-%m-%dT%H") != request["slot"]):
            return "window"
        attempted = True
        edit.SendKeys("{Enter}", waitTime=0.05)
        for _ in range(10):
            time.sleep(1)
            after = session(db, uid)
            if (after["last_msg_locald_id"] != before["last_msg_locald_id"]
                    and after["last_timestamp"] >= before["last_timestamp"]
                    and after["last_msg_sender"] == db.wxid and after["summary"] == text):
                return "sent"
        return "unknown"
    except Exception:
        return "unknown" if attempted else "window"
    finally:
        if win32gui.GetForegroundWindow() == hwnd:
            if hidden:
                win32gui.ShowWindow(hwnd, win32con.SW_HIDE)
            elif minimized:
                win32gui.ShowWindow(hwnd, win32con.SW_MINIMIZE)


def report_notification():
    import tempfile
    tempfile.tempdir = os.getcwd()
    try:
        from wechatauto.db import WeChatDB
        request = json.load(sys.stdin.buffer)
        target = active_wechat()
        db = WeChatDB(db_dir=target[2], account=target[3], workdir=os.path.join(os.getcwd(), "db"))
        if db.account != target[3]:
            return "recipient"
        uid, display = resolve_recipient(db, request["recipient"])
        session(db, uid)
    except ImportError:
        return "dependency"
    except Exception:
        return "recipient"
    if request["send"] is False:
        return "checked"
    if request["send"] is True and request["message"] and request["slot"]:
        return deliver(request, db, target, uid, display)
    return "window"


with open(os.devnull, "w", encoding="utf-8") as sink:
    with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
        if sys.argv[1:] == ["--report"]:
            result = report_notification()
            print(result, file=output, flush=True)
            sys.exit(0 if result in ("checked", "sent") else 1)

        try:
            from wechatauto.guia import quick_send
        except ImportError:
            emit({"ok": False, "code": "missing_dependency"})
            sys.exit(2)

        if len(sys.argv) < 3:
            emit({"ok": False, "error": "缺少目标会话或消息内容"})
            sys.exit(1)

        chat, message = sys.argv[1], sys.argv[2]
        if not chat.strip() or not message.strip():
            emit({"ok": False, "error": "目标会话或消息内容为空"})
            sys.exit(1)

        try:
            result = quick_send(message, chat, verify=True)
        except Exception as exc:
            emit({"ok": False, "error": str(exc).strip()})
            sys.exit(1)

        if result:
            emit({"ok": True})
            sys.exit(0)

        reason = ""
        if isinstance(result, dict):
            reason = str(result.get("message") or "").strip()
        elif result is not None:
            reason = str(result).strip()
        emit({"ok": False, "error": reason})
        sys.exit(1)
