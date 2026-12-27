#!/usr/bin/env fish
# Unit-level routing check: load function definitions, never run the application or network.
set -l root (realpath (dirname (status filename))/..)
source $root/lib/common.fish
for f in dictate_stt_config dictate_stt_fallback_config dictate_cloud_args
    sed -n "/^function $f\( \|\$\)/,/^end\$/p" $root/bin/whisper-dictate | source
    functions -q $f; or exit 1
end
set -g GROQ_API_KEY synthetic-only
set -g STT_FALLBACK groq:synthetic
set -g CLOUD_URL http://127.0.0.1:19002/v1/audio/transcriptions
set -g touched no
# If called, this indicates an unnecessary read (no real secret I/O).
function dictate_secrets
    echo '{"apiKeys":{"openrouter":"synthetic-only"}}'
end
set result (dictate_stt_config)
test "$result" = (printf 'local\tlocal'); or exit 1
dictate_stt_fallback_config >/dev/null; and exit 1
dictate_cloud_args out model local prompt synthetic 5
contains -- --noproxy $DICTATE_CURL_ARGS; or exit 1
contains -- @- $DICTATE_CURL_ARGS; and exit 1
set -g CLOUD_URL https://openrouter.ai/api/v1/audio/transcriptions
dictate_stt_fallback_config >/dev/null; or exit 1
dictate_cloud_args out model synthetic-only prompt synthetic 5
contains -- @- $DICTATE_CURL_ARGS; or exit 1
string match -q '*synthetic-only*' -- $DICTATE_CURL_ARGS; and exit 1
echo 'routing: loopback/no provider token/no cloud fallback; configured cloud path still eligible, token absent from curl argv'
