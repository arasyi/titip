#!/bin/zsh
# Pictures on the clipboard, and its history: the real app on a private pasteboard, and a second computer.
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8799}
tmp=$(mktemp -d); fail=0; pb=titip-clips-$$
relay() { (cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay_pid=$!; }
up() { for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && return; kill -0 $relay_pid 2>/dev/null || relay; sleep .5; done; echo "relay did not start"; exit 1; }
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in ${${(v)jobstates##*:*:}%%=*} $relay_pid; do killtree $p; done; rm -rf $tmp' EXIT
relay; up
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
expect() { for i in {1..$(( $2 * 5 ))}; do eval $3 && { ok "$1"; return; }; sleep .2; done; no "$1"; }
never() { sleep $2; eval $3 && no "$1" || ok "$1"; }
pbjs() { osascript -l JavaScript -e "ObjC.import('AppKit'); const p=\$.NSPasteboard.pasteboardWithName('$pb'); const data=(f)=>\$.NSData.dataWithContentsOfFile(f); $1"; }
copy() { pbjs "p.clearContents; $1 ''" >/dev/null; }
text() { copy "p.setStringForType('$1',\$.NSPasteboardTypeString);"; }
A=$tmp/a B=$tmp/b; mkdir -p $A $B
# Pictures with random contents, so that each is another one.
python3 - $tmp <<'P'
import sys,os,zlib,struct
def png(p,w,h):
    raw=b"".join(b"\0"+os.urandom(w*3) for _ in range(h)); c=lambda t,d: struct.pack(">I",len(d))+t+d+struct.pack(">I",zlib.crc32(t+d))
    open(p,"wb").write(b"\x89PNG\r\n\x1a\n"+c(b"IHDR",struct.pack(">IIBBBBB",w,h,8,2,0,0,0))+c(b"IDAT",zlib.compress(raw,1))+c(b"IEND",b""))
for n in "one two three four five six seven".split(): png(f"{sys.argv[1]}/{n}.png",900,700)
P
sips -s format tiff $tmp/two.png --out $tmp/two.tiff >/dev/null; sips -s format jpeg $tmp/five.png --out $tmp/five.jpg >/dev/null
echo -n k | TITIP_HOME=$A $bin init http://127.0.0.1:$port >/dev/null || exit 1
TITIP_HOME=$A $bin pair >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .1; done
TITIP_HOME=$B $bin join <$tmp/code >/dev/null && wait $p && ok paired || no pairing
app() { TITIP_HOME=$A TITIP_PASTEBOARD=$pb TITIP_TEST_JS=${1:-} $bin 2>>$tmp/a.log & app=$!; }
listen() { TITIP_HOME=$B TITIP_LAN=$1 $bin listen $tmp >>$tmp/b.out 2>>$tmp/b.log & l=$!; }
last() { grep '^image: ' $tmp/b.out | tail -1 | cut -c8-; }
images() { grep -c '^image: ' $tmp/b.out; }
size() { sips -g pixelWidth -g pixelHeight $1 2>/dev/null | awk '/pixel/{printf "%s ", $2}'; }
items() { python3 -c 'import json,sys; h=json.load(open(sys.argv[1])); print(" ".join("P" if "image" in i["what"] else i["what"]["text"].replace(" ","_") for i in h))' $A/clips/history.json; }

listen on; app; expect "both connect" 10 'grep -q connected $tmp/b.log && [[ -d $A/clips ]]'; sleep 3
copy "p.setDataForType(data('$tmp/one.png'),\$.NSPasteboardTypePNG);"
expect "a copied picture reaches the other computer" 8 'cmp -s "$(last)" $tmp/one.png'
grep -q "picture over the local network" $tmp/b.log && ok "over the local network" || no "way: $(tail -3 $tmp/b.log)"
copy "p.setDataForType(data('$tmp/two.tiff'),\$.NSPasteboardTypeTIFF); p.setStringForType('https://example.org/x.png',\$.NSPasteboardTypeString);"
expect "one from a browser, too, and as PNG" 8 '[[ $(images) == 2 && $(last) == *.png && $(size "$(last)") == "900 700 " ]]'
copy "p.setDataForType(data('$tmp/three.png'),\$.NSPasteboardTypePNG); p.setStringForType('a table',\$.NSPasteboardTypeString);"
expect "text with a picture of it stays text" 5 'grep -qx "a table" $tmp/b.out'
copy "p.setDataForType(data('$tmp/three.png'),\$.NSPasteboardTypePNG); p.setStringForType('','org.nspasteboard.ConcealedType');"
copy "p.setDataForType(data('$tmp/three.png'),\$.NSPasteboardTypePNG); p.setStringForType('file:///x',\$.NSPasteboardTypeFileURL);"
never "private pictures and the icons of files stay here" 2 '[[ $(images) != 2 ]]'
[[ $(items) == "a_table P P" ]] && ok "the history has the rest" || no "history: $(items)"
kill $l; wait $l 2>/dev/null

listen off; sleep 2
copy "p.setDataForType(data('$tmp/four.png'),\$.NSPasteboardTypePNG);"
expect "without the local network it comes through the relay" 10 'cmp -s "$(last)" $tmp/four.png && tail -5 $tmp/b.log | grep -q "picture through the relay"'
kill $l; wait $l 2>/dev/null
TITIP_HOME=$B $bin send-image $tmp/five.jpg || no "send-image"
png() { pbjs "p.dataForType(\$.NSPasteboardTypePNG).writeToFileAtomically('$tmp/pasted.png',true); ''" >/dev/null 2>&1; [[ $(size $tmp/pasted.png) == "900 700 " ]]; }
expect "a photo from the other computer can be pasted as PNG" 8 'rm -f $tmp/pasted.png; [[ -z $(pbjs "ObjC.unwrap(p.stringForType(\$.NSPasteboardTypeString))||\"\"") ]] && ls $A/clips | grep -q "\.jpg$" && png'
listen off; never "and is not sent back" 3 'cmp -s "$(last)" $tmp/pasted.png'
[[ $(items) == "P P a_table P P" ]] && ok "it is in the history" || no "history: $(items)"
text "newer"; expect "text still works after pictures" 5 'grep -qx newer $tmp/b.out'
expect "it says so" 3 '[[ $(grep "^status: " $tmp/a.log | tail -1) == "status: Clipboard sent" ]]'
expect "but only for a moment" 8 '[[ $(grep "^status: " $tmp/a.log | tail -1) == "status: Connected" ]]'

killtree $relay_pid; sleep 1
copy "p.setDataForType(data('$tmp/six.png'),\$.NSPasteboardTypePNG);"; sleep 1; relay; up
expect "a picture copied offline arrives later" 45 'cmp -s "$(last)" $tmp/six.png'
[[ $(stat -f %Lp $A/clips) == 700 && $(stat -f %Lp $A/clips/history.json) == 600 ]] && ok "the history is private" || no "modes"
kill $app; wait $app 2>/dev/null; n=$(grep -cx "a table" $tmp/b.out)
app "let done={};const once=(k,ok,act)=>{if(ok&&!done[k]){done[k]=1;act()}};
setInterval(()=>{once('tab',s.ready&&s.status.kind==='on',()=>document.querySelector('[data-tab=clips]').click());
const c=[...document.querySelectorAll('#clips .clip')];
once('copy',done.tab&&c.length>3&&document.querySelector('#clips img'),()=>c.find(x=>x.textContent.includes('a table')).querySelector('.end button').click());
once('delete',done.copy&&s.clips[0].text==='a table',()=>{c[1].querySelectorAll('.end button')[1].click();[...document.querySelectorAll('#ctx button')].pop().click()});
once('off',done.delete&&s.clips.length===6,()=>setTimeout(()=>send('history',{on:false}),3000))},100)"
expect "the list survives a restart, and copies again to all" 10 '[[ $(grep -cx "a table" $tmp/b.out) == $((n + 1)) && $(pbjs "ObjC.unwrap(p.stringForType(\$.NSPasteboardTypeString))") == "a table" ]]'
expect "one can be deleted" 5 '[[ $(items) == "a_table newer P P P P" ]]'
expect "turning it off deletes the rest" 10 '[[ $(ls $A/clips) == history.json && -z $(items) ]]'
text "not kept"; expect "and copies still arrive" 5 'grep -qx "not kept" $tmp/b.out'; [[ -z $(items) ]] && ok "but are not kept" || no "kept: $(items)"
kill -0 $app 2>/dev/null || no "the app has ended"
(( fail )) && { echo "--- a"; cat $tmp/a.log; echo "--- b"; tail -20 $tmp/b.log; }
exit $fail
