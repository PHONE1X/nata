#!/usr/bin/env fish
# Source only the isolated functions; never execute the real entry point,
# launch recorders, read secrets, or send input.
set -l root (realpath (dirname (status filename))/..)
for f in dictate_stream_owns dictate_stream_cleanup dictate_stream_abandon dictate_stream_start dictate_stream_stop dictate_stream_finish
    sed -n "/^function $f\( \|\$\)/,/^end\$/p" $root/bin/whisper-dictate | source
    functions -q $f; or exit 1
end
set -g DICT_DIR (mktemp -d)
set -g WD_LIBDIR $root/lib
set -g WORKER_LOCK $DICT_DIR/worker
set -g STREAMING on
function dictate_log
end
function notify-send
end
function sleep
end
function dictate_list_jobs
end
function dictate_list_pending
end
function setsid
    touch $DICT_DIR/UNEXPECTED_LAUNCH
    return 1
end
function setup_stream --argument-names owner
    mkdir -p $DICT_DIR/stream.owner $DICT_DIR/stream-$owner
    printf '%s\n' $owner >$DICT_DIR/stream.owner/seq
    touch $DICT_DIR/stream-$owner/live.pid
    touch $DICT_DIR/stream-$owner/stream.pid
end
function check --argument-names label
    set -l cmd $argv[2..]
    if test "$cmd[1]" = not
        if $cmd[2..]
            echo "FAIL $label"
            exit 1
        end
    else if not $cmd
        echo "FAIL $label"
        exit 1
    end
    echo "ok $label"
end

setup_stream 000001
dictate_stream_start /nonexistent.wav 000002 0x123
check "new stream cannot overwrite owner" test (cat $DICT_DIR/stream.owner/seq) = 000001
check "no new stream launched" not test -e $DICT_DIR/UNEXPECTED_LAUNCH
dictate_stream_stop 000002 cancel
check "stale stop cannot write a marker" not test -e $DICT_DIR/stream-000001/stream.stop
dictate_stream_finish 000002 "wrong job"
check "stale finish cannot change prior result" not test -e $DICT_DIR/stream-000001/stream.final
check "stale finish not reported as applied" test "$DICTATE_STREAM_APPLIED" = 0

printf uncleared >$DICT_DIR/stream-000001/stream.result
dictate_stream_finish 000001 "manual final"
check "uncleared suppresses automatic paste" test "$DICTATE_STREAM_APPLIED" = 1
check "manual final saved exactly" test "$(cat $DICT_DIR/stream-final-000001.txt)" = "manual final"
check "terminal result releases owner" not test -d $DICT_DIR/stream.owner

setup_stream 000002
printf untouched >$DICT_DIR/stream-000002/stream.result
dictate_stream_finish 000002 "safe final"
check "untouched permits ordinary paste" test "$DICTATE_STREAM_APPLIED" = 0

setup_stream 000003
printf kept >$DICT_DIR/stream-000003/stream.result
dictate_stream_finish 000003 "polished final"
check "kept does not paste twice" test "$DICTATE_STREAM_APPLIED" = 1
check "polished final still accessible" test "$(cat $DICT_DIR/stream-final-000003.txt)" = "polished final"

setup_stream 000004
dictate_stream_finish 000004 "timeout final"
check "timeout suppresses duplicate" test "$DICTATE_STREAM_APPLIED" = 1
check "timeout final saved" test "$(cat $DICT_DIR/stream-final-000004.txt)" = "timeout final"
check "without result owner is retained" test (cat $DICT_DIR/stream.owner/seq) = 000004
printf cleared >$DICT_DIR/stream-000004/stream.result
dictate_stream_abandon 000004
check "acknowledged cancel releases owner" not test -d $DICT_DIR/stream.owner
setup_stream 000005
printf uncleared >$DICT_DIR/stream-000005/stream.result
dictate_stream_abandon 000005
check "unclear cancelled draft remembered on retry" test -f $DICT_DIR/stream-review-000005
dictate_stream_finish 000005 "retried final"
check "retry cannot duplicate unclear draft" test "$DICTATE_STREAM_APPLIED" = 1
check "retry final still accessible" test "$(cat $DICT_DIR/stream-final-000005.txt)" = "retried final"
setup_stream 000006
printf 'черновик' >$DICT_DIR/stream-000006/stream.shown
printf deferred >$DICT_DIR/stream-000006/stream.result
dictate_stream_finish 000006 "финальный итог"
check "deferred does not paste directly" test "$DICTATE_STREAM_APPLIED" = 0
check "deferred preserves known draft" test "$DICTATE_STREAM_DEFERRED" = "черновик"
check "deferred releases owner" not test -d $DICT_DIR/stream.owner
check "deferred did not save fallback" not test -f $DICT_DIR/stream-final-000006.txt
setup_stream 000007
printf deferred >$DICT_DIR/stream-000007/stream.result
dictate_stream_finish 000007 "без черновика"
check "deferred without proof suppresses paste" test "$DICTATE_STREAM_APPLIED" = 1
check "deferred without proof saves final" test "$(cat $DICT_DIR/stream-final-000007.txt)" = "без черновика"
setup_stream 000008
printf uncertain >$DICT_DIR/stream-000008/stream.result
dictate_stream_finish 000008 "частичный итог"
check "uncertain suppresses paste" test "$DICTATE_STREAM_APPLIED" = 1
check "uncertain saves final" test "$(cat $DICT_DIR/stream-final-000008.txt)" = "частичный итог"
echo "stream orchestration: 26/26"
