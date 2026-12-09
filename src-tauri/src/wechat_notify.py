import contextlib
import json
import os
import sys

output = sys.stdout


def emit(payload):
    print(json.dumps(payload, ensure_ascii=False), file=output, flush=True)


with open(os.devnull, "w", encoding="utf-8") as sink:
    with contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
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
