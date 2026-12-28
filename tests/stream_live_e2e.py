#!/usr/bin/env python3
"""End-to-end тест живого ввода: настоящий stream_live.py + поддельные
wl-copy/ydotool/hyprctl, которые ведут «текст целевого окна» в файле.
Проверяются фокус, пауза/возврат, отложенный финал, guard и отсутствие
повторного ввода после частичной ошибки. Реальные устройства не трогаются.
"""
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
LIVE = ROOT / "lib" / "stream_live.py"

FAKE_HYPRCTL = r'''#!/usr/bin/env python3
import json, os
addr = open(os.environ["HYPR_STATE"]).read().strip() if os.path.exists(os.environ["HYPR_STATE"]) else "0xAAA"
print(json.dumps({"address": addr}))
'''

FAKE_WLCOPY = r'''#!/usr/bin/env python3
import os, sys
text = sys.argv[-1] if len(sys.argv) > 1 else ""
with open(os.environ["CLIP_FILE"], "w", encoding="utf-8") as f:
    f.write(text)
with open(os.environ["CALL_LOG"], "a", encoding="utf-8") as f:
    f.write("wl-copy\n")
'''

FAKE_YDOTOOL = r'''#!/usr/bin/env python3
import os, sys
buf_path = os.environ["TEXT_BUF"]
try:
    buf = open(buf_path, encoding="utf-8").read()
except OSError:
    buf = ""
try:
    clip = open(os.environ["CLIP_FILE"], encoding="utf-8").read()
except OSError:
    clip = ""
ctrl = False
ops = []
for tok in sys.argv[1:]:
    if ":" not in tok:
        continue
    code, val = tok.split(":", 1)
    if code == "29":
        ctrl = val == "1"
    elif code == "47" and val == "1" and ctrl:
        if os.path.exists(os.environ.get("YD_FAIL_PASTE", "")):
            with open(os.environ["CALL_LOG"], "a", encoding="utf-8") as f:
                f.write("paste-fail\n")
            sys.exit(1)
        buf += clip
        ops.append("paste")
    elif code == "14" and val == "1":
        buf = buf[:-1]
        ops.append("backspace")
with open(buf_path, "w", encoding="utf-8") as f:
    f.write(buf)
with open(os.environ["CALL_LOG"], "a", encoding="utf-8") as f:
    for op in ops:
        f.write(op + "\n")
'''


