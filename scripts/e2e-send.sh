#!/bin/zsh
# The clipboard to one device instead of all, and the theme, on the phone. Usage: scripts/e2e-send.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb shell am force-stop id.titip.app; $adb shell pm clear id.titip.app >/dev/null; sleep 2; $adb shell cmd uimode night no >/dev/null
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
expect "with one device there is nothing to choose" 10 'has "Your devices" && ! has "to one device"'
c=$TITIP_HOME/second; mkdir $c; $bin pair > $TITIP_HOME/code2 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code2 ]]; do sleep .2; done
TITIP_HOME=$c $bin join < $TITIP_HOME/code2 >/dev/null || fail=1; wait $p
echo -n first | $bin send >/dev/null 2>&1; sleep 2
$bin listen > $TITIP_HOME/got1 2>/dev/null & TITIP_HOME=$c $bin listen > $c/got2 2>/dev/null &
got() { cat $TITIP_HOME/got1 $c/got2 | grep -cx $1; }
expect "with two there is" 10 'has "to one device"'; shot 10-two
tap "Send clipboard to one device"; expect "it asks who" 8 'has "Send clipboard to" && has "Shared clipboard"'; shot 10-ask
n=$(got first)
tap "$(ui | tr '>' '\n' | grep -oE ' text="[^"]+"' | cut -d'"' -f2 | grep -A1 -x 'Send clipboard to' | tail -1)"
expect "one device gets it" 10 '(( $(got first) == n + 1 ))'; sleep 3
(( $(got first) == n + 1 )) && echo "ok    and the other does not" || { echo "FAIL  both got it"; fail=1; }
tap "Send clipboard"; expect "the large part sends to both" 10 '(( $(got first) == n + 3 ))'
bright() { $adb exec-out screencap | python3 -c 'import sys; d=sys.stdin.buffer.read()[16:]; g=d[1::4*997]; print("light" if sum(g)/len(g) > 128 else "dark")'; }
looks() { [[ $(bright) == $1 ]]; }
tap "Settings"; expect "it is light like the phone" 5 'looks light'; shot 10-light
tap "Dark"; expect "dark can be chosen" 8 'looks dark'; expect "and the settings stay open" 3 'has "Automatic follows"'; shot 10-dark
$adb shell am force-stop id.titip.app; $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2; expect "it stays after a restart" 8 'looks dark'; shot 10-restart
tap "Settings"; tap "Automatic"; expect "automatic follows the phone again" 8 'looks light'
$adb shell cmd uimode night yes >/dev/null; expect "also when it turns dark" 8 'looks dark'; shot 10-auto-dark; $adb shell cmd uimode night no >/dev/null
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
