#!/usr/bin/env python3
"""Потоковое распознавание TinyASR для живого предпросмотра (Linux).

Читает растущий WAV (16 кГц моно s16, который пишет pw-record), кормит PCM
в tinyasr::Session (стриминг с partial-текстом) и пишет текущий текст в
state-файл:
    status<TAB>recording|done|error|cancelled
    текст...
Файл --stop создаёт Nata на стопе; после него скрипт дочитывает остаток,
делает finish(), пишет done и выходит. Нагрузка на CPU: сессия считает
постоянно, пока идёт запись.
"""
import argparse
import array
import ctypes
import json
import os
import sys
import time

DATA = os.path.expanduser(
    os.environ.get("TINYASR_DIR", "~/.local/share/whisper-dictate/tinyasr")
)
LIB = os.path.join(DATA, "libtinyasr.so")
MODEL = os.path.join(DATA, "models", "en-ru-uk.tzf")
VAD = os.path.join(DATA, "models", "silero_vad.onnx")
LANG = os.environ.get("STREAM_LANG", "ru")


class Lib:
    def __init__(self):
        self.lib = ctypes.CDLL(LIB)
        cp = ctypes.c_char_p
        self.lib.tinyasr_load_file.argtypes = [cp, cp, cp, ctypes.c_size_t]
        self.lib.tinyasr_load_file.restype = ctypes.c_void_p
        self.lib.tinyasr_free.argtypes = [ctypes.c_void_p]
        self.lib.tinyasr_set_threads.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        self.lib.tinyasr_session_new.argtypes = [
            ctypes.c_void_p, cp, ctypes.c_void_p, ctypes.c_uint32, ctypes.c_int,
            cp, ctypes.c_size_t,
        ]
        self.lib.tinyasr_session_new.restype = ctypes.c_void_p
        self.lib.tinyasr_session_push.argtypes = [
            ctypes.c_void_p, ctypes.POINTER(ctypes.c_float), ctypes.c_size_t,
        ]
        self.lib.tinyasr_session_push.restype = cp
        self.lib.tinyasr_session_finish.argtypes = [ctypes.c_void_p]
        self.lib.tinyasr_session_finish.restype = cp
        self.lib.tinyasr_session_free.argtypes = [ctypes.c_void_p]
        err = ctypes.create_string_buffer(512)
        m = self.lib.tinyasr_load_file(
            MODEL.encode(), VAD.encode(), err, len(err)
        )
        if not m:
            raise RuntimeError("tinyasr_load_file: " + err.value.decode("utf-8", "replace"))
        threads = int(os.environ.get("STREAM_THREADS", "4") or 4)
        self.lib.tinyasr_set_threads(m, max(1, threads))
        self.m = m
        err2 = ctypes.create_string_buffer(512)
        s = self.lib.tinyasr_session_new(
            m, LANG.encode(), None, 4, 1, err2, len(err2)
        )
        if not s:
            self.lib.tinyasr_free(m)
            raise RuntimeError("tinyasr_session_new: " + err2.value.decode("utf-8", "replace"))
        self.s = s
        self.committed = []
        self.visible = []
        self.text = ""

    def words_text(self, ws):
        out = ""
        for w in ws:
            t = w.get("text", "")
            if out and not w.get("join"):
                out += " "
            out += t
        return out

    def apply(self, raw):
        if not raw:
            return
        events = json.loads(raw.decode("utf-8"))
        for ev in events:
            typ = ev.get("type")
            if typ == "commit":
                self.committed.extend(ev.get("words", []))
                self.visible = list(self.committed)
            elif typ == "replace":
                self.committed = list(ev.get("words", []))
                self.visible = list(self.committed)
            elif typ == "partial":
                self.visible = (
                    list(self.committed)
                    + list(ev.get("open", []))
                    + list(ev.get("tail", []))
                )
        self.text = self.words_text(self.visible or self.committed).strip()

    def push(self, samples):
        if not samples:
            return
        arr = array.array("f", samples)
        buf = (ctypes.c_float * len(arr)).from_buffer(arr)
        raw = self.lib.tinyasr_session_push(self.s, buf, len(arr))
        self.apply(raw)

    def finish(self):
        raw = self.lib.tinyasr_session_finish(self.s)
        self.apply(raw)
        if not self.text:
            self.text = self.words_text(self.committed).strip()
        return self.text

    def close(self):
        try:
            self.lib.tinyasr_session_free(self.s)
            self.lib.tinyasr_free(self.m)
        except Exception:
            pass


