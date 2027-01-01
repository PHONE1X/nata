#!/usr/bin/env bash
set -euo pipefail

# Ветка, из которой ставится Voxline. Этот файл живёт в ветке no-translate —
# версии без перевода и без режима текста, поэтому по умолчанию ставится
# именно она. Поставить обычную (master):  NATA_BRANCH=master bash install.sh
BRANCH="${NATA_BRANCH:-no-translate}"

command -v git >/dev/null || { echo "Нужен git: sudo pacman -S git" >&2; exit 1; }
command -v makepkg >/dev/null || { echo "Нужен makepkg (base-devel)" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo ":: клонирую ветку $BRANCH"
git clone --depth 1 --branch "$BRANCH" https://github.com/PHONE1X/voxline.git "$tmp/nata"
cd "$tmp/nata/packaging/nata"
makepkg -si
