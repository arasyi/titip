#!/bin/zsh
# What somebody else's device gets and may do. Only the CLI and a local relay. Usage: scripts/e2e-guests.sh [port]
set -u; pid_laptop=; pid_guest=; pid_fourth=
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8797}; tmp=$(mktemp -d); fail=0
(cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay=$!
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'killtree $relay; kill $pid_laptop $pid_guest $pid_fourth ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $tmp' EXIT
for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && break; sleep .5; (( i < 60 )) || { echo "the relay did not start"; exit 1; }; done
as() { local h=$1; shift; TITIP_HOME=$tmp/$h $bin "$@"; }
expect() { for i in {1..$(( $2 * 5 ))}; do eval $3 && { echo "ok    $1"; return; }; sleep .2; done; echo "FAIL  $1"; fail=1; }
no() { local n=$1; shift; "$@" >/dev/null 2>$tmp/err; [[ $? -ne 0 && $(<$tmp/err) == *guest* ]] && echo "ok    $n" || { echo "FAIL  $n: $(<$tmp/err)"; fail=1; }; }
join() { # inviting home, new home, how
  : >$tmp/code; as $1 pair $=3 >$tmp/code 2>/dev/null & local p=$!
  until [[ -s $tmp/code ]]; do sleep .1; done; as $2 join <$tmp/code >/dev/null && wait $p || { echo "FAIL  pairing $2"; exit 1; }; }
id() { as $1 devices | awk '/this device/{print $1}'; }
listen() { mkdir -p $tmp/in-$1; TITIP_HOME=$tmp/$1 $bin listen $tmp/in-$1 >>$tmp/$1.out 2>>$tmp/$1.log & eval pid_$1=$!; expect "$1 is connected" 10 "grep -q connected $tmp/$1.log"; }
has() { grep -qx -- "$2" $tmp/$1.out; }

echo k | as mac init http://127.0.0.1:$port >/dev/null; join mac laptop ""; join mac guest guest
listen laptop; listen guest; sleep 1
as laptop devices | grep -q "guest.*no clipboard" && echo "ok    all devices learn that it is a guest" || { echo "FAIL  roster"; as laptop devices; fail=1; }
echo -n mine | as mac send
expect "my own device gets the clipboard" 5 'has laptop mine'
sleep 1; has guest mine && { echo "FAIL  the guest got it"; fail=1; } || echo "ok    the guest does not"
echo hello > $tmp/a.txt; as mac send-file $tmp/a.txt 2>/dev/null
expect "the guest gets files" 10 '[[ -f $tmp/in-guest/a.txt ]]'
kill $pid_guest; wait $pid_guest 2>/dev/null
echo theirs > $tmp/b.txt; as guest send-file $tmp/b.txt 2>/dev/null
expect "and can send some" 10 '[[ -f $tmp/in-laptop/b.txt ]]'
echo -n "guest text" | as guest send 2>/dev/null; sleep 2; has laptop "guest text" && { echo "FAIL  unwanted text"; fail=1; } || echo "ok    its texts are ignored"
no "a guest cannot invite" as guest pair
no "nor remove" as guest remove $(id mac)
no "nor change whose device another one is" as guest role $(id laptop) guest

kill $pid_laptop; wait $pid_laptop 2>/dev/null
as laptop allow $(id guest) files off; : >$tmp/laptop.log; listen laptop
echo again > $tmp/c.txt; as guest send-file $tmp/c.txt 2>/dev/null; sleep 3
[[ -f $tmp/in-laptop/c.txt ]] && { echo "FAIL  unwanted file"; fail=1; } || echo "ok    a device can refuse its files"
as mac allow $(id guest) clipboard on; : >$tmp/guest.log; listen guest
echo -n shared | as mac send; expect "the clipboard can be allowed for it" 5 'has guest shared'
as mac role $(id guest) mine; sleep 1
echo -n family | as mac send; expect "it can become one of my devices" 5 'has guest family'
kill $pid_guest; wait $pid_guest 2>/dev/null
join guest fourth "" && echo "ok    which can invite"

# Turning the clipboard off for one device holds for all of them. The laptop is turned off by the Mac.
# A device that was offline meanwhile learns it before it sends anything.
as mac allow $(id laptop) clipboard off
echo -n "from late" | as fourth send; sleep 1; has laptop "from late" && { echo "FAIL  a device that was offline still sends to it"; fail=1; } || echo "ok    a device that was offline learns it in time"
listen fourth
expect "another device learns it" 5 'as fourth devices | grep -q "laptop.*no clipboard\|$(id laptop).*no clipboard"'
kill $pid_fourth; wait $pid_fourth 2>/dev/null
echo -n "from fourth" | as fourth send; echo -n "from mac" | as mac send; : >$tmp/guest.log; listen guest
expect "a device that is on still gets texts" 5 'has guest "from mac"'
has laptop "from fourth" || has laptop "from mac" && { echo "FAIL  the laptop got a text"; fail=1; } || echo "ok    no device sends it texts any more"
echo -n "from laptop" | as laptop send 2>/dev/null; kill $pid_laptop; wait $pid_laptop 2>/dev/null
echo -n "from laptop" | as laptop send 2>/dev/null; sleep 1; has guest "from laptop" && { echo "FAIL  it still sends"; fail=1; } || echo "ok    and none takes one from it"
as fourth allow $(id laptop) clipboard on; : >$tmp/laptop.log; listen laptop
echo -n "on again" | as mac send; expect "another device can turn it on again, for all" 5 'has laptop "on again"'
kill $pid_laptop; wait $pid_laptop 2>/dev/null; as laptop allow $(id laptop) clipboard off; : >$tmp/laptop.log; listen laptop
echo -n "after leaving" | as mac send; sleep 1; has laptop "after leaving" && { echo "FAIL  it still gets texts"; fail=1; } || echo "ok    a device can leave the clipboard by itself"
echo -n "only you" | as mac send $(id laptop); expect "but it can be sent one text" 5 'has laptop "only you"'
kill $pid_laptop; wait $pid_laptop 2>/dev/null; : >$tmp/fourth.log; listen fourth; echo -n "from off" | as laptop send $(id fourth); expect "and send one to a chosen device" 5 'has fourth "from off"'
sleep 1; has guest "from off" && { echo "FAIL  others got it"; fail=1; } || echo "ok    which no other device gets"
as mac role $(id laptop) guest; sleep 1; echo -n "pushed" | as laptop send $(id fourth); sleep 1; has fourth pushed && { echo "FAIL  a guest pushed a text"; fail=1; } || echo "ok    somebody else's device cannot do that"
as mac role $(id laptop) mine; as mac allow $(id laptop) clipboard off; : >$tmp/laptop.log; listen laptop; sleep 1
kill $pid_laptop; wait $pid_laptop 2>/dev/null; as laptop allow $(id laptop) clipboard on; : >$tmp/laptop.log; listen laptop
echo -n "back" | as mac send; expect "and come back" 5 'has laptop back'
exit $fail
