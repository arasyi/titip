#!/bin/zsh
# Notifications of two phones on one computer, for which two other computers stand in. Usage: scripts/e2e-phones.sh [port] [file for the state of the page]
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8823}; tmp=$(mktemp -d); fail=0
(cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 &
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in ${${(v)jobstates##*:*:}%%=*}; do killtree $p; done; rm -rf $tmp' EXIT
for i in {1..120}; do curl -sf localhost:$port/health >/dev/null && break; sleep .5; done
expect() { for i in {1..$(( $2 * 5 ))}; do eval $3 && { echo "ok    $1"; return; }; sleep .2; done; echo "FAIL  $1"; fail=1; }
t() { local h=$1; shift; TITIP_HOME=$tmp/$h $bin "$@"; }
mkdir $tmp/{pc,one,two}; export TITIP_PASTEBOARD=titip-phones-$$ TITIP_PHONE=1
echo -n k | t pc init http://127.0.0.1:$port >/dev/null || exit 1
for h in one two; do
  rm -f $tmp/code; t pc pair >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .1; done
  t $h join <$tmp/code >/dev/null && wait $p || { echo "FAIL  pairing"; exit 1; }
done
pc=$(t pc devices | awk '/this device/{print $1}'); one=$(t one devices | awk '/this device/{print $1}')
# Once all three are there: chooses the first phone, looks at the list, and dismisses what it shows.
js="addEventListener('error', (e) => ipc.postMessage('error ' + e.message)); let did; new MutationObserver(() => { if (did || s.notes.length < 3) return; did = 1; ipc.postMessage('state ' + JSON.stringify(s)); tab = 'notes'; draw();
  const row = () => [...document.querySelectorAll('#notes .name')].map((x) => x.textContent).sort().join(), b = (id) => [...document.querySelectorAll('#phones button')].find((x) => x.dataset.id === id);
  const all = row(), names = [...document.querySelectorAll('#phones .n')].map((x) => x.textContent).join(); b('$one').click(); ipc.postMessage('rows ' + [all, names, row()].join(' | ')); document.querySelector('#noneLeft').click() }).observe(document.body, { subtree: true, childList: true })"
: >$tmp/shown; TITIP_HOME=$tmp/pc TITIP_NOTES=$tmp/shown TITIP_TEST_JS=$js $bin 2>$tmp/app.log & app=$!; sleep 4
note() { (TITIP_HOME=$tmp/$1 exec $bin note $pc "{\"id\":\"$2\",\"ts\":$(date +%s)000,\"app\":\"Chat\",\"title\":\"$3\",\"text\":\"$4\",\"actions\":[{\"name\":\"Reply\",\"reply\":true},{\"name\":\"Mark as read\"}]}") >>$tmp/$1.out 2>/dev/null & n=$!; }
note one a Ana "Are you there?"; expect "one of the first phone" 10 'grep -q "^show.*Ana" $tmp/shown'; kill $n; wait $n 2>/dev/null
note two c Carl "See you at six"; expect "one of the second" 10 'grep -q "^show.*Carl" $tmp/shown'
two=$n; note one b Budi "The file is ready"; expect "the page shows all, and those of one phone" 12 'grep -qF "rows Ana,Budi,Carl | 3,2,1 | Ana,Budi" $tmp/app.log'
expect "Dismiss All then dismisses those" 10 '[[ $(grep -c "\"do\":\"dismiss\"" $tmp/one.out) == 2 ]]'
sleep 2; grep -q "asked:" $tmp/two.out || grep -q "^remove.*c$" $tmp/shown && { echo "FAIL  the other phone, too"; fail=1; } || echo "ok    and not those of the other phone"
# A phone that stays connected, but does not get the first question for its list. Titip waits 12 seconds for an answer, and then 5.
kill $app $two 2>/dev/null; wait $app $two 2>/dev/null
(TITIP_HOME=$tmp/two TITIP_PHONE=deaf exec $bin note $pc '{"id":"x","ts":1,"app":"Chat","title":"Early","text":""}') >$tmp/deaf.out 2>/dev/null & n=$!; sleep 2
js="new MutationObserver(() => { if (s.notes.some((n) => n.title === 'Lena')) ipc.postMessage('found Lena') }).observe(document.body, { subtree: true, childList: true })"
TITIP_HOME=$tmp/pc TITIP_NOTES=$tmp/shown TITIP_TEST_JS=$js $bin 2>$tmp/app2.log & app=$!
expect "the phone did not get the question" 10 'grep -q "\"do\":\"list\"" $tmp/deaf.out'
expect "so it is asked again" 24 'grep -q "found Lena" $tmp/app2.log'
(( fail )) && cut -c1-300 $tmp/app.log $tmp/app2.log $tmp/deaf.out $tmp/shown $tmp/one.out
[[ -z ${2:-} ]] || sed -n 's/.*: state {/{/p' $tmp/app.log | head -1 > $2
exit $fail
