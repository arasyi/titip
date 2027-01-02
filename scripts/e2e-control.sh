#!/bin/zsh
# Controls a computer from the phone. The keys go to a file, not to the apps of this computer.
# Usage: scripts/e2e-control.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
export TITIP_KEYS=$TITIP_HOME/keys; : >$TITIP_KEYS
$adb shell pm clear id.titip.app >/dev/null
[[ $TITIP_LAN == on ]] && $adb shell pm grant id.titip.app android.permission.ACCESS_LOCAL_NETWORK
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!
until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}'); l=
mkdir $TITIP_HOME/in
serve() { : >$TITIP_HOME/log; $bin listen $TITIP_HOME/in >>$TITIP_HOME/out 2>>$TITIP_HOME/log & l=$!; for i in {1..30}; do grep -q connected $TITIP_HOME/log && return; sleep .3; done; }
stop() { kill $l; wait $l 2>/dev/null; }
pressed() { [[ "$(tr '\n' ' ' <$TITIP_KEYS)" == "$1 " ]]; }
key() { $adb shell input keyevent $1; }

serve; expect "the computer can be controlled" 25 'has "Control "'; shot 8-home
tap "Control .*"; expect "but not before it is allowed" 10 'has "may not control"'; shot 8-refused
tap Next; sleep 2; [[ -s $TITIP_KEYS ]] && { echo "FAIL  a key was pressed"; fail=1; } || echo "ok    and no key is pressed"
stop; $bin allow $phone control on; $bin devices | grep -q "can control" && echo "ok    it can be allowed" || { echo "FAIL  allow"; fail=1; }
serve; expect "the app in front is shown" 15 'has "Test is in front"'
expect "the refusal goes away" 5 '! has "may not control"'; shot 8-slides
tap Next; tap Next; tap Previous; expect "slides change" 5 'pressed "next next previous"'
: >$TITIP_KEYS; tap Start; tap Black; tap End; tap Resume; expect "a talk starts, goes black, ends and resumes" 5 'pressed "start black end resume"'
expect "the timer runs" 5 'has "Pause"'; shot 8-slides
timer() { ui | grep -oE 'text="[0-9]+:[0-9]{2}"' | head -1; }
a=$(timer); sleep 2; b=$(timer); [[ -n $a && $a != $b ]] && echo "ok    and counts" || { echo "FAIL  the timer shows $a, then $b"; fail=1; }
tap End; sleep 1; a=$(timer); sleep 3; b=$(timer); [[ -n $a && $a != 'text="0:00"' && $a == $b ]] && echo "ok    ending the talk stops it at ${a#text=}" || { echo "FAIL  after the end the timer shows $a, then $b"; fail=1; }
tap Resume; sleep 3; b=$(timer); [[ -n $b && $a != $b ]] && echo "ok    and resuming goes on" || { echo "FAIL  after resuming the timer shows $b"; fail=1; }
tap Pause; sleep 1; a=$(timer); shot 8-paused; sleep 2; b=$(timer); [[ -n $a && $a == $b ]] && echo "ok    it can be paused" || { echo "FAIL  paused, the timer shows $a, then $b"; fail=1; }
tap Continue; sleep 3; b=$(timer); [[ -n $b && $a != $b ]] && echo "ok    and continued" || { echo "FAIL  continued, the timer shows $b"; fail=1; }
tap Reset; expect "and reset" 5 'has "Start timer"'
: >$TITIP_KEYS; key VOLUME_DOWN; sleep 1; key VOLUME_UP; expect "the volume buttons change slides" 5 'pressed "next previous"'
tap Media; shot 8-media; : >$TITIP_KEYS; tap "Play or pause"; tap "Next track"; tap "Previous track"; expect "music is controlled" 5 'pressed "play next-track previous-track"'
: >$TITIP_KEYS; tap "Volume up"; tap "Volume down"; tap Mute; expect "and the volume" 5 'pressed "louder quieter mute"'
: >$TITIP_KEYS; key VOLUME_UP; sleep 1; key VOLUME_DOWN; expect "also with the volume buttons" 5 'pressed "louder quieter"'
: >$TITIP_KEYS; $adb shell "input keyevent VOLUME_UP VOLUME_UP VOLUME_UP VOLUME_UP VOLUME_UP VOLUME_UP VOLUME_UP VOLUME_UP"; sleep 3
[[ $(grep -c louder $TITIP_KEYS) == 8 ]] && echo "ok    fast presses all arrive, once" || { echo "FAIL  $(grep -c louder $TITIP_KEYS) of 8 fast presses"; fail=1; }
acts() { [[ "$(tr '\n' ' ' <$TITIP_KEYS)" == "$1"* ]]; }
at() { $adb shell input $*; }
tap Touchpad; expect "the touchpad needs its own permission" 8 'has "Touchpad and keyboard"'; shot 8-touchpad-refused
stop; $bin allow $phone pointer on; serve; expect "which can be given" 12 '! has "Touchpad and keyboard"'; shot 8-touchpad
: >$TITIP_KEYS; at tap 540 1000; expect "a tap clicks" 5 'acts "Click(false, 1, 0) "'
sleep 1; : >$TITIP_KEYS; at swipe 300 700 800 1000 300; expect "a finger moves the pointer" 5 'acts "Move("'
awk -F'[(,)]' '{x+=$2;y+=$3} END{exit !(x>150&&y>80&&x>y)}' $TITIP_KEYS && echo "ok    the right way, in $(grep -c . $TITIP_KEYS) steps" || { echo "FAIL  $(cat $TITIP_KEYS)"; fail=1; }
: >$TITIP_KEYS; $adb shell "input tap 540 1000 & sleep 0.12; input swipe 540 1000 800 1200 300; wait"; expect "a tap and a finger that stays drags" 5 'acts "Click(false, 1, 0) Down Move(" && [[ $(tail -1 $TITIP_KEYS) == Up ]]'
: >$TITIP_KEYS; tap "Right click"; expect "the button works" 5 'acts "Click(true, 1, 0) "'; has "Escape key" && { echo "FAIL  the keys take room"; fail=1; }
tap "Open the keyboard"; sleep 1; : >$TITIP_KEYS; $adb shell input text "ls%s-lx"; typed() { sed -nE 's/^Type\("(.*)"\)$/\1/p' $TITIP_KEYS | tr -d '\n'; }
expect "letters are typed at once" 6 '[[ $(typed) == "ls -lx" ]]'; shot 8-typing
: >$TITIP_KEYS; key DEL; expect "a deleted one, too" 5 'acts "Press(51, 0) "'
: >$TITIP_KEYS; key ENTER; expect "and Enter runs it" 5 'acts "Press(36, 0) "'
: >$TITIP_KEYS; key DEL; expect "also with nothing in the field" 5 'acts "Press(51, 0) "'; $adb shell input text "x"; expect "and it goes on" 5 'acts "Press(51, 0) Type(\"x\") "'
: >$TITIP_KEYS; tap "Ctrl key"; $adb shell input text "cd"; expect "Ctrl goes with the next key only" 5 'acts "Press(8, 262144) Type(\"d\") "'
: >$TITIP_KEYS; tap "Arrow up"; tap "Cmd key"; tap "Cmd key"; $adb shell input text "ab"; expect "and Cmd stays when it is tapped twice" 5 'acts "Press(126, 10485760) Press(0, 1048576) Press(11, 1048576) "'; shot 8-held; tap "Cmd key"
$adb shell input keyevent BACK; expect "closing the keyboard hides the keys" 5 '! has "Escape key" && has "Open the keyboard"'; shot 8-closed; tap Media
direct=$(grep -c 'answered directly' $TITIP_HOME/log); [[ $TITIP_LAN == on && $direct -eq 0 ]] && { echo "FAIL  no key went directly"; fail=1; } || echo "ok    $direct answers went directly, local network $TITIP_LAN"
: >$TITIP_KEYS; stop; tap Mute; expect "a missing computer is noticed" 12 'has "does not answer"'; sleep 8
serve; expect "and it works again" 20 '! has "does not answer"'
[[ -s $TITIP_KEYS ]] && { echo "FAIL  an old key was pressed: $(cat $TITIP_KEYS)"; fail=1; } || echo "ok    without pressing old keys"
$adb shell input keyevent BACK; expect "back leads home" 5 'has "Your devices"'
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
