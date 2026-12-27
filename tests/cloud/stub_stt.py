#!/usr/bin/env python3
"""Заглушка /audio/transcriptions для проверки повторов и параллельности.
Использование: stub_stt.py <порт> <сценарий>
Сценарий — ответы по очереди через запятую (последний повторяется):
  200[:задержка]  403  402f (402 in-flight)  402c (402 кредиты)  401  429  500  503  hang
Лог запросов (время начала/конца, код) — в /tmp/opencode/nt/stub.log."""
import json, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port = int(sys.argv[1])
scenario = sys.argv[2].split(",")
lock = threading.Lock()
counter = [0]
T0 = time.time()
import os
os.makedirs("/tmp/opencode/nt", exist_ok=True)
log = open(sys.argv[3], "a", buffering=1)

BODIES = {
    "403": (403, {"success": False, "error": "Access denied by security policy."}),
    "402f": (402, {"error": {"message": "This request would exceed your available credits given your current in-flight requests. Retry after in-flight requests settle, or add credits.", "code": 402}}),
    "402c": (402, {"error": {"message": "Insufficient credits. Add more using https://openrouter.ai/settings/credits", "code": 402}}),
    "401": (401, {"error": {"message": "No auth credentials found", "code": 401}}),
    "429": (429, {"error": {"message": "Rate limit exceeded", "code": 429}}),
    "500": (500, {"error": {"message": "Internal error", "code": 500}}),
    "503": (503, {"error": {"message": "Provider returned error", "code": 503}}),
}


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        left = n
        while left > 0:
            chunk = self.rfile.read(min(65536, left))
            if not chunk:
                break
            left -= len(chunk)
        with lock:
            i = counter[0]
            counter[0] += 1
        item = scenario[min(i, len(scenario) - 1)]
        t_in = time.time() - T0
        if item == "hang":
            time.sleep(30)
            return
        if item.startswith("200"):
            delay = float(item.split(":")[1]) if ":" in item else 0.0
            time.sleep(delay)
            code, body = 200, {"text": "привет, это проверка распознавания"}
        else:
            code, body = BODIES[item]
        data = json.dumps(body, ensure_ascii=False).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        log.write("req#%d item=%s in=%.2f out=%.2f code=%d authorization=%s\n" % (i, item, t_in, time.time() - T0, code, "present" if self.headers.get("Authorization") else "absent"))


with ThreadingHTTPServer(("127.0.0.1", port), H) as srv:
    if len(sys.argv) > 4:
        with open(sys.argv[4], "w") as f:
            print(srv.server_address[1], file=f)
    srv.serve_forever()
