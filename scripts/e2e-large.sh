#!/bin/zsh
# Files that are too large for the relay go directly between two computers, or not at all. Any file can be stopped.
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8807}; part=${2:-}
tmp=$(mktemp -d); fail=0; export TITIP_LAN=on
if [[ -z $part ]]; then # all of them, side by side
  trap 'kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $tmp' EXIT; trap 'exit 1' TERM INT
  for x in direct put refused; do $0 $port $x >$tmp/$x.txt 2>&1 & pids+=($!); port=$((port + 2)); done
  for p in $pids; do wait $p || fail=1; done; cat $tmp/*.txt; exit $fail
fi
relay() { (cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay_pid=$!; }
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in ${${(v)jobstates##*:*:}%%=*} $relay_pid; do killtree $p; done; rm -rf $tmp' EXIT; trap 'exit 1' TERM INT
# wrangler sometimes exits with "address already in use", so start it again.
relay; for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && break; kill -0 $relay_pid 2>/dev/null || relay; sleep .5; done
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
expect() { for i in {1..$(( $2 * 5 ))}; do eval $3 && { ok "$1"; return; }; sleep .2; done; no "$1"; }
A=$tmp/a B=$tmp/b; mkdir -p $A $B $tmp/in $tmp/got $tmp/shared/deep
echo -n k | TITIP_HOME=$A $bin init http://127.0.0.1:$port >/dev/null || exit 1
TITIP_HOME=$A $bin pair >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .1; done
TITIP_HOME=$B $bin join <$tmp/code >/dev/null && wait $p && ok paired || no pairing
b=$(TITIP_HOME=$A $bin devices | awk '!/this device/{print $1}'); a=$(TITIP_HOME=$B $bin devices | awk '!/this device/{print $1}')
TITIP_HOME=$B $bin share $tmp/shared >/dev/null; TITIP_HOME=$B $bin allow $a browse on >/dev/null
big=$tmp/big.bin; head -c 260000000 /dev/urandom >$big
listen() { TITIP_HOME=$B "$@" $bin listen $tmp/in >$tmp/b.out 2>$tmp/b.log & l=$!; expect "the other computer listens" 10 'grep -q connected $tmp/b.log'; sleep 2; }
stop() { kill $l; wait $l 2>/dev/null; rm -rf $tmp/in; mkdir $tmp/in; }
A() { TITIP_HOME=$A $bin "$@"; }
same() { cmp -s $1 $2; }
left() { [[ -z $(ls -A $B/incoming 2>/dev/null)$(ls -A $tmp/in | grep '^\.') ]]; }
# In its window, the one that is sending stops it. The other one runs with the variables in $@.
cancel() {
head -c 190000000 /dev/urandom >$tmp/shared/mid.bin
TITIP_HOME=$B TITIP_PASTEBOARD=id.titip.e2e.$$ TITIP_TEST_JS='setInterval(()=>{const t=s.transfers.find(t=>!t.incoming&&t.canCancel&&t.done>0);if(t)send("cancel",{id:t.id})},30)' $bin 2>$tmp/b.log & l=$!; sleep 5
TITIP_HOME=$A env "$@" $bin get $b shared/mid.bin $tmp/got >/dev/null 2>$tmp/how && no "it came although it was cancelled" || ok "it can be cancelled"
[[ -z $(ls -A $tmp/got) ]] && ok "and the other one keeps nothing" || no "kept: $(ls -A $tmp/got)"
kill $l; wait $l 2>/dev/null
}
case $part in
direct)
listen env
A send-file $big $b 2>$tmp/how; grep -q "local network" $tmp/how && ok "a large file goes directly" || no "large: $(tail -2 $tmp/how)"
expect "and it is the same" 5 'same $big $tmp/in/big.bin'
stop; listen env
TITIP_HOME=$A $bin send-file $big $b 2>$tmp/how & p=$!; expect "it is on its way" 10 '[[ -n $(find $tmp/in -name ".*" -type f -size +30M) ]]'
kill -STOP $p; sleep 12; [[ ! -e $tmp/in/big.bin && $(ps -o state= -p $p) == T* ]] && ok "and is held up halfway" || no "it was not held up"; kill -CONT $p; wait $p
same $big $tmp/in/big.bin && ok "it goes on after the network was away" || no "pause: $(tail -2 $tmp/how; tail -2 $tmp/b.log)"
stop;;
put)
listen env TITIP_NO_WAY_OUT=1
A send-file $big $b 2>$tmp/how; grep -q "local network" $tmp/how && ok "also when only the sender gets through" || no "put: $(tail -2 $tmp/how)"
expect "and it is the same again" 20 'same $big $tmp/in/big.bin'; expect "and nothing is left behind" 5 left
stop; cancel TITIP_NO_WAY_OUT=1; [[ -z $(ls -A $A/incoming) ]] && ok "also not of what was on its way" || no "left: $(ls -A $A/incoming)"
;;
refused)
TITIP_HOME=$B $bin allow $a files off >/dev/null; listen env TITIP_NO_WAY_OUT=1
A send-file $big $b >/dev/null 2>$tmp/how && no "sent although it is not wanted" || ok "not to a computer that does not want files"; left && ok "which keeps nothing of it" || no "left: $(ls -A $B/incoming)"
stop; TITIP_HOME=$B $bin allow $a files on >/dev/null; listen env TITIP_LAN=off
SECONDS=0; A send-file $big $b >/dev/null 2>$tmp/how && no "it went over the relay" || { grep -q "same network" $tmp/how && (( SECONDS < 25 )) && ok "without the same network it says why" || no "why, after $SECONDS s: $(tail -2 $tmp/how)"; }
stop
cancel
;;
esac
(( fail )) && tail -20 $tmp/b.log $tmp/how
exit $fail
