#!/usr/bin/env bash
# Песочница для whisper-dictate: свой HOME, заглушки notify-send/wl-copy/hyprctl/secret-tool,
# DRY_RUN (ничего не вставляется, экран юзера не трогается).
# Только локальный тестовый сервер и синтетические данные; секреты пользователя не читаются.
set -eu
WAV="${1:?укажите синтетический WAV}"; shift
umask 077
T=$(mktemp -d)
trap 'rm -rf -- "$T"' EXIT
REPO=$(cd -- "$(dirname -- "$0")/../.." && pwd)
url=""
for arg in "$@"; do
  case "$arg" in
    DICTATE_CLOUD_URL=*) url=${arg#*=} ;;
    DICTATE_CLOUD_MIN_TIMEOUT=*|DICTATE_CLOUD_TIMEOUT_PER_SEC=*|DICTATE_CLOUD_RETRY_BUDGET=*|DICTATE_LOCAL_STT=*|DICTATE_CLOUD_CHUNK_SECONDS=*|DICTATE_CLOUD_QUEUE_SEC_PER_CHUNK=*) ;;
    *) echo "Параметр не разрешён в офлайн-проверке" >&2; exit 64 ;;
  esac
done
[[ "$url" =~ ^http://127\.0\.0\.1:[0-9]+(/v1/audio/transcriptions|/)?$ ]] || { echo "Нужен loopback URL тестового сервера" >&2; exit 64; }
SCRIPT="${SCRIPT_UNDER_TEST:-$REPO/bin/whisper-dictate}"
mkdir -p "$T/home/.cache/dictate/"{queue,pending,chunks,failed,partial} "$T/home/.config/whisper-dictate" \
         "$T/home/.local/state/dictate" "$T/stub-bin" "$T/etc" "$T/secrets"
for s in notify-send wl-copy hyprctl secret-tool; do cp "$REPO/tests/stubs/$s" "$T/stub-bin/$s"; done
: > "$T/notify.log"; : > "$T/clip.txt"
cp "$WAV" "$T/home/.cache/dictate/rec-000001.wav"
jq -n -c --arg wav "$T/home/.cache/dictate/rec-000001.wav" \
  '{wav:$wav,target_addr:"",target_title:"test",target_class:"test"}' > "$T/home/.cache/dictate/queue/000001.job"
# Эти тесты никогда не должны передавать ключи из исходного HOME.
START=$(date +%s.%N)
env -i PATH="$T/stub-bin:$(dirname -- "$(command -v fish)"):/usr/local/bin:/usr/bin:/bin" HOME="$T/home" LANG=C.UTF-8 \
  XDG_CONFIG_HOME="$T/home/.config" XDG_STATE_HOME="$T/home/.local/state" XDG_CACHE_HOME="$T/home/.cache" \
  WHISPER_DICTATE_SYSCONFDIR="$T/etc" STUB_SECRET_DIR="$T/secrets" STUB_NOTIFY_LOG="$T/notify.log" STUB_CLIP_FILE="$T/clip.txt" \
  OPENROUTER_API_KEY=synthetic-test-only DICTATE_POLISH=off DICTATE_DRY_RUN=1 DICTATE_STATE_FILE="$T/states.json" \
  DICTATE_LOG_FILE="$T/dictate.log" \
  DICTATE_STT="openrouter:synthetic-model" \
  "$@" \
  fish "$SCRIPT" --run-worker
END=$(date +%s.%N)
printf 'WALL: %s s\n' "$(LC_ALL=C awk -v a="$START" -v b="$END" 'BEGIN{printf "%.2f", b-a}')"
echo "--- dictate.log"; cat "$T/dictate.log" 2>/dev/null | sed -E 's/^[0-9-]+ //'
echo "--- notify.log"; cat "$T/notify.log"
echo "--- clipboard"; cat "$T/clip.txt"; echo
echo "--- failed/"; ls "$T/home/.cache/dictate/failed" 2>/dev/null
