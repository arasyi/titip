#!/bin/zsh
# Downloads folders and large files from a computer to the phone. Usage: scripts/e2e-fetch.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb shell pm clear id.titip.app >/dev/null
[[ $TITIP_LAN == on ]] && $adb shell pm grant id.titip.app android.permission.ACCESS_LOCAL_NETWORK
$adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
$adb shell "rm -rf /sdcard/Download/Trip* /sdcard/Download/large*"
shared=$(mktemp -d); s=$shared/Shared; trap 'kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $TITIP_HOME $shared' EXIT
mkdir -p $s/Trip/many $s/Trip/sub/deep $s/Trip/empty "$s/Trip/é & (1)"
long=${(l:150::x:):-}; for i in {1..1300}; do echo "file $i" > "$s/Trip/many/$long $i.txt"; done
head -c 3500000 /dev/urandom > $s/Trip/sub/deep/big.bin; head -c 2000000 /dev/urandom > "$s/Trip/é & (1)/exact.jpg"; : > $s/Trip/nil; touch -t 202001020304 $s/Trip/nil; echo x > $s/Trip/.hidden
head -c ${TITIP_LARGE:-110000000} /dev/urandom > $s/large.bin; dd if=/dev/urandom of=$s/slow.bin bs=1m count=400 2>/dev/null
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!
until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
phone=$($bin devices | awk '!/this device/{print $1}'); $bin share $s; $bin allow $phone browse on
$bin listen $TITIP_HOME/in >$TITIP_HOME/out 2>$TITIP_HOME/log & l=$!
for i in {1..30}; do grep -q connected $TITIP_HOME/log && break; sleep .3; done
hold() { local b=$(ui | tr '>' '\n' | grep -E "text=\"$1\"" | head -1 | grep -oE '\[[0-9]+,[0-9]+\]' | tr -d '[]' | tr ',\n' '  '); local -a c=(${=b}); (( $#c == 4 )) || { echo "      no element: $1"; return 1; }
  $adb shell input swipe $(( (c[1]+c[3])/2 )) $(( (c[2]+c[4])/2 )) $(( (c[1]+c[3])/2 )) $(( (c[2]+c[4])/2 )) 900; sleep 1; }
sum() { $adb shell "sha256sum /sdcard/Download/$1 2>/dev/null" | cut -c1-64; }

tap "Browse .*"; expect "the computer shows its folder" 12 'has "text=\"Shared\""'; tap Shared; expect "with what is in it" 10 'has "text=\"Trip\""'
hold Trip; t=$SECONDS; tap Download; shot 9-note
expect "a folder arrives" 150 '$adb shell "[ -d /sdcard/Download/Trip ]"'; echo "      $((SECONDS-t)) s for 1303 files"
mkdir $TITIP_HOME/got; $adb exec-out "tar -C /sdcard/Download -cf - Trip" 2>/dev/null | tar -C $TITIP_HOME/got -xf -
d=$(diff -r $s/Trip $TITIP_HOME/got/Trip 2>&1); [[ $d == *".hidden"* && $(wc -l <<<$d) -eq 1 ]] && echo "ok    complete, with empty folders, and without what is hidden" || { echo "FAIL  ${d:0:400}"; fail=1; }
[[ $($adb shell stat -c %Y /sdcard/Download/Trip/nil) -eq $(stat -f %m $s/Trip/nil) ]] && echo "ok    with its times" || { echo "FAIL  times"; fail=1; }
expect "its pictures are in Gallery" 15 '$adb shell content query --uri content://media/external/images/media --projection _display_name | grep -q exact.jpg'
hold large.bin; tap Download; expect "a large file arrives in parts" 90 '[[ $(sum large.bin) == $(shasum -a 256 $s/large.bin | cut -c1-64) ]]'
hold slow.bin; tap Download; $adb shell input keyevent BACK; sleep 1; $adb shell input keyevent BACK; sleep 1
$adb shell input swipe 540 1900 540 600 300; sleep 1
expect "home shows the progress" 15 'has "text=\"Cancel\""'; shot 9-progress; tap Cancel; expect "it can be cancelled" 5 'has "text=\"Cancelled\""'; sleep 3
[[ -z $($adb shell "ls -A /sdcard/Download | grep -E 'titip|slow'") ]] && echo "ok    and leaves nothing behind" || { echo "FAIL  left: $($adb shell ls -A /sdcard/Download)"; fail=1; }
shot 9-done; how=$(ui | grep -o 'In Downloads[^"]*' | head -1); echo "      $how"
[[ $how == *"local network"* ]] && [[ $TITIP_LAN == on ]] || [[ $how == *Cloudflare* && $TITIP_LAN != on ]] && echo "ok    local network $TITIP_LAN" || { echo "FAIL  route"; fail=1; }
b=$(ui | tr '>' '\n' | grep -n 'text="Trip"\|text="Open"' | grep -A1 Trip | tail -1 | grep -oE '\[[0-9]+,[0-9]+\]' | tr -d '[]' | tr ',\n' '  '); c=(${=b}); $adb shell input tap $(( (c[1]+c[3])/2 )) $(( (c[2]+c[4])/2 ))
expect "a downloaded folder opens in the app for files" 12 '$adb shell dumpsys activity activities | grep -m1 topResumedActivity | grep -qi documentsui && has "sub"'; shot 9-open
$adb shell "rm -rf /sdcard/Download/Trip* /sdcard/Download/large*"
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
