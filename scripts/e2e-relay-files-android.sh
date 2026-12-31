#!/bin/zsh
# Files between a phone and a computer through the relay, begun before the upload has ended.
# Usage: scripts/e2e-relay-files-android.sh <local relay URL> [folder for screenshots]. OLD=<titip> also checks an earlier version.
zmodload zsh/datetime
export TITIP_LAN=off
source ${0:A:h}/android-lib.sh
port=${relay##*:}; $adb reverse tcp:$((port + 1)) tcp:$((port + 1)) >/dev/null
python3 $root/scripts/slow-line.py $((port + 1)) $port 6 & sleep .5
$adb shell am force-stop id.titip.app; $adb shell pm clear id.titip.app >/dev/null
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$adb shell appops set id.titip.app MANAGE_EXTERNAL_STORAGE allow
$bin init http://127.0.0.1:$((port + 1)) < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
sleep 2; allow_files
phone=$($bin devices | awk '!/this device/{print $1}')
f=$TITIP_HOME/f30.bin; head -c 30000000 /dev/urandom > $f; sum=$(md5 -q $f); d=/sdcard/Download
there() { [[ $($adb shell md5sum $d/f30.bin 2>/dev/null) == $sum* ]]; }
to_phone() { # name, titip
  $adb shell rm -f $d/f30.bin; t=$EPOCHREALTIME; $2 send-file $f 2>$TITIP_HOME/how || cat $TITIP_HOME/how; up=$((EPOCHREALTIME - t))
  for i in {1..100}; do there && break; sleep .1; done; took=$((EPOCHREALTIME - t))
  there && printf "ok    %s: up after %.1f s, there after %.1f s\n" $1 $up $took || { echo "FAIL  $1"; fail=1; }; }
from_phone() {
  rm -rf $TITIP_HOME/got; mkdir $TITIP_HOME/got; t=$EPOCHREALTIME; $2 get $phone Download/f30.bin $TITIP_HOME/got 2>$TITIP_HOME/how; took=$((EPOCHREALTIME - t))
  cmp -s $f $TITIP_HOME/got/f30.bin && printf "ok    %s: %.1f s\n" $1 $took || { echo "FAIL  $1: $(cat $TITIP_HOME/how)"; fail=1; }; }
early() { (( took < 8.5 )) && echo "ok    without waiting for the end of the upload" || { echo "FAIL  one after the other"; fail=1; }; }
to_phone "to the phone" $bin; early
from_phone "from the phone" $bin; early
if [[ -n ${OLD:-} ]]; then to_phone "from an old version" $OLD; from_phone "to an old version" $OLD; fi
$adb shell "ls -a $d" | grep -q '\.titip$' && { echo "FAIL  unfinished files are left"; fail=1; }
$adb shell rm -f $d/f30.bin
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
