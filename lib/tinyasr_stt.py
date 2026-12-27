#!/usr/bin/env python3
"""OpenAI-совместимый /v1/audio/transcriptions поверх локального TinyASR (ru).

Опциональный второй STT-сервис для Nata (whisper-dictate). Не заменяет GigaAM
(:19001) — работает рядом на :19002. Чтобы переключить Nata, в
~/.config/whisper-dictate/dictate.conf заменить порт в CLOUD_URL на 19002
(вернуть — снова 19001). Сервер не ходит в облако.

Модель: ~/WORKSPACE/projects/tinyasr-bench/en-ru-uk.tzf (TinyASR, GPL-3.0)
Библиотека: repo/target/release/libtinyasr.so (Rust, ctypes, c-api).
Перед распознаванием добавляет 0.6 с тишины в начало: без этого TinyASR
иногда срезает первое слово фразы (проверено на диктовках 28.12.2026).
"""
import array
import ctypes
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

DATA = os.path.dirname(os.path.abspath(__file__))
LIB_PATH = os.environ.get("TINYASR_LIB", os.path.join(DATA, "libtinyasr.so"))
MODEL = os.environ.get("TINYASR_MODEL", os.path.join(DATA, "models", "en-ru-uk.tzf"))
VAD = os.environ.get("TINYASR_VAD", os.path.join(DATA, "models", "silero_vad.onnx"))
PARA = os.environ.get("TINYASR_PARA", os.path.join(DATA, "models", "tinypar.tpar"))
LANG = os.environ.get("TINYASR_LANG", "ru")
HOST = os.environ.get("TINYASR_HOST", "127.0.0.1")
PORT = int(os.environ.get("TINYASR_PORT", "19002"))
THREADS = int(os.environ.get("TINYASR_THREADS", "6"))
BEAM = int(os.environ.get("TINYASR_BEAM", "4"))
PAD_MS = int(os.environ.get("TINYASR_PAD_MS", "600"))
SR = 16000

lib = ctypes.CDLL(LIB_PATH)
c_char_p = ctypes.c_char_p
c_size_t = ctypes.c_size_t
c_uint32 = ctypes.c_uint32
c_void_p = ctypes.c_void_p
lib.tinyasr_load_file.argtypes = [c_char_p, c_char_p, c_char_p, c_size_t]
lib.tinyasr_load_file.restype = c_void_p
lib.tinyasr_free.argtypes = [c_void_p]
lib.tinyasr_set_threads.argtypes = [c_void_p, c_uint32]
lib.tinyasr_set_para_file.argtypes = [c_void_p, c_char_p, c_char_p, c_size_t]
lib.tinyasr_set_para_file.restype = ctypes.c_int
lib.tinyasr_file_new.argtypes = [c_void_p, c_char_p, c_uint32, c_char_p, c_size_t]
lib.tinyasr_file_new.restype = c_void_p
lib.tinyasr_file_push.argtypes = [c_void_p, ctypes.POINTER(ctypes.c_float), c_size_t]
lib.tinyasr_file_finish.argtypes = [c_void_p]
lib.tinyasr_file_next.argtypes = [c_void_p]
lib.tinyasr_file_next.restype = c_char_p
lib.tinyasr_file_free.argtypes = [c_void_p]

_m = None
_lock = threading.Lock()


