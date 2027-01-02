#!/bin/zsh
# Notifications of the phone on a computer: which ones come, and that answers, buttons and dismissing work there.
# Usage: scripts/e2e-notes.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
export TITIP_PASTEBOARD=id.titip.e2e.$$ TITIP_NOTES=$TITIP_HOME/shown
A=id.titip.app; C=id.titip.chat; L=$A/$A.NoteListener
for p in $C ${C}2; do ${0:A:h}/chat-app/build.sh $TITIP_HOME/$p.apk $p && $adb install -r $TITIP_HOME/$p.apk >/dev/null && $adb shell pm grant $p android.permission.POST_NOTIFICATIONS || exit 1; done
$adb shell am force-stop $A; $adb shell pm clear $A >/dev/null; $adb shell cmd notification disallow_listener $L; sleep 1; $adb logcat -c
for p in POST_NOTIFICATIONS ACCESS_LOCAL_NETWORK; do $adb shell pm grant $A android.permission.$p; done
chat() { $adb shell "am broadcast -f 32 -n $C/.Chat --es act $1 --es text '${2:-}'" >/dev/null; }
chat clear
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n $A/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}')
said() { $adb logcat -d -s TestChat:I | grep -qF -- "$1"; }
$bin listen $TITIP_HOME/in >>$TITIP_HOME/out 2>$TITIP_HOME/log & l=$!; : >$TITIP_HOME/out
# The output is appended to, or emptying the file would leave a gap in it that hides the next line.
note() { grep '^note:' $TITIP_HOME/out | grep -qF -- "$1"; }
chat plain "before"; sleep 2
expect "the phone knows that the computer can show them" 20 'has "Settings for" && { device_settings; has "Show them on this computer" || { $adb shell input keyevent BACK; sleep 2; false; }; }'
$adb shell input keyevent BACK; sleep 1; tap Settings; tap "Choose apps"; expect "apps can be chosen before they have shown anything" 10 'has "All other apps" && has "Apps you have not chosen"'; shot 30-apps; $adb shell am force-stop id.titip.app; $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; expect "the app is open again" 15 'has "Settings for"'; device_settings
tap "Notifications for .*"; expect "it says what that means" 5 'has "anyone who uses that computer"'; shot 31-ask; tap Show; sleep 2
has "$A" && { echo "FAIL  the system settings did not open"; fail=1; } || echo "ok    Android asks whether Titip may read them"; shot 32-settings
$adb shell cmd notification allow_listener $L; $adb shell input keyevent BACK; sleep 2; expect "it is on" 8 'has "can be answered" || { device_settings; false; }'; shot 32-on
note before && { echo "FAIL  an old one came"; fail=1; } || echo "ok    nothing comes before it is allowed"
chat say "Hello <there> & 👋"; expect "a message comes" 10 'note "Hello <there> & 👋"'
note '"title":"Ana"' && note '"app":"Test Chat"' && note '{"name":"Reply","reply":true}' && note '{"name":"Mark as read"}' && echo "ok    with its sender, app and buttons" || { echo "FAIL  $(cat $TITIP_HOME/out)"; fail=1; }
chat say "Second"; expect "the next one is added" 10 'note "👋\nSecond"'
chat silent quiet1; chat ongoing going1; sleep 3; note quiet1 || note going1 && { echo "FAIL  silent or ongoing ones came"; fail=1; } || echo "ok    silent and ongoing ones stay on the phone"
id=$(grep '^note:' $TITIP_HOME/out | grep Ana | tail -1 | grep -oE '"id":"[0-9a-f]+"' | cut -d'"' -f4)
kill $l; wait $l 2>/dev/null
ask() { $bin ask $phone "{\"what\":\"note\",\"id\":\"$id\",$1}" 2>&1; }
[[ $(ask '"do":"act","n":5') == *"has changed"* ]] && echo "ok    a button that is not there does nothing" || { echo "FAIL  wrong button"; fail=1; }
ask '"do":"act","n":0,"name":"Reply","text":"On my way, 5 min 🚗"' >/dev/null; expect "an answer reaches the app" 8 'said "reply: On my way, 5 min 🚗"'
[[ $($adb logcat -d -s TestChat:I | grep -c "reply:") == 1 ]] && echo "ok    once" || { echo "FAIL  $(  $adb logcat -d -s TestChat:I)"; fail=1; }

# The window: it lists them, and has a field for the answer. macOS slows down its timers, so this reacts to changes.
watch() { : >$TITIP_NOTES; TITIP_TEST_JS="let done;new MutationObserver(()=>{if(done)return;const n=s.notes[0];$1}).observe(document.body,{subtree:true,childList:true})" $bin 2>$TITIP_HOME/app.log & app=$!; expect "the window runs" 15 '[[ -s $TITIP_HOME/app.log ]] || sleep 4'; }
watch 'if(n&&n.text==="Third"){if(reply.key!==n.key){tab="notes";[...document.querySelectorAll("#notes button")].find(b=>b.textContent==="Reply")?.click();return}done=1;const i=document.querySelector("#notes input");i.value="From the window";i.dispatchEvent(new Event("input"));document.querySelector("#notes form").requestSubmit()}'
sleep 4; chat say "Third"; expect "only what is not answered yet is shown" 12 'grep -q "^show.*\"text\":\"Third\"" $TITIP_NOTES'
expect "an answer from the window arrives" 12 'said "reply: From the window"'
expect "and the notification goes away here, because it is answered" 10 'grep -q "^remove .*$id" $TITIP_NOTES'
kill $app; wait $app 2>/dev/null
watch 'if(n&&n.text==="Fourth"){done=1;send("note",{key:n.key,act:1})}'
sleep 4; chat say "Fourth"; expect "a button works from the window" 15 'said ": read"'
expect "and it is gone here, too" 10 'grep -q "^remove .*$id" $TITIP_NOTES'; kill $app; wait $app 2>/dev/null
watch 'if(n&&n.title==="Plain"&&n.text==="bye"){done=1;document.querySelector("#notes button.icon").click()}'
sleep 4; chat plain bye; expect "dismissed here means dismissed on the phone" 15 '[[ -s $TITIP_NOTES ]] && ! $adb shell dumpsys notification --noredact | grep -A30 "pkg=$C" | grep -q "(bye)"'; kill $app; wait $app 2>/dev/null

