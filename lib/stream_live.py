#!/usr/bin/env python3
"""Печатает живой текст стриминга прямо в целевое окно (Linux/Hyprland).

Следит за state-файлом tinyasr_stream.py и обновляет уже набранный в целевом
окне текст: общий префикс оставляет, хвост стирает Backspace и вставляет
новый хвост через буфер обмена (wl-copy + ydotool Ctrl+V). Печатает только
когда активно целевое окно (адрес Hyprland) — в чужое окно не пишет.
По файлу --clear очищает набранный текст и выходит (маркер --cleared).
"""
import argparse
import fcntl
import glob
import json
import math
import os
import subprocess
import sys
import time

YD_CTRL_V = ["29:1", "47:1", "47:0", "29:0"]
YD_BACKSPACE = "14:1"
YD_BACKSPACE_UP = "14:0"


def log(msg):
    try:
        with open(os.environ.get("STREAM_LIVE_LOG", "/tmp/nata-stream-live.log"), "a", encoding="utf-8") as f:
            f.write(time.strftime("%H:%M:%S ") + msg + "\n")
    except OSError:
        pass


def atomic_write(path, text):
    if not path:
        return
    try:
        tmp = path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            f.write(text)
        os.replace(tmp, path)
    except OSError:
        pass


def read_text(path):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read().strip()
    except OSError:
        return ""


_NB = (0x2FF + 7) // 8
_EVIOCGKEY = (2 << 30) | (_NB << 16) | (0x45 << 8) | 0x18
_KEY_A = 30
_MODS = {29: "ctrl", 97: "ctrl", 42: "shift", 54: "shift",
         56: "alt", 100: "alt", 125: "super", 126: "super"}


def _keyboards():
    found = []
    for node in sorted(glob.glob("/sys/class/input/event*")):
        try:
            words = open(node + "/device/capabilities/key").read().split()
        except OSError:
            continue
        try:
            mask = int("".join(w.zfill(16) for w in words) or "0", 16)
        except ValueError:
            continue
        if mask >> _KEY_A & 1:
            found.append("/dev/input/" + os.path.basename(node))
    return found


def mods_held():
    """Модификаторы, физически зажатые сейчас (как в dictate_wait_mods_released).
    Нужно, чтобы Ctrl+V с ydotool при зажатом SUPER не превратился в
    CTRL+SUPER+V (бинд pavucontrol-qt) в Hyprland."""
    if os.environ.get("DICTATE_NO_MOD_WAIT"):
        return set()
    devs = _keyboards()
    if not devs:
        return set()
    down = set()
    for path in devs:
        try:
            fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
        except OSError:
            continue
        try:
            keys = bytearray(_NB)
            fcntl.ioctl(fd, _EVIOCGKEY, keys)
            for code, name in _MODS.items():
                if keys[code >> 3] >> (code & 7) & 1:
                    down.add(name)
        except OSError:
            pass
        finally:
            os.close(fd)
    return down


class Typer:
    def __init__(self, target, dry=False):
        self.target = target.strip()
        self.dry = dry
        self.shown = ""
        self.action = ""
        self.uncertain = False

    def wait_mods(self, timeout=2.0):
        if self.dry:
            return True
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if not mods_held():
                return True
            time.sleep(0.05)
        return not mods_held()

    def focused(self):
        if self.dry:
            return True
        if not self.target:
            return False
        try:
            out = subprocess.run(
                ["hyprctl", "activewindow", "-j"], capture_output=True, text=True, timeout=2
            ).stdout
            return json.loads(out).get("address", "") == self.target
        except Exception:
            return False

    def _run(self, args, timeout=3):
        if self.dry:
            log("DRY: " + " ".join(args))
            return True
        try:
            r = subprocess.run(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=timeout)
            return r.returncode == 0
        except Exception:
            return False

    def replace(self, new_text, guard=False):
        new_text = new_text.replace("\r", " ").replace("\n", " ").strip()
        if self.uncertain:
            return False
        if new_text == self.shown:
            self.action = "same"
            return True
        if not self.focused():
            return False
        old = self.shown
        # общий префикс по символам
        n = min(len(old), len(new_text))
        p = 0
        while p < n and old[p] == new_text[p]:
            p += 1
        # финальный текст, сильно расходящийся с уже напечатанным живым текстом:
        # не стирать всё и не перепечатывать заново — оставить живой текст.
        if guard and old and p < max(1, math.ceil(len(old) * 0.55)):
            self.action = "kept"
            log(f"final differs too much (prefix={p}/{len(old)}) — live text kept")
            return True
        if not self.wait_mods(2.0):
            return False
        if not self.focused():
            return False
        # не оставлять полуслово: удаляем до границы слова, если хвост меняется
        if p < len(old) and p > 0 and (p < len(new_text)) and not old[p - 1].isspace():
            # если символ на границе расходится, откатимся к предыдущему пробелу
            back = old.rfind(" ", 0, p)
            if back > 0:
                p = back + 1
        if guard and old and p < max(1, math.ceil(len(old) * 0.55)):
            self.action = "kept"
            return True
        tail_del = len(old) - p
        if tail_del > 0:
            self.uncertain = True
            args = ["ydotool", "key", "--key-delay", "2"]
            for _ in range(tail_del):
                args.extend([YD_BACKSPACE, YD_BACKSPACE_UP])
            if not self._run(args, timeout=5):
                return False
        add = new_text[p:]
        if add:
            if not self.focused() or not self.wait_mods(2.0) or not self.focused():
                return False
            if not self._run(["wl-copy", "--", add], timeout=3):
                return False
            # дать wl-copy обновить буфер
            time.sleep(0.03)
            if not self.focused() or not self.wait_mods(2.0) or not self.focused():
                return False
            self.uncertain = True
            if not self._run(["ydotool", "key", "--key-delay", "0"] + YD_CTRL_V, timeout=3):
                return False
        self.uncertain = False
        self.shown = new_text
        self.action = "applied"
        log(f"updated shown={len(self.shown)} (prefix={p}, del={tail_del}, add={len(add)})")
        return True

    def clear(self):
        if self.uncertain:
            return False
        if not self.shown:
            return True
        if not self.focused():
            return False
        if not self.wait_mods(2.0) or not self.focused():
            return False
        args = ["ydotool", "key", "--key-delay", "2"]
        for _ in range(len(self.shown)):
            args.extend([YD_BACKSPACE, YD_BACKSPACE_UP])
        self.uncertain = True
        ok = self._run(args, timeout=6)
        if ok:
            log(f"cleared {len(self.shown)} chars")
            self.shown = ""
            self.uncertain = False
        return ok


