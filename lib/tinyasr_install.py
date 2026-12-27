#!/usr/bin/env python3
"""Установка локального TinyASR (ru) для Nata — одной командой/кнопкой.

Скачивает исходники TinyASR (dkaraush/tinyasr, GPL-3.0) закреплённого коммита,
собирает libtinyasr.so (Rust, c-api), скачивает русскую модель en-ru-uk + VAD +
tinypar, ставит пользовательский systemd-юнит tinyasr-stt.service на :19002.

Нужны: git, cargo/rustc, gcc/base-devel, python3, ffmpeg (ffmpeg уже нужен Nata).
Секретов не требует. Использование:
  tinyasr_install.py [install] [--port 19002] [--no-service] [--data-dir DIR]
  tinyasr_install.py status|uninstall
"""
import argparse
import gzip
import os
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

PINNED = "39021c5372df3d311c9968583c60331e03ab097b"
UPSTREAM = "https://github.com/dkaraush/tinyasr.git"
RAW = f"https://raw.githubusercontent.com/dkaraush/tinyasr/{PINNED}/models/{{}}.gz"
HF = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/{}.gz"
MODELS = [
    ("en-ru-uk.tzf", 30_000_000),
    ("silero_vad.onnx", 1_000_000),
    ("tinypar.tpar", 500_000),
]
DEFAULT_DATA = Path("~/.local/share/whisper-dictate/tinyasr")
UNIT_NAME = "tinyasr-stt.service"


def say(msg):
    print(msg, flush=True)


def run_quiet(cmd, cwd=None, timeout=900, env=None, show_tail=True):
    p = subprocess.run(
        cmd, cwd=cwd, env=env, timeout=timeout,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    if p.returncode != 0:
        tail = (p.stdout or "")[-4000:] if show_tail else ""
        raise RuntimeError(f"команда не удалась ({p.returncode}): {' '.join(map(str, cmd))}\n{tail}")
    return p.stdout or ""


def check_deps():
    missing = [x for x in ("git", "cargo", "rustc", "ffmpeg", "gzip") if not shutil.which(x)]
    if missing:
        raise RuntimeError(
            "Не найдены программы: " + ", ".join(missing) + ".\n"
            "Arch/CachyOS: sudo pacman -S --needed rust git base-devel ffmpeg\n"
            "Debian/Ubuntu: sudo apt install rustc cargo git build-essential ffmpeg"
        )


def fetch_source(data: Path):
    src = data / "upstream"
    if (src / "Cargo.toml").is_file() and (src / "src").is_dir():
        say(f"Исходники TinyASR уже есть: {src}")
    else:
        say("Скачиваю исходники TinyASR (sparse, ~3 МБ)…")
        if src.exists():
            shutil.rmtree(src)
        src.mkdir(parents=True)
        run_quiet(["git", "init", "-q"], cwd=src)
        run_quiet(["git", "remote", "add", "origin", UPSTREAM], cwd=src)
        run_quiet(["git", "fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", PINNED], cwd=src)
        run_quiet(["git", "sparse-checkout", "init", "--cone"], cwd=src)
        run_quiet(["git", "sparse-checkout", "set", "src", "include", "Cargo.toml", "LICENSE"], cwd=src)
        run_quiet(["git", "checkout", "-q", "FETCH_HEAD"], cwd=src)
    ct = src / "Cargo.toml"
    s = ct.read_text()
    if '"cdylib"' not in s:
        s = s.replace('crate-type = ["rlib", "staticlib"]', 'crate-type = ["rlib", "staticlib", "cdylib"]')
        if '"cdylib"' not in s:
            raise RuntimeError("Не удалось прописать cdylib в Cargo.toml upstream")
        ct.write_text(s)
    say("Собираю libtinyasr.so (Rust, c-api)…")
    run_quiet(["cargo", "build", "--release", "--features", "c-api", "--lib"], cwd=src, timeout=1200)
    lib = src / "target/release/libtinyasr.so"
    if not lib.is_file():
        raise RuntimeError("Сборка не дала target/release/libtinyasr.so")
    shutil.copy2(lib, data / "libtinyasr.so.tmp")
    os.replace(data / "libtinyasr.so.tmp", data / "libtinyasr.so")
    say(f"Готово: {data / 'libtinyasr.so'}")


def download_one(data: Path, out_name: str, min_size: int):
    gz_name = out_name
    models = data / "models"
    models.mkdir(parents=True, exist_ok=True)
    out = models / out_name
    if out.is_file() and out.stat().st_size >= min_size:
        say(f"Модель уже есть: {out.name} ({out.stat().st_size / 1048576:.1f} МБ)")
        return
    last_err = None
    for tmpl in (RAW, HF):
        url = tmpl.format(gz_name)
        tmp = models / (out_name + ".tmp")
        gz = models / (out_name + ".gz.tmp")
        try:
            say(f"Скачиваю {gz_name}.gz…")
            req = urllib.request.Request(url, headers={"User-Agent": "nata-tinyasr/1"})
            with urllib.request.urlopen(req, timeout=120) as r, open(gz, "wb") as f:
                total = int(r.headers.get("Content-Length") or 0)
                got = 0
                last = 0
                while True:
                    chunk = r.read(1 << 20)
                    if not chunk:
                        break
                    f.write(chunk)
                    got += len(chunk)
                    if total and got - last >= 5 * (1 << 20):
                        last = got
                        say(f"  {got / 1048576:.0f}/{total / 1048576:.0f} МБ")
            with gzip.open(gz, "rb") as g, open(tmp, "wb") as f:
                shutil.copyfileobj(g, f)
            if tmp.stat().st_size < min_size:
                raise RuntimeError(f"файл слишком маленький: {tmp.stat().st_size}")
            os.replace(tmp, out)
            for p in (gz, tmp):
                p.unlink(missing_ok=True)
            say(f"  готово: {out} ({out.stat().st_size / 1048576:.1f} МБ)")
            return
        except Exception as e:  # noqa: BLE001
            last_err = e
            for p in (gz, tmp):
                p.unlink(missing_ok=True)
            say(f"  не вышло ({type(e).__name__}: {str(e)[:100]}), пробую зеркало…")
    raise RuntimeError(f"Не удалось скачать {gz_name}: {last_err}")


def install_server_script(data: Path):
    src = Path(__file__).resolve().parent / "tinyasr_stt.py"
    if not src.is_file():
        raise RuntimeError(f"Нет файла сервера {src} (повреждена установка Nata?)")
    dst = data / "tinyasr_stt.py"
    shutil.copy2(src, dst)
    dst.chmod(0o755)


def unit_text(data: Path, port: int):
    py = "/usr/bin/python3" if Path("/usr/bin/python3").is_file() else sys.executable
    env_line = ""
    if port != 19002:
        env_line = f"Environment=TINYASR_PORT={port}\n"
    return f"""[Unit]
Description=TinyASR ru STT (локальный, OpenAI-совместимый :{port})
Documentation=https://github.com/PHONE1X/nata
After=network-online.target

[Service]
Type=simple
WorkingDirectory={data}
{env_line}ExecStart={py} {data / 'tinyasr_stt.py'}
Restart=always
RestartSec=3
Nice=5
MemoryMax=1G

[Install]
WantedBy=default.target
"""


def unit_path():
    home = Path(os.environ.get("XDG_CONFIG_HOME") or (Path.home() / ".config"))
    return home / "systemd/user" / UNIT_NAME


def wait_health(port: int, seconds: int = 40):
    import json
    url = f"http://127.0.0.1:{port}/health"
    deadline = time.time() + seconds
    last = ""
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=2) as r:
                body = r.read().decode()
                if r.status == 200 and json.loads(body).get("status") == "ok":
                    return True
        except Exception as e:  # noqa: BLE001
            last = str(e)
        time.sleep(0.5)
    return False


