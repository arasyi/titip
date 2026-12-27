#!/bin/zsh
# Two phones at once: one can reach the computer directly and the other cannot.
# Needs two running emulators. Usage: scripts/e2e-routes.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
serials=($($adb[1] devices | awk '/^emulator-[0-9]+\tdevice$/{print $1}'))
(( $#serials >= 2 )) || { echo "two emulators are needed"; exit 1; }
use() { adb=($adb[1] -s $serials[$1]); }
ok() { local n=$1; shift; "$@" && echo "ok    $n" || { echo "FAIL  $n"; fail=1; }; }
export TITIP_PASTEBOARD=id.titip.e2e.$$; mkdir $TITIP_HOME/win
$bin init $relay < $root/.relay-key >/dev/null || exit 1
# Private addresses only: the relay stays reachable.
rule() { for n in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10; do $adb shell iptables -w $1 OUTPUT -p tcp -d $n --syn -j DROP; done 2>/dev/null; }
use 2; $adb root >/dev/null; $adb wait-for-device; sleep 2; rule -D
trap 'use 2; rule -D; kill $(jobs -p) 2>/dev/null; rm -rf $TITIP_HOME' EXIT
ids=()
for k in 1 2; do
  use $k; $adb shell pm clear id.titip.app >/dev/null
  $adb shell settings put global device_name Phone$k
  $adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
  $adb shell pm grant id.titip.app android.permission.ACCESS_LOCAL_NETWORK
  (( k == 2 )) && rule -I
  $adb shell appops set id.titip.app MANAGE_EXTERNAL_STORAGE allow
  $adb shell "rm -rf /sdcard/Pictures/r; mkdir -p /sdcard/Pictures/r; echo $k > /sdcard/Pictures/r/only-$k.txt"
  rm -f $TITIP_HOME/code; $bin pair > $TITIP_HOME/code 2>/dev/null & p=$!
  until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
  $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
  enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing $k"; exit 1; }
  ids+=($($bin devices | awk "/Phone$k/{print \$1}"))
  sleep 2 # until the list of devices has arrived
  expect "phone $k is listed" 10 'has "File access"'
  $adb shell input swipe 500 1800 500 600; sleep 1
  local_switch=$(ui | tr '>' '\n' | grep -c 'File access for'); (( local_switch )) || $adb shell input swipe 500 1800 500 600
  # Phone 2 lists phone 1, too; the computer comes first in the group.
  b=($(ui | tr '>' '\n' | grep 'File access for' | head -1 | grep -oE '\[[0-9]+,[0-9]+\]' | tr -d '[]' | tr ',\n' '  '))
  $adb shell input tap $(( (b[1]+b[3])/2 )) $(( (b[2]+b[4])/2 )); sleep 1; tap Allow; $adb shell input swipe 500 600 500 2000
done
[[ $#ids -eq 2 && $ids[1] != $ids[2] ]] || { echo "FAIL  ids $ids"; exit 1; }

$bin routes > $TITIP_HOME/routes 2>&1; cat $TITIP_HOME/routes
ok "phone 1 is on the local network" grep -q "Phone1: Lan" $TITIP_HOME/routes
ok "phone 2 is not" grep -q "Phone2: Relay" $TITIP_HOME/routes

for k in 1 2; do
  $bin ask $ids[$k] '{"what":"list","path":"Pictures/r","sort":"name"}' > $TITIP_HOME/a 2>&1
  ok "phone $k answers for itself" grep -q "only-$k.txt" $TITIP_HOME/a
done

# The real window: it shows both routes, and downloads from each phone.
echo "{\"lan\":true,\"receive_dir\":\"$TITIP_HOME/win\",\"view\":\"list\",\"sort\":\"name\"}" > $TITIP_HOME/settings.json
js="let done={};const once=(k,ok,act)=>{if(ok&&!done[k]){done[k]=1;act()}};const Q=(x)=>document.querySelector(x);
setInterval(()=>send('check'),2000);
const shown=(n,r)=>[...document.querySelectorAll('#list .row')].some(e=>e.textContent.includes(n+r));
const get=(n,r)=>b.path==='Pictures/r'&&!b.busy&&b.entries[0]?.name==='only-'+n+'.txt'&&Q('#on').selectedOptions[0].textContent==='Phone'+n&&Q('#route').textContent===r;
const down=()=>{pick(0);[...document.querySelectorAll('#foot button')].find(e=>e.textContent==='Download').click()};
const choose=(n)=>{const o=[...Q('#on').options].find(o=>o.textContent==='Phone'+n);Q('#on').value=o.value;Q('#on').dispatchEvent(new Event('change'));setTimeout(()=>go(o.value,'Pictures/r'),300)};
setInterval(()=>{once('tab',shown('Phone1','Local network')&&shown('Phone2','Cloudflare'),()=>{Q('[data-tab=browse]').click();choose(2)});
once('two',done.tab&&get(2,'Cloudflare'),()=>{down();setTimeout(()=>choose(1),1500)});
once('one',done.two&&get(1,'Local network'),down)},100)"
TITIP_TEST_JS=$js $bin 2>$TITIP_HOME/app.log & app=$!
expect "the window shows both routes, and phone 2 is browsed through Cloudflare" 40 '[[ $(cat $TITIP_HOME/win/only-2.txt 2>/dev/null) == 2 ]]'
expect "then phone 1 over the local network" 30 '[[ $(cat $TITIP_HOME/win/only-1.txt 2>/dev/null) == 1 ]]'
# The page opens the first phone by itself, then phone 2 and phone 1 are chosen.
way=($(grep '^answer' $TITIP_HOME/app.log | awk '{print $NF}' | uniq))
ok "folder lists take the same way" test "$way" = "network relay network"
use 1; expect "phone 1 shows it, too" 20 'has "Local network"'; shot routes-1
use 2; expect "phone 2 shows Cloudflare" 20 'has "Cloudflare"'; shot routes-2
(( fail )) && cat $TITIP_HOME/app.log
kill $app; wait $app 2>/dev/null
use 1; expect "phone 1 notices when the computer is gone" 30 'has "Not connected"'
use 2; $adb shell am force-stop id.titip.app; $bin routes > $TITIP_HOME/routes 2>&1
ok "a phone that is gone is shown as not connected" grep -q "Phone2: Offline" $TITIP_HOME/routes
ok "and the other one is unaffected" grep -q "Phone1: Lan" $TITIP_HOME/routes
exit $fail
