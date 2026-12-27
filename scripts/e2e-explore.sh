#!/bin/zsh
# Browses a computer's shared folder on the phone. Usage: scripts/e2e-explore.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb shell pm clear id.titip.app >/dev/null
[[ $TITIP_LAN == on ]] && $adb shell pm grant id.titip.app android.permission.ACCESS_LOCAL_NETWORK
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$adb shell "rm -f /sdcard/Download/exp-* /sdcard/Download/pic-*"
shared=$(mktemp -d); s=$shared/Shared; trap 'kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $TITIP_HOME $shared' EXIT; mkdir -p $s/Lectures/old $s/Photos $TITIP_HOME/in
echo hello > $s/Lectures/exp-notes.txt; echo x > $s/Lectures/exp-b.txt; head -c 3000000 /dev/urandom > $s/exp-data.bin; for i in {1..30}; do echo $i > $s/Lectures/old/f$i.txt; done
src=/System/Library/CoreServices/DefaultDesktop.heic
for i in 1 2 3; do sips -s format jpeg --resampleHeightWidthMax $((1000 + i * 300)) $src --out $s/Photos/pic-$i.jpg >/dev/null 2>&1; done
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!
until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}'); l=
serve() { [[ -n $l ]] && { kill $l; wait $l 2>/dev/null; }; : >$TITIP_HOME/log; $bin listen $TITIP_HOME/in >>$TITIP_HOME/out 2>>$TITIP_HOME/log & l=$!; for i in {1..30}; do grep -q connected $TITIP_HOME/log && return; sleep .3; done; }
stop() { kill $l; wait $l 2>/dev/null; l=; }
back() { $adb shell input keyevent BACK; sleep 1; }
hold() { local b=$(ui | tr '>' '\n' | grep -E "text=\"$1\"" | head -1 | grep -oE '\[[0-9]+,[0-9]+\]' | tr -d '[]' | tr ',\n' '  '); local -a c=(${=b}); (( $#c == 4 )) || { echo "      no element: $1"; return 1; }
  $adb shell input swipe $(( (c[1]+c[3])/2 )) $(( (c[2]+c[4])/2 )) $(( (c[1]+c[3])/2 )) $(( (c[2]+c[4])/2 )) 900; sleep 1; }

serve; expect "the computer is listed" 10 'has "Browse "'
tap "Browse .*"; expect "nothing is shown before it is allowed" 10 'has "may not see"'; shot 7-refused
stop; $bin share $s; $bin allow $phone browse on; serve
tap "Try again"; expect "the shared folder is shown" 12 'has "text=\"Shared\""'; shot 7-top
tap Shared; expect "and what is in it" 10 'has Lectures && has Photos && has "exp-data.bin"'; shot 7-list
tap Photos; expect "a folder opens" 10 'has pic-2.jpg'; sleep 2; shot 7-photos
tap "More options"; tap "Show as icons"; sleep 1; expect "icons are shown" 5 'has pic-3.jpg'; shot 7-icons
tap pic-2.jpg; expect "a picture opens" 5 'has "Close preview"'; sleep 3; shot 7-look
tap Download; expect "and is downloaded" 20 '$adb exec-out "cat /sdcard/Download/pic-2.jpg 2>/dev/null" | cmp -s - $s/Photos/pic-2.jpg'
tap "More options"; tap "Show as list"; back; expect "back leads to the folder above" 5 'has "exp-data.bin"'
hold "exp-data.bin"; expect "a file is selected" 5 'has "1 selected"'; shot 7-picked; tap Download
expect "it is downloaded intact" 25 '$adb exec-out "cat /sdcard/Download/exp-data.bin 2>/dev/null" | cmp -s - $s/exp-data.bin'
tap Lectures; expect "another folder opens" 8 'has exp-notes.txt'
hold "exp-notes.txt"; tap "More actions"; tap Rename; $adb shell "input keyevent KEYCODE_MOVE_HOME; input text new-"; sleep 1; shot 7-rename; tap Rename
expect "a file is renamed" 8 'ls $s/Lectures | grep -q "new-"'
hold "exp-b.txt"; tap "More actions"; tap Delete; expect "deleting asks first" 5 'has "for a week"'; tap Delete
expect "and deletes" 8 '[[ ! -e $s/Lectures/exp-b.txt ]]'; shot 7-deleted; tap Undo; expect "undo brings it back" 8 '[[ -e $s/Lectures/exp-b.txt ]]'
expect "the list shows it again" 8 'has exp-b.txt'
hold "exp-b.txt"; tap "More actions"; tap Move; tap old; sleep 1; shot 7-move; tap "Move here"; expect "a file is moved" 8 '[[ -e $s/Lectures/old/exp-b.txt && ! -e $s/Lectures/exp-b.txt ]]'
tap Add; tap "New folder"; tap Create; expect "a folder is made" 8 '[[ -d "$s/Lectures/old/New folder" ]]'
back; back; back; tap Search; $adb shell input text F17; expect "search finds a file" 12 'has f17.txt && has "in Shared/Lectures/old"'; shot 7-search
tap f17.txt; expect "a file is fetched to be opened" 15 '$adb shell "[ -e /sdcard/Download/f17.txt ]"'; sleep 1; $adb shell rm -f /sdcard/Download/f17.txt
direct=$(grep -c 'answered directly' $TITIP_HOME/log); [[ $TITIP_LAN == on && $direct -eq 0 ]] && { echo "FAIL  no answer went directly"; fail=1; } || echo "ok    $direct answers went directly, local network $TITIP_LAN"
stop; $bin allow $phone readonly on; serve; $adb shell am force-stop id.titip.app; $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 3
tap "Browse .*"; tap Shared; expect "read-only shows the files" 10 'has "exp-data.bin"'
u=$(ui); [[ $u == *'"Add"'* ]] && { echo "FAIL  files can be added"; fail=1; } || echo "ok    but nothing can be added"
hold "exp-data.bin"; tap "More actions"; u=$(ui); [[ $u == *"Select all"* && $u != *'"Delete"'* ]] && echo "ok    nor changed" || { echo "FAIL  changes are offered"; fail=1; }
back; back; back; back; expect "back leads home" 5 'has "Your devices"'; shot 7-home
$adb shell "rm -f /sdcard/Download/exp-* /sdcard/Download/pic-*"
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
