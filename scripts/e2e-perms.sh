#!/bin/zsh
# Somebody else's phone, and the settings of a device on the phone. Usage: scripts/e2e-perms.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb shell pm clear id.titip.app >/dev/null
$adb shell "rm -f /sdcard/Download/perm-*"
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair guest > $TITIP_HOME/code 2>/dev/null & p=$!
until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}')
expect "the phone is a guest" 5 '$bin devices | grep -q "(guest), no clipboard"'
back() { $adb shell input keyevent BACK; sleep 1; }
hasnt() { local u=$(ui); [[ $u == *"$1"* && $u != *"$2"* ]]; }
expect "a device is listed" 10 'has "Settings for"'
device_settings; expect "a guest cannot manage devices" 5 'hasnt "What is shared" "Remove " && hasnt "What is shared" "Whose device"'; shot 6-guest
back
file() { echo $1 > $TITIP_HOME/perm-$1.txt; $bin send-file $TITIP_HOME/perm-$1.txt 2>/dev/null; }
there() { $adb shell "[ -e /sdcard/Download/perm-$1.txt ]"; }
file one; expect "it gets files" 15 'there one'
$bin role $phone mine
device_settings; expect "one of my devices can" 8 'has "Whose device" && has "Remove "'; shot 6-mine

is() { ui | tr '>' '\n' | grep "content-desc=\"$1 for " | grep -q "checked=\"$2\""; }
tap "Files for .*"; expect "files can be turned off" 5 'is Files false'
file two; sleep 6; there two && { echo "FAIL  an unwanted file arrived"; fail=1; } || echo "ok    then none arrive"
tap "Files for .*"; file three; expect "and on again" 15 'there three'
tap "Clipboard for .*"; back
expect "turning the clipboard off on the phone reaches the computer" 10 '{ $bin ls $phone; echo x | $bin send; } >/dev/null 2>$TITIP_HOME/off; grep -q "shares the clipboard" $TITIP_HOME/off'
$bin listen > $TITIP_HOME/clips 2>$TITIP_HOME/listen.log & l=$!
expect "the computer listens" 10 'grep -q connected $TITIP_HOME/listen.log'
share() { $adb shell am start -W -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT $1 -n id.titip.app/.$2 >/dev/null; sleep 2; }
send=$($adb shell cmd package query-activities --brief -a android.intent.action.SEND -t text/plain | tr -d '\r ' | grep '^id.titip.app/' | head -1); send=${send#*/.}
share secret $send; sleep 2; [[ -s $TITIP_HOME/clips ]] && { echo "FAIL  text was sent"; fail=1; } || echo "ok    no text is sent while the clipboard is off"; back
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; device_settings; tap "Clipboard for .*"; back
share open $send; expect "and it is sent when it is on" 10 'grep -qx open $TITIP_HOME/clips'
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; tap "This phone's clipboard"; shot 6-self
expect "the phone can leave the clipboard by itself" 5 'has "Off: only what you send"'
share alone $send; expect "a shared text asks for a device" 5 'has "Send to"'; shot 6-choose; back; grep -q alone $TITIP_HOME/clips && { echo "FAIL  it still sends"; fail=1; } || echo "ok    then it sends no text"
share single $send; sleep 1; tap "$(hostname -s | cut -d. -f1).*|$($bin devices | awk -F'  ' '/this device/{sub(/ \(this.*/,"",$2); print $2}')"; expect "and one device can get it" 10 'grep -qx single $TITIP_HOME/clips'
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; tap "This phone's clipboard"
share again $send; expect "and it can come back" 10 'grep -qx again $TITIP_HOME/clips'
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; device_settings; tap "Someone else owns .*"
expect "the phone can make the computer a guest" 10 'has "Cannot add or remove devices"'; shot 6-other
kill $l; wait $l 2>/dev/null
expect "and the computer learns it" 5 '$bin devices | grep -q "this device) (guest)"'
exit $fail
