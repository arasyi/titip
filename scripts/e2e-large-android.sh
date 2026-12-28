#!/bin/zsh
# Files that are too large for the relay, to and from a phone on the same network. Usage: scripts/e2e-large-android.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb root >/dev/null; $adb wait-for-device; sleep 2
# Private addresses only: the relay stays reachable.
nets=(10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10)
rule() { for n in $nets; do $adb shell iptables -w $1 OUTPUT -p tcp ! --sport 5555 -d $n -j DROP; done 2>/dev/null; } # adb itself uses 5555
D=/sdcard/Download
rule -D; trap 'rule -D; $adb shell rm -f $D/large-out.bin $D/large-in.bin; kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $TITIP_HOME' EXIT; trap 'exit 1' TERM INT
$adb shell pm clear id.titip.app >/dev/null
$adb shell pm grant id.titip.app android.permission.ACCESS_LOCAL_NETWORK; $adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$adb shell "rm -f $D/large*; head -c 260000000 /dev/urandom >$D/large-out.bin"
$adb shell am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d file://$D/large-out.bin >/dev/null
head -c 260000000 /dev/urandom >$TITIP_HOME/large-in.bin; mkdir $TITIP_HOME/in
$bin init $relay <$root/.relay-key >/dev/null || exit 1
$bin pair >$TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}')
sum() { shasum -a 256 | cut -c1-64; }
there() { $adb shell sha256sum $1 2>/dev/null | cut -c1-64; }

$bin send-file $TITIP_HOME/large-in.bin $phone >/dev/null 2>$TITIP_HOME/how
grep -q "local network" $TITIP_HOME/how && echo "ok    a large file goes to the phone" || { echo "FAIL  to the phone: $(tail -2 $TITIP_HOME/how)"; fail=1; }
[[ $(there $D/large-in.bin) == $(sum <$TITIP_HOME/large-in.bin) ]] && echo "ok    and it is the same" || { echo "FAIL  large-in.bin differs"; fail=1; }

$bin listen $TITIP_HOME/in >/dev/null 2>$TITIP_HOME/log & l=$!; sleep 3
media=$($adb shell "content query --uri content://media/external/file --projection _id --where \"_display_name='large-out.bin'\"" | grep -oE '_id=[0-9]+' | tail -1 | cut -d= -f2)
share() { $adb shell su 2000 am start -W -a android.intent.action.SEND -t application/octet-stream -d content://media/external/file/$media --eu android.intent.extra.STREAM content://media/external/file/$media --grant-read-uri-permission -n id.titip.app/.ShareActivity >/dev/null; }
part() { find $TITIP_HOME/incoming -type f 2>/dev/null | wc -l; }
halfway() { for i in {1..100}; do (( $(part) > 15 )) && break; sleep .1; done; rule -I; }
share; halfway; n=$(part); (( n > 15 && n < 240 )) && echo "ok    one from the phone is held up halfway ($n parts)" || { echo "FAIL  not halfway: $n parts"; fail=1; }
sleep 8; rule -D
expect "it goes on after the network was away" 40 '[[ -e $TITIP_HOME/in/large-out.bin ]]'
[[ $(there $D/large-out.bin) == $(sum <$TITIP_HOME/in/large-out.bin) ]] && echo "ok    and it is the same" || { echo "FAIL  large-out.bin differs"; fail=1; }
rm -f $TITIP_HOME/in/*(N); sleep 1

share; halfway; $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null
expect "it shows its progress" 8 'ui | grep -qE "Sending[^\"]*, [0-9]+%"'; shot large-sending
tap Cancel; rule -D; expect "it can be cancelled" 25 'has "Cancelled"'; shot large-cancelled
sleep 3; [[ -z $(ls -A $TITIP_HOME/in) ]] && echo "ok    and the computer gets nothing" || { echo "FAIL  the computer has $(ls -A $TITIP_HOME/in)"; fail=1; }

kill $l; wait $l 2>/dev/null; sleep 12; share; $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null
expect "without the computer it says why" 20 'has "same network"'; shot large-away
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
