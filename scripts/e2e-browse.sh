#!/bin/zsh
# Browses an emulator's files with the CLI and with the real Mac window, against the live relay.
# Usage: scripts/e2e-browse.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh

$adb shell pm clear id.titip.app >/dev/null
[[ $TITIP_LAN == on ]] && $adb shell pm grant id.titip.app android.permission.ACCESS_LOCAL_NETWORK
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
device_settings; tap "File access for .*"; expect "allowing asks first" 5 'has "see your files?"'; shot 5-ask
tap Allow; expect "and opens the system permission" 8 'has "all files" || has "All files"'; shot 5-system
$adb shell appops set id.titip.app MANAGE_EXTERNAL_STORAGE allow
$adb shell input keyevent BACK; sleep 1 # from the settings back to Titip
expect "the phone shows that it is on" 8 'has "Can browse this phone"'; shot 5-access-on

says "the storage is listed" '$bin ls $phone' "Pictures/"
says "a folder is listed" '$bin ls $phone Pictures/e2e' "2500000  foto é 1.jpg"
[[ $($bin ls $phone Pictures/e2e) == *hidden* ]] && { echo "FAIL  hidden file listed"; fail=1; }
says "paths cannot leave the storage" '$bin ls $phone ../..' "Not in the phone"
says "a long folder comes in pages" '$bin ls $phone Pictures/e2e/many' "and 500 more"
how() { [[ $(cat $TITIP_HOME/how) == *local\ network* ]] && echo on || echo off; }
route() { [[ $(how) == $TITIP_LAN ]] && echo "ok    $1, local network $TITIP_LAN" || { echo "FAIL  $1: expected $TITIP_LAN: $(cat $TITIP_HOME/how)"; fail=1; }; }
sleep 1; $bin get $phone "Pictures/e2e/foto é 1.jpg" $TITIP_HOME/in 2>$TITIP_HOME/how; route "from the phone"; cmp $f "$TITIP_HOME/in/foto é 1.jpg" && echo "ok    a file is downloaded intact" || fail=1
says "a missing file is explained" '$bin get $phone Pictures/none $TITIP_HOME/in' "does not exist"
$bin send-file $f $phone Pictures/e2e/empty 2>$TITIP_HOME/how && route "to the phone" && $bin send-file $f $phone Pictures/e2e/empty || fail=1
expect "a file is added to the chosen folder" 10 '$adb exec-out "cat /sdcard/Pictures/e2e/empty/new.bin 2>/dev/null" | cmp -s - $f'
expect "a second one keeps the first" 10 '$adb exec-out "cat \"/sdcard/Pictures/e2e/empty/new (2).bin\" 2>/dev/null" | cmp -s - $f'
$bin send-file $f $phone ../../data || fail=1
expect "a bad folder means Downloads" 10 '$adb exec-out "cat /sdcard/Download/new.bin 2>/dev/null" | cmp -s - $f'

# Search, pictures and changes
q() { $bin ask $phone "$1"; }
says "search finds files in inner folders" 'q "{\"what\":\"list\",\"path\":\"Pictures\",\"find\":\"F2499\"}"' 'e2e/many/f2499.txt'
swift - $TITIP_HOME/real.jpg <<'W' 2>/dev/null
import AppKit
let r = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 3000, pixelsHigh: 2000, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
for x in 0..<3000 { for y in 0..<200 { r.setColor(NSColor(red: CGFloat(x)/3000, green: 0.5, blue: 0.2, alpha: 1), atX: x, y: y*10) } }
try! r.representation(using: .jpeg, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[1]))
W
$adb push $TITIP_HOME/real.jpg /sdcard/Pictures/e2e/real.jpg >/dev/null 2>&1
for size in 256 1600; do
  q "{\"what\":\"pictures\",\"size\":$size,\"paths\":[\"Pictures/e2e/real.jpg\",\"Pictures/e2e/foto é 1.jpg\"]}" |
    python3 -c 'import sys,json,base64; p=json.load(sys.stdin)["pictures"]; a,b=p["Pictures/e2e/real.jpg"],p["Pictures/e2e/foto é 1.jpg"]; d=base64.b64decode(a); sys.exit(not(d[:2]==b"\xff\xd8" and b==""))' &&
    echo "ok    a $size px preview, and none for a damaged picture" || { echo "FAIL  preview $size"; fail=1; }
