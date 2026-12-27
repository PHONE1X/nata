#!/usr/bin/env bash
# Песочница для whisper-dictate: свой HOME, заглушки notify-send/wl-copy/hyprctl/secret-tool,
# DRY_RUN (ничего не вставляется, экран юзера не трогается).
# Использование: run.sh <wav> [VAR=значение ...]   (ключ OpenRouter берётся из secrets.env юзера, не печатается)
set -u
WAV="$1"; shift
T=/tmp/opencode/nt
REPO=/home/void/WORKSPACE/projects/nata
SCRIPT="${SCRIPT_UNDER_TEST:-$REPO/bin/whisper-dictate}"
rm -rf "$T/home" "$T/etc"
mkdir -p "$T/home/.cache/dictate/"{queue,pending,chunks,failed,partial} "$T/home/.config/whisper-dictate" \
         "$T/home/.local/state/dictate" "$T/stub-bin" "$T/etc" "$T/secrets"
for s in notify-send wl-copy hyprctl secret-tool; do cp "$REPO/tests/stubs/$s" "$T/stub-bin/$s"; done
: > "$T/notify.log"; : > "$T/clip.txt"
rm -f "$T/dictate.log"; [ -n "${CONF_SRC:-}" ] && cp "$CONF_SRC" "$T/home/.config/whisper-dictate/dictate.conf"; cp "$WAV" "$T/home/.cache/dictate/rec-000001.wav"
jq -n -c --arg wav "$T/home/.cache/dictate/rec-000001.wav" \
  '{wav:$wav,target_addr:"",target_title:"test",target_class:"test"}' > "$T/home/.cache/dictate/queue/000001.job"
KEY=$(grep -E '^OPENROUTER_API_KEY=' /home/void/.config/whisper-dictate/secrets.env | cut -d= -f2- | tr -d '"')
START=$(date +%s.%N)
env -i PATH="$T/stub-bin:/usr/local/bin:/usr/bin:/bin:$HOME/.local/bin" HOME="$T/home" LANG=C.UTF-8 \
  XDG_CONFIG_HOME="$T/home/.config" XDG_STATE_HOME="$T/home/.local/state" XDG_CACHE_HOME="$T/home/.cache" \
  WHISPER_DICTATE_SYSCONFDIR="$T/etc" STUB_SECRET_DIR="$T/secrets" STUB_NOTIFY_LOG="$T/notify.log" STUB_CLIP_FILE="$T/clip.txt" \
  OPENROUTER_API_KEY="$KEY" DICTATE_DRY_RUN=1 DICTATE_STATE_FILE="$T/states.json" \
  DICTATE_LOG_FILE="$T/dictate.log" \
  DICTATE_STT="${DICTATE_STT:-openrouter:openai/gpt-4o-mini-transcribe}" \
  "$@" \
  fish "$SCRIPT" --run-worker
END=$(date +%s.%N)
printf 'WALL: %s s\n' "$(LC_ALL=C awk -v a="$START" -v b="$END" 'BEGIN{printf "%.2f", b-a}')"
echo "--- dictate.log"; cat "$T/dictate.log" 2>/dev/null | sed -E 's/^[0-9-]+ //'
echo "--- notify.log"; cat "$T/notify.log"
echo "--- clipboard"; cat "$T/clip.txt"; echo
echo "--- failed/"; ls "$T/home/.cache/dictate/failed" 2>/dev/null
