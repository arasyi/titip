#!/bin/zsh
# Two computers on the same network: files, folders and questions go directly, and still arrive when that is not possible.
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8797}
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
[[ $(A routes) == *Lan ]] && ok "each computer sees the other nearby" || no "route: $(A routes)"
A send-file $tmp/one.bin $b 2>$tmp/how; grep -q "local network" $tmp/how && same $tmp/one.bin $tmp/in/one.bin && ok "a file goes directly" || no "direct file"
grep -q "file (direct)" $tmp/b.out && ok "and the receiver knows it" || no "receiver: $(cat $tmp/b.out)"
A get $b shared/two.bin $tmp/got 2>$tmp/how; grep -q "local network" $tmp/how && same $tmp/shared/two.bin $tmp/got/two.bin && ok "a file that was asked for, too" || no "direct get"
A get-folder $b shared $tmp/got 2>$tmp/how; grep -q "local network" $tmp/how && diff -r $tmp/shared $tmp/got/shared && ok "and a folder" || no "direct folder"
# The computer needs a moment to find the other one, and a question does not wait for that.
A ask $b '{"what":"list","path":"","sort":"name"}' >/dev/null 2>$tmp/how && ok "a question is answered" || no "question"
kill $l; wait $l 2>/dev/null; rm -rf $tmp/in $tmp/got/two.bin; mkdir $tmp/in
listen env TITIP_NO_WAY_OUT=1
A send-file $tmp/one.bin $b 2>$tmp/how; grep -q "local network" $tmp/how && ok "directly also when only the sender gets through" || no "put directly"
expect "and it arrives" 10 'same $tmp/one.bin $tmp/in/one.bin' 
kill $l; wait $l 2>/dev/null; rm -rf $tmp/in; mkdir $tmp/in
listen env TITIP_LAN=off
A send-file $tmp/one.bin $b 2>$tmp/how; ! grep -q "local network" $tmp/how && ok "through the relay when one of them does not want it" || no "relay"
expect "it arrives" 20 'same $tmp/one.bin $tmp/in/one.bin'
[[ $(A routes) == *Relay ]] && ok "and the route says so" || no "route off"
kill $l; wait $l 2>/dev/null
[[ $(ls -A $tmp/in | wc -l) -eq 1 ]] && ok "nothing is there twice" || no "copies: $(ls -A $tmp/in)"
(( fail )) && cat $tmp/b.log $tmp/how
exit $fail