def cmd_status(data: Path, port: int):
    say(f"Каталог: {data}")
    for name in ("tinyasr_stt.py", "libtinyasr.so", "models/en-ru-uk.tzf", "models/silero_vad.onnx", "models/tinypar.tpar"):
        p = data / name
        say(f"  {'OK' if p.is_file() else 'нет'}: {name}")
    say(f"Служба: {'активна' if wait_health(port, 1) else 'не отвечает'} ({port})")


def cmd_install(data: Path, port: int, no_service: bool):
    check_deps()
    data.mkdir(parents=True, exist_ok=True)
    install_server_script(data)
    fetch_source(data)
    for out, minsz in MODELS:
        download_one(data, out, minsz)
    say("Установка файлов завершена.")
    if no_service:
        say(f"Запуск вручную: TINYASR_PORT={port} python3 {data / 'tinyasr_stt.py'}")
        return
    if not shutil.which("systemctl"):
        raise RuntimeError("Нет systemctl — запусти сервер вручную: python3 " + str(data / "tinyasr_stt.py"))
    up = unit_path()
    up.parent.mkdir(parents=True, exist_ok=True)
    up.write_text(unit_text(data, port))
    up.chmod(0o644)
    run_quiet(["systemctl", "--user", "daemon-reload"], timeout=60)
    run_quiet(["systemctl", "--user", "enable", UNIT_NAME], timeout=60)
    run_quiet(["systemctl", "--user", "restart", UNIT_NAME], timeout=60)
    say("Жду готовность TinyASR…")
    if not wait_health(port, 45):
        raise RuntimeError(
            "Сервис не ответил на http://127.0.0.1:%d/health. Журнал: journalctl --user -u %s -n 30" % (port, UNIT_NAME)
        )
    say(f"TinyASR установлен и работает: http://127.0.0.1:{port}/v1/audio/transcriptions")


def cmd_uninstall(data: Path):
    if shutil.which("systemctl"):
        subprocess.run(["systemctl", "--user", "disable", "--now", UNIT_NAME], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run(["systemctl", "--user", "daemon-reload"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    up = unit_path()
    up.unlink(missing_ok=True)
    if data.exists():
        shutil.rmtree(data)
    say("TinyASR удалён (служба остановлена, файлы удалены). Конфиг Nata не менялся.")


def main():
    ap = argparse.ArgumentParser(add_help=True)
    ap.add_argument("action", nargs="?", default="install", choices=["install", "status", "uninstall"])
    ap.add_argument("--data-dir", default=os.environ.get("NATA_TINYASR_DIR", str(DEFAULT_DATA)))
    ap.add_argument("--port", type=int, default=int(os.environ.get("NATA_TINYASR_PORT", "19002")))
    ap.add_argument("--no-service", action="store_true")
    a = ap.parse_args()
    data = Path(a.data_dir).expanduser()
    try:
        if a.action == "status":
            cmd_status(data, a.port)
        elif a.action == "uninstall":
            cmd_uninstall(data)
        else:
            cmd_install(data, a.port, a.no_service)
        return 0
    except Exception as e:  # noqa: BLE001
        say("ОШИБКА: " + str(e))
        return 1


if __name__ == "__main__":
    sys.exit(main())
