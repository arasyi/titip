#!/bin/zsh
# Two computers on the same network whose internet goes away: everything between them goes on.
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8805}
tmp=$(mktemp -d); fail=0; export TITIP_LAN=on
relay() { (cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay_pid=$!; }
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in ${${(v)jobstates##*:*:}%%=*} $relay_pid; do killtree $p; done; rm -rf $tmp' EXIT
# wrangler sometimes exits with "address already in use", so start it again.
relay; for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && break; kill -0 $relay_pid 2>/dev/null || relay; sleep .5; done
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
expect() { for i in {1..$(( $2 * 5 ))}; do eval $3 && { ok "$1"; return; }; sleep .2; done; no "$1"; }
A=$tmp/a B=$tmp/b; mkdir -p $A $B $tmp/in $tmp/got $tmp/shared/deep
echo -n k | TITIP_HOME=$A $bin init http://127.0.0.1:$port >/dev/null || exit 1
TITIP_HOME=$A $bin pair >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .1; done
TITIP_HOME=$B $bin join <$tmp/code >/dev/null && wait $p && ok paired || no pairing
b=$(TITIP_HOME=$A $bin devices | awk '!/this device/{print $1}'); a=$(TITIP_HOME=$B $bin devices | awk '!/this device/{print $1}')
head -c 30000000 /dev/urandom >$tmp/one.bin; head -c 5000000 /dev/urandom >$tmp/shared/two.bin; echo deep >$tmp/shared/deep/x.txt
TITIP_HOME=$B $bin share $tmp/shared >/dev/null; TITIP_HOME=$B $bin allow $a browse on >/dev/null
listen() { TITIP_HOME=$B "$@" $bin listen $tmp/in >$tmp/b.out 2>$tmp/b.log & l=$!; expect "the other computer listens" 10 'grep -q connected $tmp/b.log'; sleep 2; }
A() { TITIP_HOME=$A $bin "$@"; }
same() { cmp -s $1 $2; }
listen env
A routes >/dev/null
expect "the others learn where it is" 10 '[[ -s $B/port && -s $A/near.json ]]'
# The question goes directly before this computer is connected to the relay, and the answer may not get lost there.
TITIP_SLOW_RELAY=4000 A get-folder $b shared $tmp/early 2>$tmp/how; diff -r $tmp/shared $tmp/early/shared && ok "a folder comes that is asked for while the relay is not connected yet" || no "early folder: $(cat $tmp/how)"
killtree $relay_pid; wait $relay_pid 2>/dev/null
expect "the relay is gone" 45 'grep -q offline $tmp/b.log'
echo "sent without internet" | A send 2>$tmp/how; expect "a text arrives" 10 'grep -qx "sent without internet" $tmp/b.out'
A ask $b '{"what":"list","path":"","sort":"name"}' 2>$tmp/how | grep -q shared && ok "a question is answered without the relay" || no "offline question"
A get-folder $b shared $tmp/off 2>$tmp/how; diff -r $tmp/shared $tmp/off/shared && ok "a folder comes" || no "offline folder"
rm -f $tmp/in/*; A send-file $tmp/one.bin $b 2>$tmp/how; expect "and a file goes" 10 'same $tmp/one.bin $tmp/in/one.bin'
kill $l; wait $l 2>/dev/null; : >$tmp/b.out; TITIP_HOME=$B $bin listen $tmp/in >>$tmp/b.out 2>$tmp/b.log & l=$!
sleep 1; echo "after a restart" | A send 2>$tmp/how; expect "also after a restart" 15 'grep -qx "after a restart" $tmp/b.out'
relay; expect "the relay comes back" 60 'grep -qx connected $tmp/b.log'
sleep 3; [[ $(grep -c "after a restart" $tmp/b.out) == 1 ]] && ok "and nothing comes twice" || no "$(cat $tmp/b.out)"
kill $l; wait $l 2>/dev/null
[[ $(ls -A $tmp/in | wc -l) -eq 1 ]] && ok "no file is there twice" || no "copies: $(ls -A $tmp/in)"
(( fail )) && cat $tmp/b.log $tmp/how
exit $fail
