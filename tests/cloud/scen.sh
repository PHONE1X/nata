#!/usr/bin/env bash
# scen.sh <сценарий-заглушки> [wav] [VAR=val ...]   (рабочий каталог: /tmp/opencode/nt)
HERE="$(dirname "$(readlink -f "$0")")"
T=/tmp/opencode/nt; mkdir -p "$T"
SC="$1"; shift
WAV="${1:-$T/tone5.wav}"; shift 2>/dev/null
[ -f "$T/tone5.wav" ] || ffmpeg -nostdin -v error -y -f lavfi -i "sine=frequency=300:duration=5" -ar 16000 -ac 1 -c:a pcm_s16le "$T/tone5.wav"
PORT=$((20000 + RANDOM % 10000))
: > "$T/stub.log"
python3 -I "$HERE/stub_stt.py" $PORT "$SC" &
SP=$!
sleep 0.5
"$HERE/run.sh" "$WAV" DICTATE_LOCAL_STT=off DICTATE_CLOUD_URL=http://127.0.0.1:$PORT/ "$@"
kill $SP 2>/dev/null; wait $SP 2>/dev/null
echo "--- stub.log"; cat "$T/stub.log"
