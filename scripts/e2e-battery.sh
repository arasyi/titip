#!/bin/zsh
# What the phone sends over mobile data while nobody uses it, and that it still finds the computer on the Wi-Fi.
# Usage: scripts/e2e-battery.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb root >/dev/null; sleep 2; $adb wait-for-device
lan=($(ifconfig | awk '/inet /&&!/127\./{print $2}'))
rules() { local a; for a in $lan; do $adb shell "while iptables -D OUTPUT -d $a -p tcp --syn -j DROP 2>/dev/null; do :; done"; [[ $1 == on ]] && $adb shell iptables -I OUTPUT -d $a -p tcp --syn -j DROP; done; }
# Packets to the computer's addresses, which mobile data cannot reach: nothing answers there.
tries() { $adb shell iptables -L OUTPUT -v -n -x | awk '/DROP/{n+=$1} END{print n+0}'; }
uid() { $adb shell pm list packages -U id.titip.app | sed 's/.*uid://'; }
sent() { $adb shell 'iptables -L OUTPUT -v -n -x; ip6tables -L OUTPUT -v -n -x' | awk '/owner UID/{n+=$1; k++} END{print k ? n : "no-counter"}'; }
both() { $adb shell "iptables $1; ip6tables $1"; }
trap 'rules off; both "-D OUTPUT -m owner --uid-owner $u" 2>/dev/null; [[ -n ${port:-} ]] && both "-D OUTPUT -p tcp --sport $port -j DROP" 2>/dev/null; $adb shell svc wifi enable; kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $TITIP_HOME' EXIT
rules off; $adb shell "svc wifi enable; svc data enable"; $adb shell pm clear id.titip.app >/dev/null; u=$(uid)
for p in ACCESS_LOCAL_NETWORK POST_NOTIFICATIONS; do $adb shell pm grant id.titip.app android.permission.$p; done
$adb shell dumpsys deviceidle whitelist +id.titip.app >/dev/null
$bin init $relay <$root/.relay-key >/dev/null || exit 1
$bin pair >$TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
app() { $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; }
app; enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
serve() { $bin listen >>$TITIP_HOME/out 2>/dev/null & l=$!; }; serve
expect "on the Wi-Fi, the computer is near" 25 'has "Local network"'

rules on; both "-A OUTPUT -m owner --uid-owner $u"; $adb shell svc wifi disable
expect "on mobile data, it is connected" 25 'has "Connected"'
$adb shell input keyevent HOME; sleep 8; $adb shell input keyevent SLEEP; sleep 2
a=$(tries); $adb shell input keyevent WAKEUP; sleep 30; $adb shell input keyevent SLEEP; b=$(tries)
echo "      looked for the computer $((b - a)) times in 30 s after the screen went on"
(( b == a )) && echo "ok    it does not look for the computer" || { echo "FAIL  it looks for the computer"; fail=1; }
sleep 5; a=$(sent); sleep 65; b=$(sent); (( a > 0 )) || { echo "FAIL  nothing was counted: $a"; fail=1; }
echo "      sent $((b - a)) packets in 65 s with the screen off"
(( b == a )) && echo "ok    it is silent" || { echo "FAIL  it is not silent"; fail=1; }
kill $l; wait $l 2>/dev/null; echo -n "for-a-quiet-phone" | $bin send 2>/dev/null; serve
$adb shell input keyevent WAKEUP; $adb shell wm dismiss-keyguard; app
expect "a text still arrives" 8 'has "for-a-quiet-phone"'

# The network forgets a quiet connection without a word, as mobile networks do.
port=$($adb shell ss -tne | awk -v u=uid:$u '$0 ~ u && /:443 /{sub(/.*:/, "", $4); print $4; exit}'); [[ -n $port ]] || { echo "FAIL  no connection found"; fail=1; }
both "-I OUTPUT -p tcp --sport ${port:-1} -j DROP"; sleep 1
$adb shell am start -W -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT over-a-lost-connection -n id.titip.app/.ShareActivity >/dev/null; t=$SECONDS
expect "a text gets out when the connection was lost" 30 'grep -qx over-a-lost-connection $TITIP_HOME/out'; echo "      after $((SECONDS - t)) s"

rules off; $adb shell svc wifi enable
expect "back on the Wi-Fi, the computer is near again" 40 'has "Local network"'
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
