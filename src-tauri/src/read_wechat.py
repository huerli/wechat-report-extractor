import contextlib
import json
import os
import re
import sys
import tempfile
from datetime import datetime


def messages_in_range(db, username, start, end):
    # 复用已锁定版本的分片查询与消息解码，按消息时间在数据库内筛选。
    def query(tables):
        rows = []
        for conn, table in tables:
            # 定时任务不能在单个分片查询失败时将游标推进到下一时段。
            rows.extend(conn.execute(
                "SELECT local_id, local_type, real_sender_id, create_time, message_content, "
                "source, packed_info_data, compress_content, server_id, sort_seq, ? AS shard "
                f"FROM {table} WHERE create_time > ? AND create_time <= ? AND local_type IN (1, 3)",
                (db._shard_label(conn), start, end),
            ).fetchall())
        return rows

    result = db._run_msg_query(
        username,
        lambda tables: (query(tables), db._shard_maps(tables)),
    )
    if result is None:
        raise ValueError("当前微信账号中没有目标会话的消息库。")
    if result:
        rows, maps = result
        rows.sort(key=lambda row: (row["create_time"], row["sort_seq"]))
        for row in rows:
            message = db._msg_row_to_dict(row, maps)
            message["sourceId"] = (
                f"server:{row['server_id']}" if row["server_id"] else
                f"local:{row['shard']}:{row['local_id']}:{row['sort_seq']}"
            )
            yield message


def resolve_senders(db, username, names, rows):
    candidates = {row["sender_username"] for row in rows if row.get("sender_username")}
    if db.wxid:
        candidates.add(db.wxid)
    if username != "filehelper" and not username.endswith("@chatroom"):
        candidates.add(username)

    senders = set()
    pending = []
    for name in names:
        if name == "我" and db.wxid:
            senders.add(db.wxid)
        elif name in candidates:
            senders.add(name)
        else:
            pending.append(name)
    if not pending:
        return senders

    if username.endswith("@chatroom"):
        candidates.update(member["username"] for member in db.get_group_members(username))
    senders.update(name for name in pending if name in candidates)
    pending = [name for name in pending if name not in candidates]
    if not pending:
        return senders
    conn = db._contact_conn()
    try:
        for name in pending:
            rows = conn.execute(
                "SELECT username FROM contact WHERE nick_name=? OR remark=? OR alias=?",
                (name, name, name),
            ) if conn else []
            matches = {user for (user,) in rows if user in candidates}
            if len(matches) > 1:
                raise ValueError(f"会话中有多个发送者名为「{name}」，请使用微信号或用户 ID。")
            if not matches:
                raise ValueError(f"未在此会话找到发送者「{name}」，请检查昵称、备注或微信号。")
            senders.update(matches)
    finally:
        if conn:
            conn.close()
    return senders


def read_chat(chat, start_text, end_text, sender_name, account):
    start, end = int(start_text), int(end_text)
    if start > end:
        return {"error": "开始时间不能晚于截止时间。"}
    try:
        from wechatauto import WeChatDB
    except ImportError:
        return {"error": "请在采集器的 Python 环境安装 wechatauto-replica。"}
    with tempfile.TemporaryDirectory(prefix="wechat-collector-") as workdir:
        os.environ["WECHATAUTO_KEYS_DIR"] = os.path.join(workdir, "keys")
        db = WeChatDB(workdir=os.path.join(workdir, "db"), account=account or None)
        if account and db.account != account:
            return {"error": "微信读取器切换到了其他账号，请确认指定账号已登录。"}
        if chat in ("filehelper", "文件传输助手"):
            username = "filehelper"
        elif chat.startswith("wxid_") or chat.endswith("@chatroom"):
            username = chat
        else:
            matches = {
                hit["username"]
                for hit in db.search_contact(chat)
                if chat in (hit.get("nick_name"), hit.get("remark"), hit.get("username"), hit.get("alias"))
            }
            if len(matches) != 1:
                return {"error": "请填写准确的会话名称。若有重名，请改用微信 ID 或群聊 ID。"}
            username = matches.pop()

        rows = messages_in_range(db, username, start, end)
        target_senders = None
        if sender_name.strip():
            selectors = list(dict.fromkeys(
                name.strip() for name in re.split(r"[,，]", sender_name) if name.strip()
            ))
            if not selectors:
                return {"error": "请在逗号之间填写发送者。"}
            rows = list(rows)
            try:
                target_senders = resolve_senders(db, username, selectors, rows)
            except ValueError as exc:
                return {"error": str(exc)}

        names = {}
        messages = []
        image_count = 0
        for row in rows:
            sender = row.get("sender_username") or ""
            if target_senders is not None and sender not in target_senders:
                continue
            if row["type"] == "图片":
                image_count += 1
                continue
            content = row.get("content")
            if row["type"] != "文本" or not isinstance(content, str) or not content.strip():
                continue
            if sender not in names:
                name = db.get_nickname(sender) if sender else ""
                names[sender] = re.sub(r"[\s:：]+", "_", (name or "未知发送者").strip())[:24]
            stamp = datetime.fromtimestamp(row["create_time"]).strftime("%Y-%m-%d %H:%M:%S")
            body = "\n".join(line for line in content.strip().splitlines() if line.strip())
            messages.append({"sourceId": row["sourceId"], "text": f"{names[sender]} {stamp}\n{body}"})
        return {"account": db.wxid, "chatId": username, "messages": messages, "imageCount": image_count}


output = sys.stdout
with open(os.devnull, "w", encoding="utf-8") as sink:
    with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
        try:
            result = read_chat(*sys.argv[1:6])
        except Exception:
            result = {"error": "读取微信本地消息失败。请确认微信与采集器使用同一 Windows 用户，且目标会话已同步。"}
print(json.dumps({"kind": "error" if "error" in result else "complete", **result}), file=output)