done
c() { q "{\"what\":\"change\",$1}"; }
says "a folder is created" 'c "\"op\":\"folder\",\"to\":\"Pictures/e2e\",\"name\":\"baru\""' '"done":0'
says "but not twice" 'c "\"op\":\"folder\",\"to\":\"Pictures/e2e\",\"name\":\"baru\""' 'already exists'
says "a file is copied" 'c "\"op\":\"copy\",\"to\":\"Pictures/e2e/baru\",\"paths\":[\"Pictures/e2e/real.jpg\"]"' '"done":1'
says "a file is renamed" 'c "\"op\":\"rename\",\"name\":\"kopi.jpg\",\"paths\":[\"Pictures/e2e/baru/real.jpg\"]"' 'kopi.jpg'
says "a long folder is moved" 'c "\"op\":\"move\",\"to\":\"Pictures/e2e/baru\",\"paths\":[\"Pictures/e2e/many\"]"' '"done":1'
[[ $($adb shell 'ls /sdcard/Pictures/e2e/baru/many | wc -l') -eq 1500 ]] && echo "ok    with everything in it" || { echo "FAIL  move"; fail=1; }
sleep 1; $adb shell 'content query --uri content://media/external/images/media --projection _data' | grep -q e2e/baru/kopi.jpg && echo "ok    Gallery sees the new name" || { echo "FAIL  media index"; fail=1; }
says "Android's own folder is refused" 'c "\"op\":\"delete\",\"paths\":[\"Android\"]"' 'managed by Android'
undo=$(c '"op":"delete","paths":["Pictures/e2e/baru"]' | python3 -c 'import sys,json; print(json.load(sys.stdin)["undo"])')
$adb shell '[ -e /sdcard/Pictures/e2e/baru ]' && { echo "FAIL  not deleted"; fail=1; }
says "deleting can be undone" "c '\"op\":\"restore\",\"to\":\"$undo\",\"paths\":[\"Pictures/e2e/baru\"]'" '"done":1'
[[ $($adb shell 'ls /sdcard/Pictures/e2e/baru/many | wc -l') -eq 1500 ]] && echo "ok    and everything is back" || { echo "FAIL  undo"; fail=1; }

# The window: open folders by double click, load the second page, download, and change things.
echo "{\"lan\":$([[ $TITIP_LAN == on ]] && echo true || echo false),\"receive_dir\":\"$TITIP_HOME/win\",\"view\":\"icons\",\"sort\":\"name\"}" > $TITIP_HOME/settings.json
js="let done={};const once=(k,ok,act)=>{if(ok&&!done[k]){done[k]=1;act()}};const Q=(x)=>document.querySelector(x);
const find=(t)=>[...document.querySelectorAll('.entry')].find(e=>e.title===t);const dbl=(e)=>e.dispatchEvent(new MouseEvent('dblclick',{bubbles:true}));
const press=(t)=>[...document.querySelectorAll('#foot button')].find(e=>e.textContent===t);
setInterval(()=>{once('tab',s.status?.kind==='on',()=>Q('[data-tab=browse]').click());
once('p',b.path===''&&find('Pictures')&&!b.busy,()=>dbl(find('Pictures')));
once('e',b.path==='Pictures'&&find('e2e')&&!b.busy,()=>dbl(find('e2e')));
once('pic',find('real.jpg')?.querySelector('img')&&!b.busy,()=>{find('real.jpg').click();press('Rename').click();Q('#foot input').value='seen.jpg';press('Rename').click()});
once('b',find('seen.jpg')&&!b.busy&&find('baru'),()=>dbl(find('baru')));
once('m',b.path.endsWith('baru')&&find('many')&&!b.busy,()=>dbl(find('many')));
once('more',b.path.endsWith('many')&&b.entries.length===1000&&!b.busy,()=>{Q('#entries').scrollTop=1e7;pictures()});
once('last',find('f2499.txt')&&!b.busy,()=>{find('f2499.txt').click();find('f2498.txt').dispatchEvent(new MouseEvent('click',{bubbles:true,metaKey:true}));press('Download').click();
Q('#find').value='f1234';Q('#find').oninput()});
once('del',b.find==='f1234'&&b.entries.length===1&&!b.busy,()=>{find('f1234.txt').click();press('Delete').click();press('Delete').click()})},100)"
TITIP_PASTEBOARD=id.titip.e2e.$$ TITIP_TEST_JS=$js $bin 2>$TITIP_HOME/app.log & app=$!
expect "the window shows a picture and renames it" 25 '$adb shell "[ -e /sdcard/Pictures/e2e/seen.jpg ]"'
expect "it scrolls to the second page and downloads two files" 25 '[[ -f $TITIP_HOME/win/f2499.txt && -f $TITIP_HOME/win/f2498.txt ]]'
expect "it searches and deletes" 15 '! $adb shell "[ -e /sdcard/Pictures/e2e/baru/many/f1234.txt ]"'
(( fail )) && cat $TITIP_HOME/app.log
kill $app; wait $app 2>/dev/null
says "the trash can be emptied" 'c "\"op\":\"empty\""' '"done":0'

tap "File access for .*"; expect "it can be turned off" 5 'has "Cannot see this phone"'
says "and then nothing is shown" '$bin ls $phone' "may not see"
$adb shell cmd connectivity airplane-mode enable; sleep 2
says "a phone that is offline is reported" '$bin ls $phone' "does not answer"
$adb shell cmd connectivity airplane-mode disable
$adb shell "rm -rf /sdcard/Pictures/e2e /sdcard/Download/new.bin"
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
