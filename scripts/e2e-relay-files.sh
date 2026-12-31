#!/bin/zsh
# Files through the relay: the receiver begins while the sender still uploads. OLD=<titip> also checks an earlier version.
set -u
zmodload zsh/datetime
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8811}; old=${OLD:-}
tmp=$(mktemp -d); fail=0; export TITIP_LAN=off
relay() { (cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay_pid=$!; }
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in ${${(v)jobstates##*:*:}%%=*} $relay_pid; do killtree $p; done; rm -rf $tmp' EXIT
relay; for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && break; kill -0 $relay_pid 2>/dev/null || relay; sleep .5; done
python3 $root/scripts/slow-line.py $((port + 1)) $port 6 & sleep .5
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
until_() { for i in {1..$(( $1 * 20 ))}; do eval $2 && return; sleep .05; done; return 1; }
A=$tmp/a B=$tmp/b; mkdir -p $A $B $tmp/in
echo -n k | TITIP_HOME=$A $bin init http://127.0.0.1:$((port + 1)) >/dev/null || exit 1
TITIP_HOME=$A $bin pair >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .1; done
TITIP_HOME=$B $bin join <$tmp/code >/dev/null && wait $p && ok paired || no pairing
head -c 30000000 /dev/urandom >$tmp/one.bin; echo small >$tmp/small.txt
listen() { TITIP_HOME=$B $1 listen $tmp/in >$tmp/b.out 2>$tmp/b.log & l=$!; until_ 10 'grep -q connected $tmp/b.log' || no "not connected"; }
quit() { kill $l; wait $l 2>/dev/null; rm -rf $tmp/in; mkdir $tmp/in; }
came() { cmp -s $tmp/one.bin $tmp/in/one.bin; }
try() { # name, sender, receiver
  listen $3; t=$EPOCHREALTIME
  TITIP_HOME=$A $2 send-file $tmp/one.bin 2>$tmp/how || no "$1: $(cat $tmp/how)"; up=$((EPOCHREALTIME - t))
  until_ 30 came && ok "$(printf '%s: up after %.1f s, there after %.1f s' $1 $up $((EPOCHREALTIME - t)))" || no "$1 did not arrive: $(cat $tmp/b.log)"
  took=$((EPOCHREALTIME - t)); }
try "30 MB on a line of 6 MB/s" $bin $bin
(( took < 8 )) && ok "it did not wait for the end of the upload" || no "one after the other"
TITIP_HOME=$A $bin send-file $tmp/small.txt 2>/dev/null; until_ 5 'cmp -s $tmp/small.txt $tmp/in/small.txt' && ok "a small file" || no "small file"
sleep 1; [[ $(ls -A $tmp/in | wc -l) -eq 2 ]] && ok "nothing is there twice" || no "copies: $(ls -A $tmp/in)"
quit
# A receiver that comes later, in the middle of the upload.
TITIP_HOME=$A $bin send-file $tmp/one.bin 2>/dev/null & s=$!; sleep 2; listen $bin
until_ 30 came && ok "to a device that connects during the upload" || no "late receiver: $(cat $tmp/b.log)"; wait $s; quit
# A sender that disappears.
listen $bin; TITIP_HOME=$A $bin send-file $tmp/one.bin 2>/dev/null & s=$!
until_ 5 '[[ -n $(print $tmp/in/.*.titip(NLk+1000)) ]]' && ok "the first parts are there early" || no "no early parts"
kill -9 $s; wait $s 2>/dev/null; sleep 1; came && no "impossible"
[[ $(ls $tmp/in | wc -l) -eq 0 ]] && ok "an unfinished file is not shown" || no "shown: $(ls $tmp/in)"
quit
if [[ -n $old ]]; then
  try "from the new to the old version" $bin $old; quit
  try "from the old to the new version" $old $bin; quit
fi
exit $fail
