#!/bin/zsh
# The list of files in the real window: rows of one height, columns that can be dragged, times and names that fit. Usage: scripts/e2e-columns.sh [port]
set -u; root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8796}; tmp=$(mktemp -d); fail=0; pid=; app=
(cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay=$!
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'killtree $relay; kill $pid $app 2>/dev/null; rm -rf "${tmp:?}"' EXIT
for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && break; sleep .5; (( i < 60 )) || { echo "the relay did not start"; exit 1; }; done
s=$tmp/Shared; mkdir -p $s/Folder $tmp/in $tmp/lap $tmp/mac
for n in "short.txt" "A very long name of a file that tells its version only at the very end of it, which is here v2 final.pdf" "تقرير طويل جدا عن المشروع السنوي للجامعة والنتائج النهائية للتجارب.pdf"; do echo x >"$s/$n"; done
touch -t 202411282258 $s/*.pdf; echo k | TITIP_HOME=$tmp/mac $bin init http://127.0.0.1:$port >/dev/null; TITIP_HOME=$tmp/mac $bin pair >$tmp/code 2>/dev/null & p=$!
until [[ -s $tmp/code ]]; do sleep .1; done; TITIP_HOME=$tmp/lap $bin join <$tmp/code >/dev/null && wait $p || { echo "FAIL  pairing"; exit 1; }
lap=$(TITIP_HOME=$tmp/lap $bin devices | awk '/this device/{print $1}'); TITIP_HOME=$tmp/mac $bin allow $lap browse on; TITIP_HOME=$tmp/mac $bin share $s
TITIP_HOME=$tmp/mac $bin listen $tmp/in >/dev/null 2>$tmp/log & pid=$!
js='let step=0;const say=(n,ok,x)=>ipc.postMessage(`check ${ok?"ok   ":"FAIL "} ${n}${ok?"":": "+x}`),q=(x)=>document.querySelector(x),qa=(x)=>[...document.querySelectorAll(x)];
const rows=()=>qa("#entries .entry").map((x)=>x.offsetHeight).join(),w=(k)=>q(`#cols [data-sort=${k}]`).offsetWidth,old=()=>qa(".when").map((x)=>x.textContent).sort((a,b)=>b.length-a.length)[0],E=()=>qa(".edge");
const fits=()=>qa(".when").every((x)=>x.scrollWidth<=x.offsetWidth),lined=()=>{const a=q("#cols [data-sort=time]").getBoundingClientRect(),c=q("#entries .when").getBoundingClientRect();return Math.abs(a.left-c.left)+Math.abs(a.right-c.right)<1.5};
const drag=(x,by)=>{const o={bubbles:true,pointerId:1,button:0};x.setPointerCapture=()=>{};x.dispatchEvent(new PointerEvent("pointerdown",{...o,clientX:500}));x.dispatchEvent(new PointerEvent("pointermove",{...o,clientX:500+by}));x.dispatchEvent(new PointerEvent("lostpointercapture",o))};
new MutationObserver(()=>{if(!step&&s.status.kind==="on"&&s.others[0]?.route){step=1;b.view="list";tab="browse";draw();go(s.others[0].id,"Shared")}
if(step===1&&qa("#entries .entry").length===4){step=2;setTimeout(()=>{const full=old(),start=w("time");
say("all rows have one height",rows()==="36,36,36,36",rows());say("the longest time is there in full",full.length>14&&fits(),full);say("the columns are below their titles",lined(),"");
const long=qa(".name").find((x)=>x.textContent.startsWith("A very"));say("a long name keeps its end",long.lastChild.textContent.endsWith("final.pdf")&&long.lastChild.getBoundingClientRect().right<=long.getBoundingClientRect().right+1,long.textContent);
say("Arabic is not split",qa(".name").find((x)=>x.textContent.startsWith("\u062a")).children.length===1,"");
drag(E()[1],60);say("a dragged column is narrower",w("time")===start-60,start+" "+w("time"));say("and its times are shorter, but fit",old().length<full.length&&fits(),old());
drag(E()[1],400);say("it has a smallest width",w("time")>=56&&rows()==="36,36,36,36",w("time")+" "+rows());
drag(E()[1],-900);say("and leaves room for the name",q("#entries .name").offsetWidth>=150&&w("size")===84,q("#entries .name").offsetWidth+" "+w("size"));
E()[1].dispatchEvent(new MouseEvent("dblclick"));say("a double click resets it",w("time")===start&&old()===full,w("time"));
drag(E()[0],-40);say("the size can be wider",w("size")===124&&lined(),w("size"));const box=q("#crumbs"),seen=()=>[...box.children].filter((x)=>x.getClientRects().length).map((x)=>x.textContent||">").join("");b.path="Shared/Work/University/Semester 1";drawEntries();say("a path that fits is there in full",seen()==="All files>Shared>Work>University>Semester 1",seen());
box.style.maxWidth="240px";fold();const short=seen();q(".crumbs .more").click();const menu=qa("#ctx button").map((x)=>x.textContent).join();say("a longer one folds into a menu",short==="…>University>Semester 1"&&menu==="All files,Shared,Work",short+" | "+menu);
say("dragging does not sort",q("#sort").value==="time",q("#sort").value)},300)}}).observe(document.body,{subtree:true,childList:true,attributes:true})'
TITIP_HOME=$tmp/lap TITIP_PASTEBOARD=id.titip.e2e.$$ TITIP_NOTES=$tmp/notes TITIP_TEST_JS=$js $bin 2>$tmp/app.log & app=$!
for i in {1..30}; do grep -q "does not sort" $tmp/app.log && break; sleep 1; done; sleep 1
grep -oE "check (ok   |FAIL ).*" $tmp/app.log | cut -c7-; (( $(grep -c "check ok" $tmp/app.log) == 14 )) || { fail=1; echo "FAIL  not all were done"; grep -v check $tmp/app.log | cut -c1-300 | tail -5; }
grep -A3 '"columns"' $tmp/lap/settings.json | tr -d ' \n' | grep -q '"columns":\[124,0' && echo "ok    the widths are remembered" || { echo "FAIL  settings: $(<$tmp/lap/settings.json)"; fail=1; }
exit $fail
