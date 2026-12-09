import sys

try:
    from wechatauto.guia import quick_send
except ImportError:
    sys.exit(2)

chat, message = sys.argv[1:]
if not chat.strip() or not message.strip():
    sys.exit(1)
result = quick_send(message, chat, verify=True)
sys.exit(0 if result else 1)