def write_state(path, status, text):
    tmp = path + ".tmp"
    try:
        with open(tmp, "w", encoding="utf-8") as f:
            f.write(status + "\n" + (text or ""))
        os.replace(tmp, path)
    except OSError:
        pass


def find_data_offset(f, size):
    f.seek(0)
    head = f.read(min(size, 65536))
    if len(head) < 12 or head[:4] != b"RIFF":
        return None
    pos = 12
    while pos + 8 <= len(head):
        cid = head[pos:pos + 4]
        csz = int.from_bytes(head[pos + 4:pos + 8], "little")
        if cid == b"data":
            return pos + 8
        pos += 8 + csz + (csz & 1)
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--wav", required=True)
    ap.add_argument("--state", required=True)
    ap.add_argument("--stop", required=True)
    a = ap.parse_args()
    try:
        model = Lib()
    except Exception as e:  # noqa: BLE001
        write_state(a.state, "error", f"TinyASR streaming: {e}")
        return 1
    try:
        write_state(a.state, "recording", "Слушаю…")
        # лёгкий паддинг в начале, чтобы не срезалось первое слово
        model.push([0.0] * 6400)
        last_write = 0.0
        data_off = None
        pos = 0
        pending = b""
        while True:
            stopping = os.path.exists(a.stop)
            try:
                sz = os.path.getsize(a.wav)
            except OSError:
                sz = 0
            if sz > 0:
                with open(a.wav, "rb") as f:
                    if data_off is None:
                        data_off = find_data_offset(f, sz)
                        if data_off is not None:
                            pos = data_off
                    if data_off is not None:
                        f.seek(pos)
                        chunk = f.read(max(0, sz - pos))
                        if chunk:
                            pos += len(chunk)
                            raw = pending + chunk
                            if len(raw) & 1:
                                pending = raw[-1:]
                                raw = raw[:-1]
                            else:
                                pending = b""
                            if raw:
                                arr = array.array("h")
                                arr.frombytes(raw)
                                # sys.byteorder little on x86; WAV little-endian
                                if sys.byteorder != "little":
                                    arr.byteswap()
                                samples = [x / 32768.0 for x in arr]
                                model.push(samples)
            now = time.time()
            if now - last_write >= 0.09 or stopping:
                write_state(a.state, "recording", model.text or "Слушаю…")
                last_write = now
            if stopping:
                try:
                    cancel = open(a.stop, encoding="utf-8").read().strip() == "cancel"
                except OSError:
                    cancel = False
                if cancel:
                    write_state(a.state, "cancelled", "")
                    return 0
                # дочитать хвост после последней записи
                try:
                    sz = os.path.getsize(a.wav)
                    if data_off is not None and sz > pos:
                        with open(a.wav, "rb") as f:
                            f.seek(pos)
                            chunk = f.read(sz - pos)
                        raw = pending + chunk
                        if len(raw) & 1:
                            raw = raw[:-1]
                        if raw:
                            arr = array.array("h")
                            arr.frombytes(raw)
                            if sys.byteorder != "little":
                                arr.byteswap()
                            model.push([x / 32768.0 for x in arr])
                except OSError:
                    pass
                final = model.finish()
                write_state(a.state, "done", final)
                return 0
            time.sleep(0.1)
    finally:
        model.close()
        try:
            os.unlink(a.stop)
        except OSError:
            pass


if __name__ == "__main__":
    sys.exit(main())
