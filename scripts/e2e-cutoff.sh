#!/bin/zsh
# The internet goes away, but the phone and the computer are still on the same network.
# With "mobile", the phone goes on with mobile data, as Android does when the Wi-Fi has no internet.
# Usage: scripts/e2e-cutoff.sh <relay URL> <folder for screenshots> [mobile]
mobile=${3:-}
source ${0:A:h}/android-lib.sh
export TITIP_KEYS=$TITIP_HOME/keys TITIP_CUT_OFF=$TITIP_HOME/cut-off; : >$TITIP_KEYS
$adb root >/dev/null; sleep 2; $adb wait-for-device
# Like a router without internet: nothing is refused, there is just no answer.
block() { local t; for t in iptables ip6tables; do $adb shell "while $t -D OUTPUT $1 2>/dev/null; do :; done"; [[ $2 == on ]] && $adb shell $t -I OUTPUT $1; done; }
rule="-p tcp --dport 443 -j DROP"; state="Local network only"
[[ -n $mobile ]] && { rule="-o wlan0 -p tcp -m multiport --dports 80,443 -j DROP"; state="Connected"; }
default() { $adb shell dumpsys connectivity | awk '/Active default network/{n=$NF} END{print n}'; }
internet() {
  if [[ $1 == off ]]; then touch $TITIP_CUT_OFF; block "$rule" on; else rm -f $TITIP_CUT_OFF; block "$rule" off; fi
  [[ -n $mobile ]] && { $adb shell "svc data enable; svc wifi disable"; sleep 2; $adb shell svc wifi enable; }; }
trap 'internet on; kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $TITIP_HOME' EXIT
internet on; $adb shell pm clear id.titip.app >/dev/null
for p in ACCESS_LOCAL_NETWORK POST_NOTIFICATIONS; do $adb shell pm grant id.titip.app android.permission.$p; done
$adb shell appops set id.titip.app MANAGE_EXTERNAL_STORAGE allow
$bin init $relay <$root/.relay-key >/dev/null || exit 1
$bin pair >$TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
app() { $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; }
app; enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}'); $bin allow $phone control on; $bin allow $phone pointer on
mkdir -p $TITIP_HOME/in; $adb shell "mkdir -p /sdcard/Pictures/d; head -c 3000000 /dev/urandom >/sdcard/Pictures/d/a.bin"
serve() { : >$TITIP_HOME/log; $bin listen $TITIP_HOME/in >>$TITIP_HOME/out 2>>$TITIP_HOME/log & l=$!; }
stop() { kill $l; wait $l 2>/dev/null; }
share() { $adb shell am start -W -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT "$1" -n id.titip.app/.ShareActivity >/dev/null; }
serve; expect "both are online, and near" 25 'has "Local network"'; allow_files

internet off
[[ -n $mobile ]] && expect "the phone is on mobile data, and has Wi-Fi" 40 '$adb shell "dumpsys connectivity | grep -E \"NetworkAgentInfo.*network\{$(default)\}\"" | grep -q CELLULAR && $adb shell ip addr show wlan0 | grep -q "inet "'
share "just-after"; expect "a text sent before anybody noticed arrives" ${${mobile:+40}:-8} 'grep -qx just-after $TITIP_HOME/out'
app; expect "the computer notices" 15 'grep -q "local network only: true" $TITIP_HOME/log'
expect "and the phone, too" 25 'has "$state"'; sleep 2; shot 30-local
expect "the computer is still shown as near" 15 'has "Control "'
tap "Control .*"; tap Touchpad; : >$TITIP_KEYS; expect "the touchpad works" 5 'has "Right click"'; tap "Right click"; expect "and clicks" 5 'grep -q "Click(true" $TITIP_KEYS'
$adb shell input keyevent BACK; sleep 1; share "from-phone"; expect "a text from the phone arrives" 6 'grep -qx from-phone $TITIP_HOME/out'
stop
t=$SECONDS; echo -n "from-computer" | $bin send 2>$TITIP_HOME/how && echo "ok    a text goes to the phone, after $((SECONDS - t)) s with a restart" || { echo "FAIL  $(cat $TITIP_HOME/how)"; fail=1; }
app; expect "and is there" 6 'has "from-computer"'; shot 31-history
$bin ask $phone '{"what":"list","path":"Pictures/d","sort":"name"}' 2>/dev/null | grep -q a.bin && echo "ok    the phone can be browsed" || { echo "FAIL  browse"; fail=1; }
$bin get $phone Pictures/d/a.bin $TITIP_HOME/in 2>$TITIP_HOME/how && [[ $(md5 -q $TITIP_HOME/in/a.bin) == $($adb shell md5sum /sdcard/Pictures/d/a.bin | cut -c1-32) ]] && echo "ok    a file comes from it" || { echo "FAIL  get: $(cat $TITIP_HOME/how)"; fail=1; }
head -c 2500000 /dev/urandom >$TITIP_HOME/to.bin; $bin send-file $TITIP_HOME/to.bin 2>$TITIP_HOME/how && [[ $(md5 -q $TITIP_HOME/to.bin) == $($adb shell md5sum /sdcard/Download/to.bin | cut -c1-32) ]] && echo "ok    and one goes there" || { echo "FAIL  send: $(cat $TITIP_HOME/how)"; fail=1; }
[[ $($bin ask $phone '{"what":"ring","on":true}' 2>&1) == *'"ringing":true'* ]] && echo "ok    it rings" || { echo "FAIL  ring"; fail=1; }; $bin ask $phone '{"what":"ring","on":false}' >/dev/null 2>&1
$adb shell am force-stop id.titip.app; serve; app; expect "both find each other after a restart" 25 'has "$state" && has "Control "'

internet on; expect "the internet comes back" 75 'has "Connected"'; expect "also for the computer" 30 'grep -qx connected $TITIP_HOME/log'; sleep 3
[[ $(grep -c "just-after\|from-phone" $TITIP_HOME/out) == 2 ]] && echo "ok    and nothing comes twice" || { echo "FAIL  $(cat $TITIP_HOME/out)"; fail=1; }
stop; $adb shell rm -rf /sdcard/Pictures/d /sdcard/Download/to.bin
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
