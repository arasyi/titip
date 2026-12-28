#!/bin/zsh
# Finds a phone by letting it ring, and shows its battery. Usage: scripts/e2e-ring.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
export TITIP_PASTEBOARD=id.titip.e2e.$$
$adb shell am force-stop id.titip.app; $adb shell pm clear id.titip.app >/dev/null; sleep 2; $adb logcat -c
for p in POST_NOTIFICATIONS ACCESS_LOCAL_NETWORK; do $adb shell pm grant id.titip.app android.permission.$p; done
$adb shell "dumpsys battery unplug; dumpsys battery set level 64; cmd audio set-ringer-mode SILENT; cmd audio set-enable-hardening enable" >/dev/null
volume() { $adb shell cmd media_session volume --stream 4 --get | grep -oE 'volume is [0-9]+' | grep -oE '[0-9]+'; }
restore() { $adb shell "dumpsys battery reset; cmd audio set-ringer-mode NORMAL" >/dev/null; kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $TITIP_HOME; }
trap restore EXIT
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
before=$(volume)
phone=$($bin devices | awk '!/this device/{print $1}')
ring() { $bin ask $phone "{\"what\":\"ring\",\"on\":$1}" 2>&1; }
sounds() { $adb shell dumpsys audio | grep -E 'AudioPlaybackConfiguration.*USAGE_ALARM' | grep -q 'state:started'; }
ok() { local n=$1; shift; "$@" && echo "ok    $n" || { echo "FAIL  $n"; fail=1; }; }

# As after a restart of the phone: only the service runs, and nobody has opened the app.
$adb root >/dev/null; $adb wait-for-device; sleep 2; $adb shell am force-stop id.titip.app; sleep 2
$adb shell dumpsys deviceidle whitelist +id.titip.app >/dev/null # as after "Stay connected"
$adb shell am broadcast -a android.intent.action.BOOT_COMPLETED -f 32 -n id.titip.app/.StartReceiver >/dev/null; sleep 3
expect "a phone on silent rings when it is asked" 2 '[[ $(ring true) == *"\"ringing\":true"* ]]'
expect "with a sound" 5 sounds
$adb shell dumpsys audio | grep -qE "AudioPlaybackConfiguration.*state:started.*USAGE_ALARM.*mutedState:none" && echo "ok    that Android 17 does not mute" || { echo "FAIL  muted"; fail=1; }
v=$(volume); (( v > before )) && echo "ok    as loud as an alarm can be ($v, before $before)" || { echo "FAIL  volume $v"; fail=1; }
$adb shell cmd statusbar expand-notifications; sleep 2; shot 21-notification; has "Here is your phone" && echo "ok    and says why" || { echo "FAIL  no notification"; fail=1; }
tap Stop; expect "it can be stopped there" 5 '! sounds'
[[ $(volume) == $before ]] && echo "ok    and the volume is as before" || { echo "FAIL  volume $(volume)"; fail=1; }
$adb shell cmd statusbar collapse; ring true >/dev/null; $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; expect "an open app shows it" 8 'has "is looking for it"'; shot 21-dialog
ok "the computer can stop it" eval '[[ $(ring false) == *"\"ringing\":false"* ]]'; expect "and it is quiet" 5 '! sounds && ! has "is looking for it"'

# macOS slows down the timers of a hidden window, so this reacts to changes of the page.
window() { # label of the button to press, and what must be on the page
  TITIP_TEST_JS='let done,asked;new MutationObserver(()=>{const d=s.others[0];if(!d||done)return;if(!asked&&s.status.kind==="on"){asked=1;send("check")}if(opened!==d.id){opened=d.id;return draw()}
const b=[...document.querySelectorAll("#device button")].find(b=>b.textContent==="'$1'"&&!b.disabled);
if(b&&document.body.innerText.includes("'$2'")){done=1;b.click()}}).observe(document.body,{subtree:true,childList:true})' $bin 2>$TITIP_HOME/app.log & app=$!; }
window Ring 64%; expect "the window shows the battery, and lets the phone ring" 25 sounds; kill $app; wait $app 2>/dev/null
window Stop "ringing now"; sounds || { echo "FAIL  it does not ring any more"; fail=1; }; expect "it knows that it rings, and stops it" 25 '! sounds'; kill $app; wait $app 2>/dev/null
(( fail )) && tail -20 $TITIP_HOME/app.log
$bin role $phone guest >/dev/null; sleep 1
ok "the phone of somebody else does not ring" eval '[[ $(ring true) == *"somebody else"* ]]'
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
