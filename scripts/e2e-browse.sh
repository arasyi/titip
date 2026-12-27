#!/bin/zsh
# Browses an emulator's files with the CLI and with the real Mac window, against the live relay.
# Usage: scripts/e2e-browse.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh

$adb shell pm clear id.titip.app >/dev/null
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$adb shell appops set id.titip.app MANAGE_EXTERNAL_STORAGE default
$adb shell "rm -rf /sdcard/Pictures/e2e /sdcard/Download/new*.bin; mkdir -p /sdcard/Pictures/e2e/many /sdcard/Pictures/e2e/empty; cd /sdcard/Pictures/e2e; echo x > .hidden; i=1000; while [ \$i -lt 2500 ]; do : > many/f\$i.txt; i=\$((i+1)); done"
f=$TITIP_HOME/new.bin; head -c 2500000 /dev/urandom >$f
$adb push $f "/sdcard/Pictures/e2e/foto é 1.jpg" >/dev/null 2>&1
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!
until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}')
says() { local o; o=$(eval $2 2>&1); [[ $o == *$3* ]] && echo "ok    $1" || { echo "FAIL  $1: $o"; fail=1; }; }

says "nothing is shown before it is allowed" '$bin ls $phone' "may not see"
says "and no file is sent" '$bin get $phone "Pictures/e2e/foto é 1.jpg" $TITIP_HOME/in' "may not see"
shot 5-access-off
tap "File access for .*"; expect "allowing asks first" 5 'has "see your files?"'; shot 5-ask
tap Allow; expect "and opens the system permission" 8 'has "all files" || has "All files"'; shot 5-system
$adb shell appops set id.titip.app MANAGE_EXTERNAL_STORAGE allow
$adb shell input keyevent BACK; sleep 1 # from the settings back to Titip
expect "the phone shows that it is on" 8 'has "Can browse this phone"'; shot 5-access-on

says "the storage is listed" '$bin ls $phone' "Pictures/"
says "a folder is listed" '$bin ls $phone Pictures/e2e' "2500000  foto é 1.jpg"
[[ $($bin ls $phone Pictures/e2e) == *hidden* ]] && { echo "FAIL  hidden file listed"; fail=1; }
says "paths cannot leave the storage" '$bin ls $phone ../..' "Not in the phone"
says "a long folder comes in pages" '$bin ls $phone Pictures/e2e/many' "and 500 more"
$bin get $phone "Pictures/e2e/foto é 1.jpg" $TITIP_HOME/in; cmp $f "$TITIP_HOME/in/foto é 1.jpg" && echo "ok    a file is downloaded intact" || fail=1
says "a missing file is explained" '$bin get $phone Pictures/none $TITIP_HOME/in' "does not exist"
$bin send-file $f $phone Pictures/e2e/empty && $bin send-file $f $phone Pictures/e2e/empty || fail=1
expect "a file is added to the chosen folder" 10 '$adb exec-out "cat /sdcard/Pictures/e2e/empty/new.bin 2>/dev/null" | cmp -s - $f'
expect "a second one keeps the first" 10 '$adb exec-out "cat \"/sdcard/Pictures/e2e/empty/new (2).bin\" 2>/dev/null" | cmp -s - $f'
$bin send-file $f $phone ../../data || fail=1
expect "a bad folder means Downloads" 10 '$adb exec-out "cat /sdcard/Download/new.bin 2>/dev/null" | cmp -s - $f'

# The window: open a folder by clicking, load the second page, and download its last file.
echo "{\"receive_dir\":\"$TITIP_HOME/win\"}" > $TITIP_HOME/settings.json
js="let done={};const once=(k,ok,act)=>{if(ok&&!done[k]){done[k]=1;act()}};
const find=(t)=>[...document.querySelectorAll('.entry')].find(e=>e.textContent.startsWith(t));
setInterval(()=>{once('tab',s.status?.kind==='on',()=>{document.querySelector('#sort').value='name';document.querySelector('[data-tab=browse]').click()});
for(const d of ['Pictures','e2e','many','Show more'])once(d,find(d)&&!b.busy,()=>find(d).click());
once('last',find('f2499.txt'),()=>{find('f2499.txt').click();find('f2498.txt').click();document.querySelector('#get').click()})},100)"
TITIP_PASTEBOARD=id.titip.e2e.$$ TITIP_TEST_JS=$js $bin 2>$TITIP_HOME/app.log & app=$!
expect "the window browses and downloads two files" 25 '[[ -f $TITIP_HOME/win/f2499.txt && -f $TITIP_HOME/win/f2498.txt ]]'
(( fail )) && cat $TITIP_HOME/app.log
kill $app; wait $app 2>/dev/null

tap "File access for .*"; expect "it can be turned off" 5 'has "Cannot see this phone"'
says "and then nothing is shown" '$bin ls $phone' "may not see"
$adb shell cmd connectivity airplane-mode enable; sleep 2
says "a phone that is offline is reported" '$bin ls $phone' "does not answer"
$adb shell cmd connectivity airplane-mode disable
$adb shell "rm -rf /sdcard/Pictures/e2e /sdcard/Download/new.bin"
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
