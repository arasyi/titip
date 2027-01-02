#!/bin/zsh
# Browsing the shared folders of a computer. Only the CLI and a local relay. Usage: scripts/e2e-share.sh [port]
set -u; pid=
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8798}; tmp=$(mktemp -d); fail=0
(cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay=$!
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'killtree $relay; kill $pid 2>/dev/null; rm -rf $tmp' EXIT
for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && break; sleep .5; (( i < 60 )) || { echo "the relay did not start"; exit 1; }; done
as() { local h=$1; shift; TITIP_HOME=$tmp/$h $bin "$@"; }
says() { local o; o=$(eval $2 2>&1); [[ $o == *$3* ]] && echo "ok    $1" || { echo "FAIL  $1: $o"; fail=1; }; }
ok() { eval $2 && echo "ok    $1" || { echo "FAIL  $1"; fail=1; }; }
serve() { [[ -n $pid ]] && { kill $pid; wait $pid 2>/dev/null; }; : >$tmp/log
  TITIP_HOME=$tmp/mac $bin listen $tmp/in >>$tmp/out 2>>$tmp/log & pid=$!
  for i in {1..50}; do grep -q connected $tmp/log && return; sleep .2; done; echo "FAIL  no connection"; fail=1; }

s=$tmp/Shared; mkdir -p $s/sub/deep $s/many $tmp/in; echo secret >$s/.hidden; echo outside >$tmp/outside.txt; ln -s $tmp/outside.txt $s/link.txt
head -c 3000000 /dev/urandom >"$s/foto é.bin"; echo one >$s/sub/one.txt; echo two >$s/sub/deep/two.txt; (cd $s/many; for i in {1000..2199}; do : >f$i.txt; done)
sips -s format jpeg /System/Library/CoreServices/DefaultDesktop.heic --resampleHeightWidthMax 2000 --out $s/pic.jpg >/dev/null 2>&1 || cp $root/assets/*.png $s/pic.png
echo k | as mac init http://127.0.0.1:$port >/dev/null; : >$tmp/code; as mac pair >$tmp/code 2>/dev/null & p=$!
until [[ -s $tmp/code ]]; do sleep .1; done; as lap join <$tmp/code >/dev/null && wait $p || { echo "FAIL  pairing"; exit 1; }
mac=$(as mac devices | awk '/this device/{print $1}'); lap=$(as lap devices | awk '/this device/{print $1}')
q() { as lap ask $mac "$1"; }; c() { q "{\"what\":\"change\",$1}"; }

serve; says "nothing is shown before it is allowed" 'as lap ls $mac' "may not see"
says "and no file is sent" 'as lap get $mac Shared/sub/one.txt $tmp/got' "may not see"
kill $pid; wait $pid 2>/dev/null; pid=; as mac allow $lap browse on; serve; says "a folder must be shared first" 'as lap ls $mac' "shares no folders"
kill $pid; wait $pid 2>/dev/null; pid=; as mac share $s; as mac allow $lap readonly on
says "a folder with settings cannot be shared" 'as mac share $tmp/mac' "settings of your apps"; serve
says "the shared folder is listed" 'as lap ls $mac' "Shared/"
says "and what is in it" 'as lap ls $mac Shared' "3000000  foto é.bin"
ok "without hidden files and links that lead out" '! as lap ls $mac Shared | grep -E "hidden|link"'
for x in Shared/../mac/config.json Shared/link.txt Shared/.hidden ../mac; do ok "$x is refused" "! as lap get $mac '$x' $tmp/got 2>/dev/null"; done
says "a long folder comes in pages" 'as lap ls $mac Shared/many' "and 200 more"
says "search" 'q "{\"what\":\"list\",\"path\":\"\",\"find\":\"TWO\"}"' "Shared/sub/deep/two.txt"
as lap get $mac "Shared/foto é.bin" $tmp/got; ok "a file is downloaded intact" 'cmp "$s/foto é.bin" "$tmp/got/foto é.bin"'
as lap get-folder $mac Shared $tmp/got; ok "a folder, too" 'diff -r -x .hidden -x link.txt $s $tmp/got/Shared'
TITIP_BATCH=1000000 as lap get $mac "Shared/foto é.bin" $tmp/got2; ok "and in parts" 'cmp "$s/foto é.bin" "$tmp/got2/foto é.bin"'
q "{\"what\":\"pictures\",\"size\":256,\"paths\":[\"Shared/$(basename $s/pic.*)\",\"Shared/sub/one.txt\"]}" |
  python3 -c 'import sys,json,base64; p=json.load(sys.stdin)["pictures"]; v=sorted(p.values()); sys.exit(not(v[0]=="" and base64.b64decode(v[1])[:2]==b"\xff\xd8"))' && echo "ok    a preview" || { echo "FAIL  preview"; fail=1; }
says "read-only means no changes" 'c "\"op\":\"delete\",\"paths\":[\"Shared/sub\"]"' "only look"
echo up >$tmp/up.txt; as lap send-file $tmp/up.txt $mac Shared/sub; sleep 1; ok "and no files are added" '[[ ! -e $s/sub/up.txt && -e $tmp/in/up.txt ]]'

kill $pid; wait $pid 2>/dev/null; pid=; as mac allow $lap readonly off; serve
as lap send-file $tmp/up.txt $mac Shared/sub; for i in {1..25}; do [[ -e $s/sub/up.txt ]] && break; sleep .2; done; ok "a file is added to a folder" '[[ -e $s/sub/up.txt ]]'
says "a folder is created" 'c "\"op\":\"folder\",\"to\":\"Shared\",\"name\":\"new\""' '"name":"new"'
says "a file is moved" 'c "\"op\":\"move\",\"to\":\"Shared/new\",\"paths\":[\"Shared/sub/one.txt\"]"' '"done":1'
undo=$(c '"op":"delete","paths":["Shared/new"]' | python3 -c 'import sys,json; print(json.load(sys.stdin)["undo"])'); ok "a folder is deleted" '[[ ! -e $s/new ]]'
says "and comes back" "c '\"op\":\"restore\",\"to\":\"$undo\",\"paths\":[\"Shared/new\"]'" '"done":1'; ok "with everything in it" '[[ $(<$s/new/one.txt) == one ]]'
says "the shared folder itself cannot be deleted" 'c "\"op\":\"delete\",\"paths\":[\"Shared\"]"' "is shared"
kill $pid; wait $pid 2>/dev/null; pid=; TITIP_CLOCK=-300000 serve
says "a clock that is five minutes behind does not matter" 'c "\"op\":\"folder\",\"to\":\"Shared\",\"name\":\"late\""' '"name":"late"'
# One of two folders, for this device alone.
mkdir -p $tmp/Private $tmp/Later; echo needle >$tmp/Private/needle.txt; echo needle >$tmp/Later/needle2.txt
again() { kill $pid; wait $pid 2>/dev/null; pid=; "$@"; serve; }
again as mac share $tmp/Private; says "a second folder is visible, too" 'as lap ls $mac' "Private/"
again as mac folders $lap $s; ok "unless the device may see only the first" '[[ $(as lap ls $mac) != *Private* && $(as lap ls $mac) == *Shared/* ]]'
says "its files cannot be downloaded" 'as lap get $mac Private/needle.txt $tmp/got' "not shared"; ok "and are not there" '[[ ! -e $tmp/got/needle.txt ]]'
ok "nor can the folder" '! as lap get-folder $mac Private $tmp/got && [[ ! -e $tmp/got/Private ]]'
ok "nor found" '[[ $(q "{\"what\":\"list\",\"path\":\"\",\"find\":\"needle\"}") != *needle* ]]'
says "nor changed" 'c "\"op\":\"delete\",\"paths\":[\"Private/needle.txt\"]"' "not shared"
says "nor filled" 'c "\"op\":\"folder\",\"to\":\"Private\",\"name\":\"x\""' "not shared"
says "nor moved to where it can be seen" 'c "\"op\":\"move\",\"to\":\"Shared\",\"paths\":[\"Private/needle.txt\"]"' "not shared"; ok "everything is still there" '[[ -e $tmp/Private/needle.txt && ! -e $tmp/Private/x ]]'
again as mac share $tmp/Later; ok "a folder that is shared later stays hidden" '[[ $(as lap ls $mac) != *Later* ]]'
again as mac folders $lap none; says "none at all is possible" 'as lap ls $mac' "shares no folder with this device"
again as mac folders $lap all; ok "and all again" '[[ $(as lap ls $mac) == *Later* && $(as lap ls $mac) == *Private* ]]'
kill $pid; wait $pid 2>/dev/null; pid=; as mac folders $lap $tmp/Later; as mac unshare $tmp/Later; as mac share $tmp/Later; serve; ok "a folder that is shared again needs a new choice" '[[ $(as lap ls $mac 2>&1) != *Later* ]]'
kill $pid; wait $pid 2>/dev/null; pid=; as mac folders $lap all; as mac unshare $tmp/Later; as mac unshare $tmp/Private
as mac unshare $s; serve; says "sharing can end" 'as lap ls $mac Shared' "shares no folders"
# The window of one computer controls the other one. It presses "louder" at the end if the timer did what it should.
kill $pid; wait $pid 2>/dev/null; pid=; export TITIP_KEYS=$tmp/keys; : >$TITIP_KEYS
js='const nap=(n)=>new Promise((r)=>setTimeout(r,n)),click=(k)=>$(`[data-key=${k}]`).click(),type=(key)=>dispatchEvent(new KeyboardEvent("keydown",{key,cancelable:true}));
(async()=>{while(!s?.others?.[0]?.computer){if(s?.status?.kind==="on")send("check");await nap(500)} [...document.querySelectorAll("#list button")].find((x)=>x.textContent==="Control").click();
while(!c.app&&!c.error)await nap(100); if(c.error){send("rename",{name:"refused "+c.error.includes("may not control")});return}
click("next");click("start");await nap(1500);type("ArrowLeft");click("end");await nap(300);const t=$("#talk").textContent;await nap(1500);const same=t===$("#talk").textContent&&t!=="0:00";
click("resume");await nap(1500);if(same&&t!==$("#talk").textContent&&!$("#control").hidden&&$("#controlSub").textContent.includes("Test is in front"))click("louder")})()'
window() { TITIP_HOME=$tmp/lap TITIP_PASTEBOARD=id.titip.e2e.$$ TITIP_TEST_JS=$js $bin 2>>$tmp/window.log & w=$!; }
serve; window; for i in {1..60}; do as mac devices | grep -q "refused true" && break; sleep .25; done
ok "the window says that it may not control yet" 'as mac devices | grep -q "refused true"'; ok "and nothing is pressed" '[[ ! -s $TITIP_KEYS ]]'
kill $w $pid; wait $w $pid 2>/dev/null; pid=; as mac allow $lap control on; serve; window
for i in {1..80}; do grep -q louder $TITIP_KEYS && break; sleep .25; done; kill $w; wait $w 2>/dev/null
ok "then slides are controlled, and the timer follows the talk" '[[ "$(tr "\n" " " <$TITIP_KEYS)" == "next start previous end resume louder " ]]' || cat $TITIP_KEYS
ok "nothing is left behind" '[[ -z $(ls -A $tmp/mac/outgoing 2>/dev/null) && -z $(ls -A $tmp/got | grep "^\.") ]]'
exit $fail