def log(**fields):
    fields["ts"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    print(json.dumps(fields, ensure_ascii=False), file=sys.stderr, flush=True)


def err_text(buf):
    return buf.value.decode("utf-8", "replace")


def load():
    global _m
    if _m is not None:
        return _m
    t0 = time.time()
    err = ctypes.create_string_buffer(512)
    m = lib.tinyasr_load_file(MODEL.encode(), VAD.encode(), err, len(err))
    if not m:
        raise RuntimeError("tinyasr_load_file: " + err_text(err))
    lib.tinyasr_set_threads(m, THREADS)
    if PARA and os.path.isfile(PARA):
        if not lib.tinyasr_set_para_file(m, PARA.encode(), err, len(err)):
            raise RuntimeError("tinyasr_set_para_file: " + err_text(err))
    _m = m
    log(event="model_loaded", seconds=round(time.time() - t0, 2), model=MODEL, threads=THREADS, beam=BEAM)
    return m


def decode_pcm(data: bytes):
    """WAV/FLAC/... -> array('f') 16 кГц моно float32 [-1, 1]."""
    if data[:4] == b"RIFF" and data[8:12] == b"WAVE":
        with wave.open(io.BytesIO(data)) as w:
            if w.getframerate() == SR and w.getnchannels() == 1 and w.getsampwidth() == 2:
                a = array.array("h")
                a.frombytes(w.readframes(w.getnframes()))
                out = array.array("f", (x / 32768.0 for x in a))
                return out
    # FLAC (Nata шлёт FLAC) и всё остальное — через ffmpeg прямо в f32le.
    with tempfile.NamedTemporaryFile(suffix=".in", delete=False) as f:
        f.write(data)
        src = f.name
    dst = src + ".f32"
    try:
        subprocess.run(
            ["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", src, "-ar", str(SR), "-ac", "1", "-f", "f32le", dst],
            check=True, timeout=120,
        )
        with open(dst, "rb") as f:
            raw = f.read()
    finally:
        for p in (src, dst):
            try:
                os.unlink(p)
            except OSError:
                pass
    out = array.array("f")
    out.frombytes(raw)
    return out


def transcribe(data: bytes) -> str:
    m = load()
    pcm = decode_pcm(data)
    pad = int(SR * PAD_MS / 1000)
    if pad > 0:
        pcm = array.array("f", [0.0]) * pad + pcm
    buf = (ctypes.c_float * len(pcm)).from_buffer(pcm)
    err = ctypes.create_string_buffer(512)
    with _lock:
        f = lib.tinyasr_file_new(m, LANG.encode(), BEAM, err, len(err))
        if not f:
            raise RuntimeError("tinyasr_file_new: " + err_text(err))
        try:
            lib.tinyasr_file_push(f, buf, len(pcm))
            lib.tinyasr_file_finish(f)
            pieces = []
            while True:
                p = lib.tinyasr_file_next(f)
                if not p:
                    break
                ws = json.loads(p.decode("utf-8"))
                s = ""
                for w in ws:
                    if s and not w.get("join"):
                        s += " "
                    s += w["text"]
                if s:
                    pieces.append(s)
        finally:
            lib.tinyasr_file_free(f)
    return " ".join(" ".join(pieces).split())


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        pass

    def _json(self, code: int, obj):
        body = json.dumps(obj, ensure_ascii=False).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.rstrip("/") in ("/health", "/v1/health", ""):
            self._json(200, {"status": "ok", "model": "tinyasr-ru", "dir": os.path.dirname(MODEL)})
        else:
            self._json(404, {"error": "not found"})

    def do_POST(self):
        if not self.path.rstrip("/").endswith("/audio/transcriptions"):
            self._json(404, {"error": "not found"})
            return
        length = int(self.headers.get("Content-Length") or 0)
        if length <= 0:
            self._json(400, {"error": "empty body"})
            return
        raw = self.rfile.read(length)
        data = raw
        ctype = self.headers.get("Content-Type", "")
        if "multipart/form-data" in ctype:
            boundary = None
            for part in ctype.split(";"):
                part = part.strip()
                if part.startswith("boundary="):
                    boundary = part.split("=", 1)[1].strip('"')
            if not boundary:
                self._json(400, {"error": "no boundary"})
                return
            sep = b"--" + boundary.encode()
            found = None
            for chunk in raw.split(sep):
                if b"filename=" in chunk:
                    i = chunk.find(b"\r\n\r\n")
                    if i < 0:
                        continue
                    body = chunk[i + 4 :]
                    if body.endswith(b"\r\n"):
                        body = body[:-2]
                    found = body
            if found is None:
                self._json(400, {"error": "no file in multipart"})
                return
            data = found
        t0 = time.time()
        try:
            text = transcribe(data)
            log(event="ok", engine="tinyasr", elapsed=round(time.time() - t0, 2), chars=len(text))
        except Exception as e:  # noqa: BLE001
            log(event="error", error=str(e)[:300])
            self._json(500, {"error": {"message": str(e)[:300], "type": "server_error"}})
            return
        self._json(200, {"text": text})


def main():
    load()
    srv = ThreadingHTTPServer((HOST, PORT), Handler)
    log(event="listening", host=HOST, port=PORT)
    srv.serve_forever()


if __name__ == "__main__":
    main()
