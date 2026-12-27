#!/bin/zsh
# Runs the release APK in a connected emulator against the live relay, in a temporary group.
# Uses the CLI as the computer side. Only for emulators: it clears the app's data.
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip
adb=(${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}/platform-tools/adb)
# `adb -e` also matches a real phone connected over Wi-Fi, so name the emulator explicitly.
serial=$($adb devices | awk '/^emulator-[0-9]+\tdevice$/{print $1; exit}')
[[ -n $serial ]] || { echo "no emulator is running"; exit 1; }
adb+=(-s $serial)
relay=${1:?relay URL}; out=${2:-$(mktemp -d)}; mkdir -p $out
export TITIP_HOME=$(mktemp -d); fail=0
trap 'kill $(jobs -p) 2>/dev/null; rm -rf $TITIP_HOME' EXIT
ui() { $adb exec-out uiautomator dump /dev/tty 2>/dev/null; }
has() { ui | grep -qF -- "$1"; }
tap() { # text of the element
  local b=$(ui | tr '>' '\n' | grep -iE "(text|content-desc)=\"$1\"" | head -1 | grep -oE '\[[0-9]+,[0-9]+\]' | tr -d '[]' | tr ',\n' '  ')
  [[ -n $b ]] || { echo "      no element: $1"; return 1; }
  local -a c=(${=b}); $adb shell input tap $(( (c[1]+c[3])/2 )) $(( (c[2]+c[4])/2 )); sleep 1; }