# What came while the computer was off is in the list, and what has gone meanwhile is not. Nothing pops up for it.
chat clear; chat plain "Still here"; chat say "While off"; chat silent quiet2; sleep 2; : >$TITIP_HOME/app.log
watch 'const m=s.notes.filter(n=>n.app==="Test Chat");if(m.length===2){done=1;ipc.postMessage("list "+m.map(n=>n.text+"/"+n.app).sort().join())}'
expect "after a start it asks the phone what it shows" 15 'grep -q "list Still here/Test Chat,While off/Test Chat" $TITIP_HOME/app.log'
grep -q "^restore.* \([2-9]\) of \1$" $TITIP_NOTES && ! grep -q "^show" $TITIP_NOTES && echo "ok    without showing it as new" || { echo "FAIL  $(cat $TITIP_NOTES)"; fail=1; }; kill $app; wait $app 2>/dev/null
chat clear; chat plain "Only this"; sleep 2; watch 'const m=s.notes.filter(n=>n.app==="Test Chat");if(m.length){done=1;ipc.postMessage("list "+m.map(n=>n.text).join());send("note",{key:m[0].key})}'
expect "and not what has gone meanwhile" 15 'grep -q "list Only this:*$" $TITIP_HOME/app.log'
expect "one from the list can be dismissed, too" 10 '! $adb shell dumpsys notification --noredact | grep -A30 "pkg=$C" | grep -q "(Only this)"'; : >$TITIP_NOTES; $adb shell am force-stop $A; chat plain "Phone was off"; sleep 2; $adb shell am start -W -n $A/.MainActivity >/dev/null
expect "after the phone was off, it is asked again" 25 'grep -q "^restore" $TITIP_NOTES'; kill $app; wait $app 2>/dev/null
$bin listen $TITIP_HOME/in >>$TITIP_HOME/out 2>/dev/null & l=$!; sleep 4; chat clear; sleep 1; : >$TITIP_HOME/out
chat say "Fifth"; expect "one more" 10 'note Fifth'; chat clear; expect "dismissed on the phone means gone here" 10 'note "\"gone\":true"'
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; has "Show them on this computer" && { $adb shell input keyevent BACK; sleep 1; }; tap Settings; tap "Choose apps"; sleep 1; has "Test Chat" && echo "ok    the app can be left out" || { echo "FAIL  no list of apps"; fail=1; }; shot 33-apps; tap "Test Chat"; sleep 1
: >$TITIP_HOME/out; chat say "Hidden"; $adb shell "am broadcast -f 32 -n ${C}2/$C.Chat --es act plain --es text Shown" >/dev/null; expect "others still come" 10 'note Shown'; note Hidden && { echo "FAIL  an app that is left out came"; fail=1; } || echo "ok    and then stays on the phone"
$adb shell input swipe 500 700 500 1900 200; sleep 1; tap "Apps you have not chosen"; sleep 1; : >$TITIP_HOME/out; tap "Test Chat"; sleep 1; chat say "Chosen"; $adb shell "am broadcast -f 32 -n ${C}2/$C.Chat --es act plain --es text Unchosen" >/dev/null; expect "with the others off, a chosen app comes" 10 'note Chosen'; sleep 3; note Unchosen && { echo "FAIL  one that was not chosen came"; fail=1; } || echo "ok    and no other"; tap "Apps you have not chosen"; sleep 1
$adb shell cmd notification set_dnd none; sleep 1; chat say "Night"; sleep 4; $adb shell cmd notification set_dnd off; sleep 1; chat say "Morning"; expect "they come when it is off" 10 'note Morning'; grep '^note:' $TITIP_HOME/out | grep Night | grep -qv Morning && { echo "FAIL  do not disturb"; fail=1; } || echo "ok    nothing comes while Do Not Disturb is on"
kill $l; wait $l 2>/dev/null; $bin role $phone guest >/dev/null; $bin listen $TITIP_HOME/in >>$TITIP_HOME/out 2>/dev/null & l=$!; sleep 4; : >$TITIP_HOME/out
chat clear; chat say "Private"; sleep 4; note '' && { echo "FAIL  a guest"; fail=1; } || echo "ok    nothing comes between devices of different people"
kill $l; wait $l 2>/dev/null; $bin role $phone mine >/dev/null; $bin listen $TITIP_HOME/in >>$TITIP_HOME/out 2>/dev/null & l=$!; sleep 4; chat say "Again"; expect "they come again when it is the same person's" 12 'note Again'
$adb logcat -d -b crash | grep -A15 $A && fail=1
exit $fail
