#!/usr/bin/env bash
# scen.sh <сценарий-заглушки> [wav] [VAR=val ...]   (рабочий каталог: /tmp/opencode/nt)
HERE="$(dirname "$(readlink -f "$0")")"
set -eu
T=$(mktemp -d)
SP=""
trap 'if [[ -n "$SP" ]]; then kill "$SP" 2>/dev/null || true; wait "$SP" 2>/dev/null || true; fi; rm -rf -- "$T"' EXIT
SC="$1"; shift
WAV="${1:-$T/tone5.wav}"; if (( $# )); then shift; fi
[ -f "$T/tone5.wav" ] || ffmpeg -nostdin -v error -y -f lavfi -i "sine=frequency=300:duration=5" -ar 16000 -ac 1 -c:a pcm_s16le "$T/tone5.wav"
PORT=0 # порт выбирает ядро; stub сообщает фактический номер через частный файл
: > "$T/stub.log"
python3 -I "$HERE/stub_stt.py" $PORT "$SC" "$T/stub.log" "$T/port" &
SP=$!
for _ in {1..100}; do [[ -s "$T/port" ]] && break; kill -0 "$SP" || exit 1; sleep 0.05; done
PORT=$(cat -- "$T/port")
[[ "$PORT" =~ ^[0-9]+$ ]]
"$HERE/run.sh" "$WAV" DICTATE_LOCAL_STT=off DICTATE_CLOUD_URL=http://127.0.0.1:$PORT/ "$@"
grep -q 'code=' "$T/stub.log" || { echo "Запрос не дошёл до заглушки" >&2; exit 1; }
if grep -q 'authorization=present' "$T/stub.log"; then echo "Loopback не должен получать Authorization" >&2; exit 1; fi
echo "--- stub.log"; cat "$T/stub.log"
