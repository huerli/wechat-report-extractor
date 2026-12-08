import base64
import contextlib
import io
import json
import os
import re
import sys
import tempfile
from datetime import datetime
from pathlib import Path


def read_image(media, username, row):
    from PIL import Image

    with tempfile.TemporaryDirectory(prefix="image-") as directory:
        saved = media.download_image(
            username, row["local_id"], save_dir=directory, tier="best", shard=row.get("shard"),
        )
        if not saved:
            return None
        path = Path(saved)
        data = path.read_bytes()
    with Image.open(io.BytesIO(data)) as image:
        image_format = image.format
        if image_format == "GIF":
            # 截图队列读取动图的第一帧。
            frame = io.BytesIO()
            image.convert("RGBA").save(frame, format="PNG")
            data = frame.getvalue()
            image_format = "PNG"
    mime = {"JPEG": "jpeg", "PNG": "png", "WEBP": "webp", "BMP": "bmp"}.get(image_format)
    if not mime:
        return None
    stamp = datetime.fromtimestamp(row["create_time"]).strftime("%Y-%m-%d %H:%M:%S")
    quality = "缩略图" if path.stem.endswith("_thumb") else "图片"
    return {
        "name": f"微信{quality} {stamp}",
        "dataUrl": f"data:image/{mime};base64,{base64.b64encode(data).decode('ascii')}",
    }


def messages_in_range(db, username, start, end):
    # 复用已锁定版本的分片查询与消息解码，按消息时间在数据库内筛选。
    result = db._run_msg_query(
        username,
        lambda tables: (
            db._shard_rows(
                tables, "WHERE create_time BETWEEN ? AND ? AND local_type IN (1, 3)",
                (start, end), order_ext="ORDER BY create_time ASC, sort_seq ASC, local_id ASC",
            ),
            db._shard_maps(tables),
        ),
    )
    if result:
        rows, maps = result
        rows.sort(key=lambda row: (row["create_time"], row["sort_seq"]))
        for row in rows:
            yield db._msg_row_to_dict(row, maps)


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


def read_chat(chat, start_text, end_text, sender_name, send_image):
    try:
        start_time = datetime.fromisoformat(start_text)
        end_time = datetime.fromisoformat(end_text) if end_text else datetime.now()
        if start_time.tzinfo or end_time.tzinfo or start_time > end_time:
            raise ValueError
        start, end = int(start_time.timestamp()), int(end_time.timestamp())
    except (ValueError, OSError, OverflowError):
        return {"error": "请填写有效的开始时间，截止时间不能早于开始时间。"}

    try:
        from wechatauto import MediaDownloader, WeChatDB
    except ModuleNotFoundError:
        return {"error": "请先按 README 安装 wechatauto-replica 及其依赖。"}

    with tempfile.TemporaryDirectory(prefix="wechat-report-") as cache:
        tempfile.tempdir = cache
        os.environ["WECHATAUTO_KEYS_DIR"] = os.path.join(cache, "keys")
        db = WeChatDB(workdir=os.path.join(cache, "db"))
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
        blocks = []
        unavailable_images = 0
        media = MediaDownloader(db, save_dir=os.path.join(cache, "images"), image_key_scan_timeout=8)
        for row in rows:
            sender = row.get("sender_username") or ""
            if target_senders is not None and sender not in target_senders:
                continue
            if row.get("type") == "图片":
                try:
                    image = read_image(media, username, row)
                except Exception:
                    image = None
                if image:
                    send_image(image, len(blocks))
                else:
                    unavailable_images += 1
                continue
            content = row.get("content")
            if row.get("type") != "文本" or not isinstance(content, str) or not content.strip():
                continue
            if sender not in names:
                name = db.get_nickname(sender) if sender else ""
                names[sender] = re.sub(r"[\s:：]+", "_", (name or "未知发送者").strip())[:24]
            stamp = datetime.fromtimestamp(row["create_time"]).strftime("%Y-%m-%d %H:%M:%S")
            body = "\n".join(line for line in content.strip().splitlines() if line.strip())
            blocks.append(f"{names[sender]} {stamp}\n{body}")
        return {
            "count": len(blocks),
            "textBlocks": blocks,
            "unavailableImages": unavailable_images,
        }


output = sys.stdout


def send_image(image, after_text):
    print(json.dumps({"kind": "image", "image": image, "afterText": after_text}), file=output, flush=True)


with open(os.devnull, "w", encoding="utf-8") as sink:
    with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
        try:
            result = read_chat(*sys.argv[1:5], send_image=send_image)
        except Exception:
            result = {"error": "读取微信本地消息失败。请确认电脑版微信已登录，且该会话在本机有历史记录。"}
print(json.dumps({"kind": "error" if "error" in result else "complete", **result}))