expect() { for i in {1..$2}; do eval $3 && { echo "ok    $1"; return; }; sleep 1; done; echo "FAIL  $1"; fail=1; $adb exec-out screencap -p > $out/fail-${1// /-}.png; }
shot() { $adb exec-out screencap -p > $out/$1.png; }

$adb shell pm clear id.titip.app >/dev/null
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2; shot 1-unpaired
# The scanner itself needs a camera, but opening it already runs code that a release build can break.
pid=$($adb shell pidof id.titip.app); tap "Scan pairing code"; sleep 3
[[ -n $pid && $($adb shell pidof id.titip.app) == $pid ]] && echo "ok    opening the scanner does not crash" || { echo "FAIL  scanner crash"; fail=1; }
has "Enter pairing code" || { $adb shell input keyevent BACK; sleep 1; }
until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
enter() { tap "Enter pairing code"; $adb shell "input text '$1'"; tap Pair; }
enter "$(sed -E 's/invite=.{8}/invite=AAAAAAAA/' $TITIP_HOME/code)"
expect "a wrong code is explained" 10 'has "Pairing code not valid"'; shot 1-bad-code
tap "Pair again"; expect "and can be tried again" 5 'has "Enter pairing code"'
enter "$(cat $TITIP_HOME/code)"
expect "phone pairs" 15 '! kill -0 $p 2>/dev/null'; wait $p || fail=1
expect "phone shows Connected" 8 'has Connected'; shot 2-paired
$adb shell cmd uimode night yes; sleep 2; shot 2-paired-dark; $adb shell cmd uimode night no; sleep 1
$bin devices
$bin listen > $TITIP_HOME/got 2>/dev/null & l=$!; sleep 3
$adb shell am start -W -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT "from-share" -n id.titip.app/.ShareActivity >/dev/null
expect "shared text reaches the computer" 8 'grep -qx from-share $TITIP_HOME/got'
kill $l; wait $l 2>/dev/null
f=$TITIP_HOME/foto\ e2e.jpg; head -c 2500000 /dev/urandom >$f
$adb shell "rm -f '/sdcard/Download/foto e2e.jpg'"
$bin send-file $f || fail=1
expect "a file arrives in Downloads" 15 '$adb exec-out "cat \"/sdcard/Download/foto e2e.jpg\" 2>/dev/null" | cmp -s - $f'
shot 2-file
mkdir $TITIP_HOME/in; $bin listen $TITIP_HOME/in >$TITIP_HOME/got 2>/dev/null & l=$!; sleep 2
media=$($adb shell "content query --uri content://media/external/file --projection _id --where \"_display_name='foto e2e.jpg'\"" | grep -oE '_id=[0-9]+' | tail -1 | cut -d= -f2)
$adb shell am start -W -a android.intent.action.SEND -t image/jpeg --eu android.intent.extra.STREAM content://media/external/file/$media --grant-read-uri-permission -n id.titip.app/.ShareActivity >/dev/null
expect "a file shared on the phone arrives here" 15 'cmp -s $f "$TITIP_HOME/in/foto e2e.jpg"'
kill $l; wait $l 2>/dev/null
$adb shell input keyevent HOME; sleep 1
echo -n "from-computer" | $bin send; sleep 2
$bin listen > $TITIP_HOME/got 2>/dev/null & l=$!; sleep 3
# The app was in the background, so the text can only come back if the phone's clipboard was set.
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; tap "Send clipboard"
expect "background clipboard set, then sent back by one tap" 8 'grep -qx from-computer $TITIP_HOME/got'
$adb shell input keyevent HOME; $adb shell cmd connectivity airplane-mode enable; sleep 3
$adb shell cmd connectivity airplane-mode disable
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null
expect "reconnects after losing the network" 25 'has "Connected"'
$adb shell am start -W -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT "after-airplane" -n id.titip.app/.ShareActivity >/dev/null
expect "still syncs after that" 15 'grep -qx after-airplane $TITIP_HOME/got'
kill $l; wait $l 2>/dev/null
# With two other devices, sharing a file asks for one, and only that one gets it.
c=$TITIP_HOME/second; mkdir -p $c/in $TITIP_HOME/in1
$bin pair > $TITIP_HOME/code2 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code2 ]]; do sleep .2; done
TITIP_HOME=$c $bin join < $TITIP_HOME/code2 >/dev/null || fail=1; wait $p
$bin listen $TITIP_HOME/in1 >/dev/null 2>&1 & l=$!
TITIP_HOME=$c $bin listen $c/in >/dev/null 2>&1 & l2=$!; sleep 3
share() { $adb shell am start -W -a android.intent.action.SEND -t image/jpeg --eu android.intent.extra.STREAM content://media/external/file/$media --grant-read-uri-permission -n id.titip.app/.ShareActivity >/dev/null; sleep 1; }
share; expect "sharing asks which device" 8 'has "Send to" && has "All devices"'; shot 4-choose
$adb shell input keyevent BACK; sleep 3
[[ -z $(ls $TITIP_HOME/in1 $c/in | grep foto) ]] && echo "ok    going back sends nothing" || { echo "FAIL  sent after going back"; fail=1; }
share
# Both are named after this computer, so take the first entry and see who got the file.
first=$(ui | tr '>' '\n' | grep 'android:id/text1' | head -1 | grep -oE ' text="[^"]*"' | cut -d'"' -f2)
tap "$first"; shot 4-sending
expect "one device gets it" 15 'cmp -s $f "$TITIP_HOME/in1/foto e2e.jpg" || cmp -s $f "$c/in/foto e2e.jpg"'; sleep 2
[[ $(ls $TITIP_HOME/in1 $c/in | grep -c foto) -eq 1 ]] && echo "ok    and the other does not" || { echo "FAIL  both got it"; fail=1; }
share; tap "All devices"
expect "all devices get it" 15 '[[ $(ls $TITIP_HOME/in1 $c/in | grep -c foto) -eq 3 ]]'
kill $l $l2; wait $l $l2 2>/dev/null
$bin remove $(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["device"])' $c/config.json) || fail=1
sleep 1
# A refused device must be able to start over without a crash.
$bin remove $($bin devices | awk '!/this device/{print $1}')
expect "removed phone says so" 10 'has "Not in a group"'; shot 3-removed
sleep 2; tap "Pair again"
expect "pair again returns to the start" 5 'has "Scan pairing code"'
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!; sleep 2; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
enter "$(cat $TITIP_HOME/code)"; wait $p
$bin listen >/dev/null 2>&1 & l=$!; sleep 2
tap "More options"; tap "Unpair this phone"; tap "Unpair"
expect "unpairing on the phone removes it here too" 8 '[[ $($bin devices | wc -l) -eq 1 ]]'
kill $l
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
