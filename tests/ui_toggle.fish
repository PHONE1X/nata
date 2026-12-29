#!/usr/bin/env fish
# Изолированная проверка выбора предыдущего внешнего окна для кнопки мыши.
set -l root (realpath (dirname (status filename))/..)
set -l T (mktemp -d)
mkdir -p $T/bin
printf '%s\n' '#!/usr/bin/env fish' 'if test "$argv[1]" = clients' '    cat $FAKE_CLIENTS' 'end' >$T/bin/hyprctl
chmod +x $T/bin/hyprctl
set -gx PATH $T/bin $PATH
set -gx HYPRLAND_INSTANCE_SIGNATURE test
source $root/lib/wm.fish
sed -n '/^function wd_wm_previous_window/,/^end$/p' $root/bin/whisper-dictate | source
functions -q wd_wm_previous_window; or exit 1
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
set -l pass 0

set -gx FAKE_CLIENTS $T/clients1.json
printf '%s\n' '[{"address":"0xaaa","title":"Настройки Nata","class":"io.github.phone1x.Nata","focusHistoryID":0},{"address":"0xbbb","title":"Telegram","class":"org.telegram.desktop","focusHistoryID":1},{"address":"0xccc","title":"Kitty","class":"kitty","focusHistoryID":2}]' >$FAKE_CLIENTS
set -l got (wd_wm_previous_window)
set pass (math $pass + 1)
check "previous external skips Nata" test "$got" = (printf '0xbbb\tTelegram\torg.telegram.desktop')

set -gx FAKE_CLIENTS $T/clients2.json
printf '%s\n' '[{"address":"0xaaa","title":"Kitty","class":"kitty","focusHistoryID":0},{"address":"0xbbb","title":"Nata · Диктовка","class":"whisper-dictate-gui","focusHistoryID":1}]' >$FAKE_CLIENTS
set pass (math $pass + 1)
check "previous external returns empty when only Nata older" test -z (wd_wm_previous_window)

set -gx FAKE_CLIENTS $T/clients3.json
printf '%s\n' '[{"address":"0xaaa","title":"Настройки Nata","class":"io.github.phone1x.Nata","focusHistoryID":0},{"address":"0xddd","title":"Firefox","class":"firefox","focusHistoryID":2},{"address":"0xbbb","title":"VS Code","class":"Code","focusHistoryID":1}]' >$FAKE_CLIENTS
set pass (math $pass + 1)
check "previous external picks nearest history" test (wd_wm_previous_window) = (printf '0xbbb\tVS Code\tCode')

rm -rf $T
echo "ui toggle: $pass/$pass"
