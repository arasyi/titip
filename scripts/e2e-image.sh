#!/bin/zsh
# Pictures and the history on the phone. Usage: scripts/e2e-image.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb shell am force-stop id.titip.app; $adb shell pm clear id.titip.app >/dev/null; sleep 2
for p in POST_NOTIFICATIONS ACCESS_LOCAL_NETWORK; do $adb shell pm grant id.titip.app android.permission.$p; done
python3 - $TITIP_HOME <<'P'
import sys,os,zlib,struct
for n,(r,g,b) in dict(one=(30,140,120),two=(200,90,40),three=(60,80,190)).items():
    w,h=800,600; raw=b"".join(b"\0"+b"".join(bytes(((r+x//8)%256,(g+y//8)%256,b)) for x in range(w)) for y in range(h)); c=lambda t,d: struct.pack(">I",len(d))+t+d+struct.pack(">I",zlib.crc32(t+d))
    open(f"{sys.argv[1]}/{n}.png","wb").write(b"\x89PNG\r\n\x1a\n"+c(b"IHDR",struct.pack(">IIBBBBB",w,h,8,2,0,0,0))+c(b"IDAT",zlib.compress(raw))+c(b"IEND",b""))
P
sips -s format jpeg $TITIP_HOME/two.png --out $TITIP_HOME/two.jpg >/dev/null
$bin init $relay < $root/.relay-key >/dev/null || exit 1
$bin pair > $TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .2; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2
enter "$(cat $TITIP_HOME/code)"; wait $p || { echo "FAIL  pairing"; exit 1; }
start() { $adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 1; }
listen() { TITIP_LAN=$1 $bin listen >> $TITIP_HOME/got 2>> $TITIP_HOME/log & l=$!; sleep 4; }
last() { grep '^image: ' $TITIP_HOME/got | tail -1 | cut -c8-; }
$adb logcat -c
$bin send-image $TITIP_HOME/one.png; echo -n "a text from the computer" | $bin send; $bin send-image $TITIP_HOME/two.jpg
expect "the newest clip is on the home screen" 15 'has "Picture, 800 × 600"'; shot 20-home
listen off
tap "Send clipboard"; expect "a received photo can be sent on" 12 'cmp -s "$(last)" $TITIP_HOME/two.jpg'
tap "Clipboard history"; expect "the history has all three" 8 '[[ $(ui | grep -o "text=\"Picture\"" | wc -l) -eq 2 ]] && has "a text from the computer"'; shot 20-history
$adb shell cmd uimode night yes >/dev/null; sleep 1; shot 20-dark; $adb shell cmd uimode night no >/dev/null; sleep 1
tap "a text from the computer"; sleep 1; $adb shell input keyevent BACK; sleep 1
tap "Send clipboard"; expect "a tap copies a text again" 10 'grep -qx "a text from the computer" $TITIP_HOME/got'
kill $l; wait $l 2>/dev/null; listen on
expect "the phone finds the computer" 30 'has "Local network"'
tap "Clipboard history"; sleep 1; tap More; sleep 1; shot 20-menu
n=$(grep -c . $TITIP_HOME/got); $adb shell input keyevent BACK; sleep 1
# The picture that was sent first is the last one in the list.
$adb shell "input tap 540 $(ui | tr '>' '\n' | grep 'text="Picture"' | tail -1 | grep -oE '\]\[[0-9]+,[0-9]+' | cut -d, -f2)"; sleep 1; $adb shell input keyevent BACK; sleep 1
tap "Send clipboard"; expect "and a picture, directly over the local network" 12 'cmp -s "$(last)" $TITIP_HOME/one.png && grep -q "picture over the local network" $TITIP_HOME/log'
kill $l; wait $l 2>/dev/null; $adb logcat -c
$bin send-image $TITIP_HOME/three.png
expect "from the computer as well" 10 '$adb logcat -d -s Titip | grep -q "picture over the local network"'
$adb shell am force-stop id.titip.app; start; expect "it survives a restart" 10 'has "Picture, 800 × 600"'
tap "Clipboard history"; sleep 1; tap More; sleep 1; tap Delete; expect "one can be deleted" 5 '[[ $(ui | grep -o "text=\"Picture\"" | wc -l) -eq 2 ]]'
tap Clear; sleep 1; shot 20-clear; $adb shell "input tap $(ui | tr '>' '\n' | grep 'text="Clear"' | tail -1 | grep -oE '[0-9]+,[0-9]+' | head -1 | awk -F, '{print $1+20, $2+20}')"
expect "all can be cleared" 5 'has "Nothing here yet"'; shot 20-empty
$adb shell input keyevent BACK; sleep 1; tap Settings; sleep 1; tap "Clipboard history"; expect "it can be turned off" 5 'has "Off: nothing is kept"'; shot 20-settings
$adb shell input keyevent BACK; sleep 1; echo -n "not kept" | $bin send; sleep 3; has "Clipboard history" && { echo "FAIL  still on the home screen"; fail=1; } || echo "ok    and is gone from the home screen"
$adb logcat -d -b crash | grep -A15 id.titip.app && fail=1
exit $fail
