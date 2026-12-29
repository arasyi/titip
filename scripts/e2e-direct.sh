#!/bin/zsh
# Blocks the way to the computer in the middle of direct transfers. They must arrive through the relay.
# Usage: scripts/e2e-direct.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb root >/dev/null; $adb wait-for-device; sleep 2
# Private addresses only: the relay stays reachable.
nets=(10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10)
rule() { for n in $nets; do $adb shell iptables -w $1 OUTPUT -p tcp -d $n --syn -j DROP; $adb shell iptables -w $1 OUTPUT -p tcp -d $n -m length --length 100: -j DROP; done 2>/dev/null; }
rule -D; trap 'rule -D; kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $TITIP_HOME' EXIT

$adb shell pm clear id.titip.app >/dev/null
$adb shell pm grant id.titip.app android.permission.ACCESS_LOCAL_NETWORK
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$adb shell appops set id.titip.app MANAGE_EXTERNAL_STORAGE allow
$adb shell "rm -rf /sdcard/Pictures/d; mkdir /sdcard/Pictures/d; head -c 50000000 /dev/urandom > /sdcard/Pictures/d/from.bin"
head -c 50000000 /dev/urandom > $TITIP_HOME/to.bin; mkdir $TITIP_HOME/in
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!
until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}')
allow_files
sum() { shasum -a 256 | cut -c1-64; }

# $1: name, $2...: the transfer. Blocked once it has begun, so that it stops halfway.
broken() {
  local name=$1 s=$SECONDS; shift; $adb logcat -c
  "$@" > $TITIP_HOME/out 2> $TITIP_HOME/how & local t=$!
  if [[ $1 == $bin && $2 == get ]]; then # until some of it has come
    for i in {1..150}; do (( $(find $TITIP_HOME/incoming -type f 2>/dev/null | wc -l) > 5 )) && break; sleep .1; done
  else sleep 3; fi
  rule -I; wait $t && echo "ok    $name finishes without the local network ($((SECONDS-s)) s)" || { echo "FAIL  $name"; cat $TITIP_HOME/how; fail=1; }
  grep -q "local network" $TITIP_HOME/how && { echo "FAIL  $name was not interrupted"; fail=1; }
  $adb logcat -d -s Titip | grep -q "not possible directly" && echo "ok    $name was interrupted halfway" || { echo "FAIL  $name: not halfway"; fail=1; }
  rule -D; }
# The first time, the phone does not know the addresses of the computer yet.
$bin ask $phone '{"what":"list","path":"Pictures/d","sort":"name"}' >/dev/null 2>&1; sleep 3
broken "from the phone" $bin get $phone Pictures/d/from.bin $TITIP_HOME/in
[[ $(sum < $TITIP_HOME/in/from.bin) == $($adb exec-out cat /sdcard/Pictures/d/from.bin | sum) ]] && echo "ok    it is intact" || { echo "FAIL  from.bin"; fail=1; }
sleep 11 # the phone tries the direct way again after 10 seconds
broken "to the phone" $bin send-file $TITIP_HOME/to.bin $phone Pictures/d
expect "it is intact on the phone" 60 '[[ $($adb exec-out cat /sdcard/Pictures/d/to.bin 2>/dev/null | sum) == $(sum < $TITIP_HOME/to.bin) ]]'
sleep 2; [[ $($adb shell ls -A /sdcard/Pictures/d | wc -l) -eq 2 ]] && echo "ok    and there only once" || { echo "FAIL  copies:"; $adb shell ls -A /sdcard/Pictures/d; fail=1; }
$adb shell rm -r /sdcard/Pictures/d
exit $fail
