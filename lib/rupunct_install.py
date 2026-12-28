#!/usr/bin/env python3
"""Установка RUPunct Small (пунктуация + регистр, русский) для Nata.

Скачивает три файла закреплённой ревизии ekhozitsky/rupunct-small-onnx
(модель INT8 ~29 МБ, tokenizer.json, config.json) с проверкой размера и SHA-256,
создаёт отдельный venv с onnxruntime + tokenizers==0.23.3 и кладёт
polish-rupunct.py в ~/.local/share/whisper-dictate/rupunct.

Использование: rupunct_install.py [install|status|uninstall] [--data-dir DIR]
"""
import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import urllib.request
from pathlib import Path

REV = "c4a35be7e4a413cdfb08427db75b621b571569c9"
BASE = f"https://huggingface.co/ekhodzitsky/rupunct-small-onnx/resolve/{REV}/"
FILES = [
    ("rupunct_small_int8.onnx", 29259673, "b105da023474d98aa13ba18953ae67b04b17bd0595034bc06030c17536893933"),
    ("tokenizer.json", 2413439, "7ca617388c2092a3a84272025c52bbf3c6db0aee225c0351186295c0b5d3ddc6"),
    ("config.json", 2527, "6924a8cf41ec2bd3a3aa73a387ae0ccd0aed253ec7cac4d2f53c7d27440891eb"),
]
DEFAULT_DATA = Path("~/.local/share/whisper-dictate/rupunct")


def say(m):
    print(m, flush=True)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def valid(path: Path, size: int, sha: str) -> bool:
    return path.is_file() and path.stat().st_size == size and sha256(path) == sha


def download(data: Path, name: str, size: int, sha: str):
    out = data / name
    if valid(out, size, sha):
        say(f"  уже есть: {name}")
        return
    tmp = data / (name + ".tmp")
    url = BASE + name
    say(f"  скачиваю {name}…")
    req = urllib.request.Request(url, headers={"User-Agent": "nata-rupunct/1"})
    with urllib.request.urlopen(req, timeout=120) as r, open(tmp, "wb") as f:
        shutil.copyfileobj(r, f)
    if not valid(tmp, size, sha):
        tmp.unlink(missing_ok=True)
        raise RuntimeError(f"{name}: размер или SHA-256 не совпали")
    os.replace(tmp, out)
    say(f"  готово: {name} ({size / 1048576:.1f} МБ)")


def install_venv(data: Path):
    venv = data / "venv"
    py = venv / "bin/python"
    if not py.is_file():
        say("Создаю venv…")
        subprocess.run([sys.executable, "-m", "venv", str(venv)], check=True)
    check = subprocess.run(
        [str(py), "-c", "import onnxruntime, tokenizers, numpy"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    if check.returncode != 0:
        say("Устанавливаю onnxruntime и tokenizers (pip, один раз)…")
        subprocess.run(
            [str(py), "-m", "pip", "install", "--quiet", "--disable-pip-version-check",
             "onnxruntime", "tokenizers==0.23.3"],
            check=True,
        )
    return py


def cmd_status(data: Path):
    ok = True
    for name, size, sha in FILES:
        p = data / name
        good = valid(p, size, sha)
        ok = ok and good
        say(f"  {'OK' if good else 'нет/битый'}: {name}")
    py = data / "venv/bin/python"
    good_py = py.is_file() and subprocess.run(
        [str(py), "-c", "import onnxruntime, tokenizers, numpy"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    ).returncode == 0
    ok = ok and good_py and (data / "polish-rupunct.py").is_file()
    say(f"  {'OK' if good_py else 'нет'}: venv (onnxruntime+tokenizers)")
    say(f"  {'OK' if (data / 'polish-rupunct.py').is_file() else 'нет'}: polish-rupunct.py")
    say("RUPunct Small готов" if ok else "RUPunct Small не установлен полностью")
    return 0 if ok else 1


def cmd_install(data: Path):
    for tool in ("python3",):
        if not shutil.which(tool):
            raise RuntimeError("Не найден python3")
    data.mkdir(parents=True, exist_ok=True)
    for name, size, sha in FILES:
        download(data, name, size, sha)
    install_venv(data)
    src = Path(__file__).resolve().parent / "polish-rupunct.py"
    if not src.is_file():
        raise RuntimeError(f"Нет файла {src}")
    dst = data / "polish-rupunct.py"
    shutil.copy2(src, dst)
    dst.chmod(0o755)
    say(f"RUPunct Small установлен: {data}")
    return cmd_status(data)


def cmd_uninstall(data: Path):
    marker = data / ".nata-rupunct"
    if not marker.is_file():
        say(f"Не трогаю {data}: нет маркера .nata-rupunct (не наша установка)")
        return 1
    shutil.rmtree(data)
    say("RUPunct Small удалён.")
    return 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("action", nargs="?", default="install", choices=["install", "status", "uninstall"])
    ap.add_argument("--data-dir", default=os.environ.get("RUPUNCT_DIR", str(DEFAULT_DATA)))
    a = ap.parse_args()
    data = Path(a.data_dir).expanduser()
    try:
        if a.action == "status":
            return cmd_status(data)
        if a.action == "uninstall":
            return cmd_uninstall(data)
        data.mkdir(parents=True, exist_ok=True)
        (data / ".nata-rupunct").write_text("RUPunct Small installed by Nata\n")
        return cmd_install(data)
    except Exception as e:  # noqa: BLE001
        say("ОШИБКА: " + str(e))
        return 1


if __name__ == "__main__":
    sys.exit(main())