class E2E(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="nata-stream-e2e-")
        self.addCleanup(self.tmp.cleanup)
        d = pathlib.Path(self.tmp.name)
        self.d = d
        bindir = d / "bin"
        bindir.mkdir()
        for name, body in [("hyprctl", FAKE_HYPRCTL), ("wl-copy", FAKE_WLCOPY), ("ydotool", FAKE_YDOTOOL)]:
            p = bindir / name
            p.write_text(body)
            p.chmod(0o755)
        self.paths = {
            "state": d / "state",
            "final": d / "final",
            "result": d / "result",
            "shown": d / "shown",
            "clear": d / "clear",
            "buf": d / "buffer",
            "clip": d / "clip",
            "hstate": d / "hstate",
            "log": d / "live.log",
            "calllog": d / "calls.log",
            "fail_paste": d / "fail-paste",
        }
        self.paths["state"].write_text("recording\n")
        self.paths["hstate"].write_text("0xAAA")
        self.paths["buf"].write_text("")
        self.paths["clip"].write_text("")
        self.paths["log"].write_text("")
        self.paths["calllog"].write_text("")
        self.env = dict(os.environ)
        self.env.update({
            "PATH": str(bindir) + ":" + os.environ.get("PATH", ""),
            "DICTATE_NO_MOD_WAIT": "1",
            "STREAM_LIVE_LOG": str(self.paths["log"]),
            "HYPR_STATE": str(self.paths["hstate"]),
            "TEXT_BUF": str(self.paths["buf"]),
            "CLIP_FILE": str(self.paths["clip"]),
            "CALL_LOG": str(self.paths["calllog"]),
            "YD_FAIL_PASTE": str(self.paths["fail_paste"]),
        })
        self.procs = []
        self.addCleanup(self.stop_procs)

    def stop_procs(self):
        for p in self.procs:
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait(timeout=2)
        self.procs.clear()

    def start(self):
        p = subprocess.Popen(
            [sys.executable, "-B", str(LIVE), "--state", str(self.paths["state"]),
             "--target", "0xAAA", "--clear", str(self.paths["clear"]),
             "--final", str(self.paths["final"]), "--shown-file", str(self.paths["shown"]),
             "--result", str(self.paths["result"])],
            env=self.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        self.procs.append(p)
        return p

    def set_state(self, text):
        tmp = self.paths["state"].with_suffix(".tmp")
        tmp.write_text("recording\n" + text + "\n")
        os.replace(tmp, self.paths["state"])

    def set_focus(self, addr):
        self.paths["hstate"].write_text(addr)

    def set_final(self, text):
        tmp = self.paths["final"].with_suffix(".tmp")
        tmp.write_text(text)
        os.replace(tmp, self.paths["final"])

    def buf(self):
        return self.paths["buf"].read_text()

    def calls(self):
        return self.paths["calllog"].read_text().splitlines()

    def wait_for(self, pred, timeout=5.0, msg="condition"):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if pred():
                return
            time.sleep(0.03)
        self.fail(f"timeout waiting for {msg}; buf={self.buf()!r}; calls={self.calls()[-8:]}")

    def wait_buf(self, expected, timeout=5.0):
        self.wait_for(lambda: self.buf() == expected, timeout, f"buffer {expected!r}")

    def wait_result(self, proc=None, timeout=6.0):
        self.wait_for(lambda: self.paths["result"].exists(), timeout, "result file")
        r = self.paths["result"].read_text()
        if proc is not None:
            proc.wait(timeout=timeout)
        return r

    def oneshot(self, final_path, result_path, shown_path=None):
        shown_path = shown_path or self.paths["shown"]
        p = subprocess.Popen(
            [sys.executable, "-B", str(LIVE), "--target", "0xAAA",
             "--shown-file", str(shown_path), "--apply-final", str(final_path),
             "--result", str(result_path)],
            env=self.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        self.procs.append(p)
        p.wait(timeout=6)
        return result_path.read_text()

    def test_live_update_then_final_changes_only_tail(self):
        p = self.start()
        self.set_state("привет")
        self.wait_buf("привет")
        self.set_state("привет мир")
        self.wait_buf("привет мир")
        self.set_final("привет друг")
        self.assertEqual(self.wait_result(p), "applied")
        self.assertEqual(self.buf(), "привет друг")
        self.assertEqual(self.paths["shown"].read_text(), "привет друг")
        # хвост «мир» заменён на «друг» — 3 Backspace, а не очистка всего текста
        self.assertEqual(self.calls().count("backspace"), 3)
        self.assertEqual(self.calls().count("paste"), 3)  # привет, мир, друг

    def test_focus_loss_pauses_then_deferred_final_applied_on_refocus(self):
        p = self.start()
        self.set_state("привет")
        self.wait_buf("привет")
        self.set_focus("0xBBB")
        self.set_state("привет мир")
        time.sleep(0.35)
        self.assertEqual(self.buf(), "привет")
        self.set_final("привет мир.")
        self.assertEqual(self.wait_result(p), "deferred")
        self.assertEqual(self.buf(), "привет")
        self.assertEqual(self.paths["shown"].read_text(), "привет")
        # пока фокус в другом окне — отложенная заявка не трогает буфер
        r2 = self.d / "oneshot.result"
        deliver = self.d / "deliver.txt"
        deliver.write_text("привет мир.")
        self.assertEqual(self.oneshot(deliver, r2), "postponed")
        self.assertEqual(self.buf(), "привет")
        # пользователь вернулся в целевое окно — итог заменяет черновик один раз
        self.set_focus("0xAAA")
        self.assertEqual(self.oneshot(deliver, r2), "applied")
        self.assertEqual(self.buf(), "привет мир.")
        self.assertEqual(r2.read_text(), "applied")

    def test_focus_return_during_recording_resumes_live(self):
        p = self.start()
        self.set_state("раз")
        self.wait_buf("раз")
        self.set_focus("0xBBB")
        self.set_state("раз два")
        time.sleep(0.35)
        self.assertEqual(self.buf(), "раз")
        self.set_focus("0xAAA")
        self.wait_buf("раз два")
        self.set_final("раз два!")
        self.assertEqual(self.wait_result(p), "applied")
        self.assertEqual(self.buf(), "раз два!")

    def test_final_without_any_draft_unfocused_is_untouched(self):
        self.set_focus("0xBBB")
        p = self.start()
        self.set_state("привет")
        time.sleep(0.3)
        self.assertEqual(self.buf(), "")
        self.set_final("итог")
        self.assertEqual(self.wait_result(p, timeout=6), "untouched")
        self.assertEqual(self.buf(), "")
        self.assertEqual(self.paths["shown"].read_text(), "")

    def test_divergent_final_in_focus_keeps_live_draft(self):
        draft = "совсем другой живой текст без изменений"
        p = self.start()
        self.set_state(draft)
        self.wait_buf(draft)
        self.set_final("совершенно иной финальный результат после чистки")
        self.assertEqual(self.wait_result(p), "kept")
        self.assertEqual(self.buf(), draft)
        self.assertEqual(self.paths["shown"].read_text(), draft)
        self.assertEqual(self.calls().count("backspace"), 0)

    def test_cancel_clears_live_draft(self):
        p = self.start()
        self.set_state("удали это")
        self.wait_buf("удали это")
        self.paths["clear"].write_text("cancel\n")
        self.assertEqual(self.wait_result(p), "cleared")
        self.assertEqual(self.buf(), "")

    def test_cancel_unfocused_does_not_touch_other_window(self):
        p = self.start()
        self.set_state("черновик")
        self.wait_buf("черновик")
        self.set_focus("0xBBB")
        self.paths["clear"].write_text("cancel\n")
        self.wait_for(lambda: p.poll() is not None, timeout=5, msg="cancel exit")
        self.assertEqual(self.paths["result"].read_text(), "uncleared")
        self.assertEqual(self.buf(), "черновик")

    def test_rapid_updates_and_focus_flaps_never_duplicate(self):
        p = self.start()
        words = ["раз", "два", "три", "четыре", "пять", "шесть", "семь", "восемь",
                 "девять", "десять", "одиннадцать", "двенадцать"]
        text = ""
        for i, w in enumerate(words):
            text = (text + " " + w).strip()
            self.set_state(text)
            if i in (3, 7):
                self.set_focus("0xBBB")
            if i == 5:
                self.set_focus("0xAAA")
            time.sleep(0.05)
        self.set_focus("0xAAA")
        # после паузы фокуса и серии обновлений текст должен догнать последний
        self.wait_for(lambda: self.buf() == text, timeout=6.0, msg="catch up final draft")
        self.set_final(text + ".")
        self.assertEqual(self.wait_result(p), "applied")
        self.assertEqual(self.buf(), text + ".")

    def test_partial_delete_then_failed_paste_is_uncertain_and_not_retried(self):
        p = self.start()
        self.set_state("привет мир")
        self.wait_buf("привет мир")
        self.paths["fail_paste"].write_text("1")
        self.set_final("привет друг")
        self.assertEqual(self.wait_result(p), "uncertain")
        self.assertEqual(self.buf(), "привет ")
        # один batch удаления и одна неудачная попытка вставки; повторов нет
        self.assertEqual(self.calls().count("backspace"), 3)
        self.assertEqual(self.calls().count("paste-fail"), 1)
        self.assertEqual(self.paths["shown"].read_text(), "привет мир")


if __name__ == "__main__":
    unittest.main(verbosity=2)