def read_state(path):
    try:
        with open(path, encoding="utf-8") as f:
            data = f.read()
        st, _, body = data.partition("\n")
        return st.strip(), body.strip()
    except OSError:
        return "missing", ""


def write_result(path, text):
    atomic_write(path, text)


def run_apply_final(a):
    """Один раз применить итог к известному черновику в целевом окне.

    Используется, когда во время записи фокус ушёл из целевого окна и
    финальный текст был отложен до возвращения пользователя (или таймаута).
    Черновик известен точно (stream.shown), поэтому меняем только хвост или
    заменяем черновик итогом; повторно текст не вставляется.
    """
    typer = Typer(a.target, a.dry)
    typer.shown = read_text(a.shown_file) if a.shown_file else ""
    final = read_text(a.apply_final)
    deadline = time.monotonic() + 2.0
    ok = False
    while True:
        ok = typer.replace(final, guard=False)
        if ok or typer.uncertain or time.monotonic() >= deadline:
            break
        time.sleep(0.05)
    if ok:
        atomic_write(a.shown_file, typer.shown)
        result = "applied"
    elif typer.uncertain:
        result = "uncertain"
    else:
        result = "postponed"
    write_result(a.result, result)
    return 0 if ok else 2


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--state")
    ap.add_argument("--target", default="")
    ap.add_argument("--clear")
    ap.add_argument("--final")
    ap.add_argument("--result", required=True)
    ap.add_argument("--shown-file", default="")
    ap.add_argument("--apply-final", default="")
    ap.add_argument("--dry", action="store_true")
    a = ap.parse_args()
    if a.apply_final:
        return run_apply_final(a)
    if not a.state or not a.clear or not a.final:
        ap.error("--state, --clear and --final are required")
    typer = Typer(a.target, a.dry)
    if a.shown_file:
        typer.shown = read_text(a.shown_file)
    last_update = 0.0
    try:
        while True:
            if os.path.exists(a.final):
                # финальный текст от Nata: обновить живой текст на месте
                # (только изменившийся хвост), а не стирать и печатать заново.
                final = ""
                try:
                    with open(a.final, encoding="utf-8") as f:
                        final = f.read().strip()
                except OSError:
                    pass
                deadline = time.monotonic() + 2.5
                ok = False
                while True:
                    ok = typer.replace(final, guard=True)
                    if ok or typer.uncertain or time.monotonic() >= deadline:
                        break
                    time.sleep(0.05)
                if ok:
                    result = "kept" if typer.action == "kept" else "applied"
                elif typer.uncertain:
                    result = "uncertain"
                elif typer.shown:
                    # Фокус не вернулся, но черновик точно остался в целевом
                    # окне. Nata отложит итог до возвращения в это окно.
                    result = "deferred"
                else:
                    result = "untouched"
                atomic_write(a.shown_file, typer.shown)
                write_result(a.result, result)
                try:
                    os.unlink(a.final)
                except OSError:
                    pass
                return 0 if ok else 2
            if os.path.exists(a.clear):
                # отмена записи: стереть живой текст и выйти
                ok = typer.clear()
                deadline = time.monotonic() + 1.2
                while not ok and not typer.uncertain and time.monotonic() < deadline:
                    time.sleep(0.05)
                    ok = typer.clear()
                atomic_write(a.shown_file, typer.shown)
                write_result(a.result, "cleared" if ok else "uncleared")
                try:
                    os.unlink(a.clear)
                except OSError:
                    pass
                return 0 if ok else 2
            st, body = read_state(a.state)
            if st == "recording":
                now = time.monotonic()
                if now - last_update >= 0.12:
                    text = body if body and body != "Слушаю…" else ""
                    if typer.replace(text):
                        atomic_write(a.shown_file, typer.shown)
                        last_update = now
                    elif not typer.focused():
                        last_update = now
            time.sleep(0.06)
    except KeyboardInterrupt:
        return 0


if __name__ == "__main__":
    sys.exit(main())
