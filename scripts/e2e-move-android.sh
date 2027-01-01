#!/bin/zsh
# A phone follows when the relay gets another address, also if it was off meanwhile. Two local relays, of which the second uses
# the storage of the first. Needs the debug build on the emulator. Usage: scripts/e2e-move-android.sh [port] [folder for screenshots]
p1=${1:-8903}; p2=$((p1 + 1)); set -- http://127.0.0.1:$p1 ${2:-}; [[ -n $2 ]] || set -- $1
source ${0:A:h}/android-lib.sh; export TITIP_LAN=off; tmp=$TITIP_HOME
worker() { (cd $root/relay && exec npx wrangler dev ${3:-} ${4:-} --port $1 --inspector-port $(($1 + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay$2.log 2>&1 & }
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in ${${(v)jobstates##*:*:}%%=*}; do killtree $p; done; rm -rf $TITIP_HOME' EXIT
up() { for i in {1..120}; do curl -sf localhost:$1/health >/dev/null && return; sleep .5; done; echo "no relay on $1"; exit 1; }
worker $p1 1; up $p1; worker $p2 2 -c second-address.jsonc; up $p2
for q in $p1 $p2; do $adb reverse tcp:$q tcp:$q >/dev/null; done
$adb shell pm clear id.titip.app >/dev/null; $adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
echo -n k | $bin init http://127.0.0.1:$p1 >/dev/null || exit 1
$bin pair >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .2; done
start() { $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; }
start; sleep 2; enter "$(cat $tmp/code)"; expect "the phone pairs" 15 '! kill -0 $p 2>/dev/null'
phone=$($bin devices | awk '!/this device/{print $1}'); sleep 2
# What the second relay has seen of the phone. Its log does not have the device, but the computer is not connected there then.
text() { $adb shell am start -W -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT "$1" -n id.titip.app/.ShareActivity >/dev/null; }
followed() { $adb logcat -d -s Titip:I | grep -c "the relay has another address"; }
$adb shell am force-stop id.titip.app; $adb logcat -c
$bin server http://127.0.0.1:$p2 && echo "ok    the computer uses the second address" || { echo "FAIL  the computer"; fail=1; }
start; expect "a phone that was off follows" 20 '(( $(followed) == 1 ))'
$bin listen >$tmp/got 2>/dev/null & l=$!; sleep 3; text after-move; expect "and its text arrives" 12 'grep -qx after-move $tmp/got'; kill $l; wait $l 2>/dev/null
$adb shell am force-stop id.titip.app; $adb logcat -c; n=$(grep -c "/ws" $tmp/relay2.log); start
expect "it uses that address also after a restart" 12 '(( $(grep -c "/ws" $tmp/relay2.log) > n ))'; sleep 2
(( $(followed) == 0 )) && echo "ok    and does not move again" || { echo "FAIL  it moved again"; fail=1; }
$bin server http://127.0.0.1:$p1; expect "a connected phone follows, too" 15 '(( $(followed) == 1 ))'
$bin listen >$tmp/got 2>/dev/null & l=$!; sleep 3; text and-back; expect "and its text arrives there" 12 'grep -qx and-back $tmp/got'; kill $l
exit $fail
