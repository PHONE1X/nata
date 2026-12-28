#!/usr/bin/env fish
# Изолированная проверка доставки отложенного стримингового финала.
set -l root (realpath (dirname (status filename))/..)
for f in dictate_insert_stream_final
    sed -n "/^function $f\( \|\$\)/,/^end\$/p" $root/bin/whisper-dictate | source
    functions -q $f; or exit 1
end
set -g DICT_DIR (mktemp -d)
set -g PENDING_DIR $DICT_DIR/pending
set -g LOCKDIR $DICT_DIR/lock
set -g WD_LIBDIR $DICT_DIR/lib
mkdir -p $PENDING_DIR $LOCKDIR $WD_LIBDIR
touch $WD_LIBDIR/stream_live.py
set -g ACTIVE 0xAAA
set -g WINDOW_ADDR 0xAAA
set -g NOTIFY_COUNT 0
set -g WL_COPY_TEXT ""
set -g PY_RESULT applied
set -g PY_CAPTURE ""
function dictate_log
end
function wd_wm_active_address
    echo $ACTIVE
end
function wd_wm_focus
    set -g ACTIVE $argv[1]
end
function dictate_window_exists
    test "$argv[1]" = "$WINDOW_ADDR"
end
function notify-send
    set -g NOTIFY_COUNT (math $NOTIFY_COUNT + 1)
end
function wl-copy
    set -g WL_COPY_TEXT $argv[-1]
end
function python3
    set -l shown ""
    set -l final ""
    set -l result ""
    set -l i 1
    while test $i -le (count $argv)
        switch "$argv[$i]"
            case --shown-file
                set i (math $i + 1)
                set shown $argv[$i]
            case --apply-final
                set i (math $i + 1)
                set final $argv[$i]
            case --result
                set i (math $i + 1)
                set result $argv[$i]
        end
        set i (math $i + 1)
    end
    set -g PY_CAPTURE (cat $shown)"|"(cat $final)
    printf '%s' "$PY_RESULT" > $result
    return 0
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
set -g CHECKS 0
set -g PY_RESULT applied
dictate_insert_stream_final 0xAAA "черновик" "финальный итог"
set st $status
set CHECKS (math $CHECKS + 1)
check "applied returns 0" test $st -eq 0
set CHECKS (math $CHECKS + 1)
check "applied passes draft and final to helper" test "$PY_CAPTURE" = "черновик|финальный итог"
set CHECKS (math $CHECKS + 1)
check "applied does not notify or copy" test $NOTIFY_COUNT -eq 0 -a -z "$WL_COPY_TEXT"
set -g PY_RESULT postponed
set -g WL_COPY_TEXT ""
dictate_insert_stream_final 0xAAA "черновик" "итог"
set st $status
set CHECKS (math $CHECKS + 1)
check "postponed returns 2" test $st -eq 2
set CHECKS (math $CHECKS + 1)
check "postponed leaves clipboard untouched" test -z "$WL_COPY_TEXT" -a $NOTIFY_COUNT -eq 0
set -g PY_RESULT uncertain
dictate_insert_stream_final 0xAAA "черновик" "итог"
set st $status
set CHECKS (math $CHECKS + 1)
check "uncertain returns 1" test $st -eq 1
set CHECKS (math $CHECKS + 1)
check "uncertain copies final to clipboard" test "$WL_COPY_TEXT" = "итог"
set CHECKS (math $CHECKS + 1)
check "uncertain saves final to file" test "$(cat $DICT_DIR/stream-final-manual.txt)" = "итог"
set CHECKS (math $CHECKS + 1)
check "uncertain notifies once" test $NOTIFY_COUNT -eq 1
set -g WINDOW_ADDR 0xDEAD
set -g PY_CAPTURE ""
set -g WL_COPY_TEXT ""
dictate_insert_stream_final 0xAAA "черновик" "итог"
set st $status
set CHECKS (math $CHECKS + 1)
check "gone window returns 1" test $st -eq 1
set CHECKS (math $CHECKS + 1)
check "gone window copies final" test "$WL_COPY_TEXT" = "итог"
set CHECKS (math $CHECKS + 1)
check "gone window does not call helper" test -z "$PY_CAPTURE"
rm -rf $DICT_DIR
echo "deferred delivery: $CHECKS/$CHECKS"
