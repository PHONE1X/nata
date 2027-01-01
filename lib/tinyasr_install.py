#!/usr/bin/env python3
"""Установка локального TinyASR (ru) для Voxline — одной командой/кнопкой.

Скачивает исходники TinyASR (dkaraush/tinyasr, GPL-3.0) закреплённого коммита,
собирает libtinyasr.so (Rust, c-api), скачивает русскую модель en-ru-uk + VAD +
tinypar, ставит пользовательский systemd-юнит tinyasr-stt.service на :19002.

Нужны: git, cargo/rustc, gcc/base-devel, python3, ffmpeg (ffmpeg уже нужен Voxline).
Секретов не требует. Использование:
  tinyasr_install.py [install] [--port 19002] [--no-service] [--data-dir DIR]
  tinyasr_install.py status|uninstall
"""
import argparse
import gzip
import hashlib
import tempfile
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
# SHA-256 и размер после распаковки, upstream commit PINNED.
MODELS = [
    ("en-ru-uk.tzf", 38257705, "78ab8bfdf294829dcc804ec9403283bb9ce4e69483ea59812c49ea5934b7ee69"),
    ("silero_vad.onnx", 2204103, "f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31"),
    ("tinypar.tpar", 809036, "0a1d94dd4580a67ba3a38946ff66681e2640bf02e411604410a12b6103896ac9"),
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
        if src.exists() or src.is_symlink():
            raise RuntimeError(f"Каталог {src} уже занят. Не удаляю его; укажите отдельный каталог.")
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


def correct_file(path: Path, size: int, digest: str):
    if path.is_symlink() or not path.is_file() or path.stat().st_size != size:
        return False
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest() == digest


def download_one(data: Path, out_name: str, size: int, digest: str):
    models = data / "models"
    models.mkdir(mode=0o700, parents=True, exist_ok=True)
    if models.is_symlink():
        raise RuntimeError("Каталог моделей не должен быть символьной ссылкой")
    out = models / out_name
    if correct_file(out, size, digest):
        say(f"Модель проверена: {out.name} ({size} байт)")
        return
    last_err = None
    for tmpl in (RAW, HF):
        try:
            # Новый случайный каталог, атомарная замена только после SHA.
            with tempfile.TemporaryDirectory(dir=models) as work:
                tmp = Path(work) / "model"
                packed = Path(work) / "model.gz"
                req = urllib.request.Request(tmpl.format(out_name), headers={"User-Agent": "nata-tinyasr/1"})
                say(f"Скачиваю {out_name}.gz…")
                with urllib.request.urlopen(req, timeout=120) as r, packed.open("wb") as f:
                    got = 0
                    for chunk in iter(lambda: r.read(1 << 20), b""):
                        got += len(chunk)
                        if got > size + (1 << 20):
                            raise ValueError("превышен размер архива")
                        f.write(chunk)
                n = 0
                h = hashlib.sha256()
                with gzip.open(packed, "rb") as g, tmp.open("wb") as f:
                    for chunk in iter(lambda: g.read(1 << 20), b""):
                        n += len(chunk)
                        if n > size:
                            raise ValueError("превышен размер модели")
                        h.update(chunk)
                        f.write(chunk)
                if n != size or h.hexdigest() != digest:
                    raise ValueError("модель не совпадает с закреплёнными размером и SHA-256")
                tmp.chmod(0o600)
                os.replace(tmp, out)
                say(f"Модель проверена: {out}")
                return
        except (OSError, EOFError, ValueError) as e:
            last_err = e
            say(f"Источник не подошёл: {e}")
    raise RuntimeError(f"Не удалось подтвердить {out_name}: {last_err}")


def install_server_script(data: Path):
    src = Path(__file__).resolve().parent / "tinyasr_stt.py"
    if not src.is_file():
        raise RuntimeError(f"Нет файла сервера {src} (повреждена установка Voxline?)")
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
Documentation=https://github.com/PHONE1X/voxline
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
    for out, size, sha in MODELS:
        download_one(data, out, size, sha)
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
    # --data-dir может быть каталогом пользователя. Здесь нет рекурсивного
    # удаления: обновлённые пользователем файлы и веса остаются на диске.
    up = unit_path()
    if up.exists() or up.is_symlink():
        if up.is_symlink() or not up.is_file():
            raise RuntimeError("Нестандартный unit: отказ от автоматического удаления.")
        lines = up.read_text().splitlines()
        if (not {"Documentation=https://github.com/PHONE1X/voxline",
                 "Documentation=https://github.com/PHONE1X/nata"}.intersection(lines) or
                f"WorkingDirectory={data}" not in lines):
            raise RuntimeError("Unit не совпадает с этой установкой. Служба и файлы не изменены.")
        if not shutil.which("systemctl"):
            raise RuntimeError("systemctl не найден: unit не удалён.")
        run_quiet(["systemctl", "--user", "disable", "--now", UNIT_NAME], timeout=60)
        up.unlink()
        run_quiet(["systemctl", "--user", "daemon-reload"], timeout=60)
    say(f"Удаление службы завершено. Каталог {data} оставлен без изменений; "
        "если модели не нужны, просмотрите каталог и удалите их вручную.")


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
