#!/bin/zsh
# Downloads folders from an emulator with the CLI and with the real Mac window, against the live relay.
# Usage: scripts/e2e-folder.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
export TITIP_BATCH=1000000 # cuts files of more than 1 MB

$adb shell pm clear id.titip.app >/dev/null
[[ $TITIP_LAN == on ]] && $adb shell pm grant id.titip.app android.permission.ACCESS_LOCAL_NETWORK
$adb shell appops set id.titip.app MANAGE_EXTERNAL_STORAGE allow
src=$TITIP_HOME/src; mkdir -p $src/many $src/sub/deep $src/empty "$src/é & (1)"
long=${(l:200::x:):-}; for i in {1..2100}; do echo "file $i" > "$src/many/$long $i.txt"; done # fills two pages of the list
head -c 3500000 /dev/urandom > $src/sub/deep/big.bin; head -c 2000000 /dev/urandom > "$src/é & (1)/exact.bin"; : > $src/nil
COPYFILE_DISABLE=1 tar -C $src -cf $TITIP_HOME/src.tar . && $adb push $TITIP_HOME/src.tar /data/local/tmp/ >/dev/null 2>&1
$adb shell "rm -rf /sdcard/Pictures/f; mkdir /sdcard/Pictures/f && tar -C /sdcard/Pictures/f -xf /data/local/tmp/src.tar; rm /data/local/tmp/src.tar; echo x > /sdcard/Pictures/f/.hidden; mkdir /sdcard/Pictures/slow; head -c 40000000 /dev/urandom > /sdcard/Pictures/slow/slow.bin"
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!
until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}')
tap "File access for .*"; tap Allow; expect "file access is on" 5 'has "Can browse this phone"'
check() { [[ -z $(eval $2 2>&1) ]] && echo "ok    $1" || { echo "FAIL  $1: $(eval $2 2>&1 | head -5)"; fail=1; }; }

s=$SECONDS; $bin get-folder $phone Pictures/f $TITIP_HOME/in 2>$TITIP_HOME/how || fail=1; echo "      $((SECONDS-s)) s for 2103 files"
[[ $(grep -c "local network" $TITIP_HOME/how) -eq $([[ $TITIP_LAN == on ]] && echo 1 || echo 0) ]] && echo "ok    local network $TITIP_LAN" || { echo "FAIL  route"; cat $TITIP_HOME/how; fail=1; }
check "a folder arrives complete, with empty folders" 'diff -r $src $TITIP_HOME/in/f'
[[ $(stat -f %m $TITIP_HOME/in/f/nil) -eq $($adb shell stat -c %Y /sdcard/Pictures/f/nil) ]] && echo "ok    with its times" || { echo "FAIL  times"; fail=1; }
$bin get-folder $phone Pictures/none $TITIP_HOME/in 2>&1 | grep -q "does not exist" && echo "ok    a missing folder is explained" || { echo "FAIL  missing folder"; fail=1; }
check "nothing unfinished is left" 'ls -A $TITIP_HOME/in | grep "^\."'

# The window sorts by its column headers, and downloads a folder and a large file.
echo "{\"lan\":$([[ $TITIP_LAN == on ]] && echo true || echo false),\"receive_dir\":\"$TITIP_HOME/win\",\"view\":\"list\",\"sort\":\"name\"}" > $TITIP_HOME/settings.json
js="let done={};const once=(k,ok,act)=>{if(ok&&!done[k]){done[k]=1;act()}};const Q=(x)=>document.querySelector(x);
const find=(t)=>[...document.querySelectorAll('.entry')].find(e=>e.title===t);const dbl=(e)=>e.dispatchEvent(new MouseEvent('dblclick',{bubbles:true}));
const press=(t)=>[...document.querySelectorAll('#foot button')].find(e=>e.textContent===t).click();
const at=(p)=>b.path===p&&b.entries.length&&!b.busy;const names=()=>b.entries.map(e=>e.name).join();
setInterval(()=>{once('tab',s.status?.kind==='on',()=>Q('[data-tab=browse]').click());
once('p',at('')&&find('Pictures'),()=>dbl(find('Pictures')));
once('f',at('Pictures')&&find('f'),()=>dbl(find('f')));
once('up',at('Pictures/f')&&names()==='empty,many,sub,é & (1),nil',()=>Q('[data-sort=name]').click());
once('down',at('Pictures/f')&&names()==='é & (1),sub,many,empty,nil'&&Q('[data-sort=name]').ariaSort==='descending',()=>{find('sub').click();press('Download');dbl(find('é & (1)'))});
once('big',at('Pictures/f/é & (1)'),()=>{find('exact.bin').click();press('Download')})},100)"
TITIP_PASTEBOARD=id.titip.e2e.$$ TITIP_TEST_JS=$js $bin 2>$TITIP_HOME/app.log & app=$!
expect "the window sorts by clicking a column, then downloads a folder" 40 'diff -r $src/sub $TITIP_HOME/win/sub >/dev/null 2>&1'
expect "and a large file in parts" 20 'cmp -s "$src/é & (1)/exact.bin" $TITIP_HOME/win/exact.bin'
(( fail )) && cat $TITIP_HOME/app.log
kill $app; wait $app 2>/dev/null

# More than fits in one transfer, or even in two
$adb shell "mkdir /sdcard/Pictures/large; head -c ${LARGE:-60000000} /dev/urandom > /sdcard/Pictures/large/large.bin"
s=$SECONDS; TITIP_BATCH= $bin get-folder $phone Pictures/large $TITIP_HOME/in || fail=1; echo "      $((SECONDS-s)) s for ${LARGE:-60000000} bytes"
[[ $(shasum -a 256 < $TITIP_HOME/in/large/large.bin) == $($adb exec-out cat /sdcard/Pictures/large/large.bin | shasum -a 256) ]] && echo "ok    a large file arrives intact" || { echo "FAIL  large"; fail=1; }
$adb shell rm -r /sdcard/Pictures/large

$bin get-folder $phone Pictures/slow $TITIP_HOME/in 2>$TITIP_HOME/slow.log & g=$!; sleep 6
$adb shell cmd connectivity airplane-mode enable; sleep 5
kill -0 $g 2>/dev/null || { echo "FAIL  finished before the network was cut"; fail=1; }
$adb shell cmd connectivity airplane-mode disable
s=$SECONDS; wait $g || fail=1; echo "      $((SECONDS-s)) s after the network came back"
[[ $(shasum -a 256 < $TITIP_HOME/in/slow/slow.bin) == $($adb exec-out cat /sdcard/Pictures/slow/slow.bin | shasum -a 256) ]] && echo "ok    a download survives losing the network" || { echo "FAIL  slow"; cat $TITIP_HOME/slow.log; fail=1; }
$adb shell "rm -rf /sdcard/Pictures/f /sdcard/Pictures/slow"
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
