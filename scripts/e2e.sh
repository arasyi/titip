#!/bin/zsh
# End-to-end check: local relay, the real menu bar app on a private pasteboard, and a second device.
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8796}
tmp=$(mktemp -d); pb=titip-e2e-$$; pids=(); fail=0
relay() { (cd $root/relay && exec npx wrangler dev --port $port --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay_pid=$!; }
# wrangler can exit with "address already in use" right after an earlier one stopped, so start it again.
up() { for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && return
    kill -0 $relay_pid 2>/dev/null || relay; sleep .5; done; echo "relay did not start"; exit 1; }
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in $pids $relay_pid; do killtree $p; done; rm -rf $tmp' EXIT
pbjs() { osascript -l JavaScript -e "ObjC.import('AppKit'); const p=\$.NSPasteboard.pasteboardWithName('$pb'); $1"; }
copy() { pbjs "p.clearContents; p.setStringForType('$1',\$.NSPasteboardTypeString); ${2:-} ''" >/dev/null; }
paste() { pbjs "ObjC.unwrap(p.stringForType(\$.NSPasteboardTypeString))"; }
expect() { # name, seconds, command
  for i in {1..$(( $2 * 5 ))}; do eval $3 && { echo "ok    $1"; return; }; sleep .2; done
  echo "FAIL  $1"; fail=1; }
got() { grep -qx -- "$1" $tmp/b.out; }

relay; up
export A=$tmp/a B=$tmp/b C=$tmp/c
pair() { # inviting home, new home
  : >$tmp/code   # or join could read the previous code
  TITIP_HOME=$1 $bin pair >$tmp/code 2>/dev/null & local p=$!
  for i in {1..50}; do [[ -s $tmp/code ]] && break; sleep .1; done
  TITIP_HOME=$2 $bin join <$tmp/code >/dev/null && wait $p && echo "ok    paired" || { echo "FAIL  pairing"; fail=1; }; }
echo -n k | TITIP_HOME=$A $bin init http://127.0.0.1:$port >/dev/null
pair $A $B; pair $B $C   # A learns about C from B
TITIP_HOME=$B $bin join <$tmp/code 2>/dev/null && { echo "FAIL  second join"; fail=1; }
TITIP_HOME=$A TITIP_PASTEBOARD=$pb $bin 2>$tmp/a.log & app=$!; pids+=$app
listen_b() { TITIP_HOME=$B $bin listen >>$tmp/b.out 2>>$tmp/b.log & b_pid=$!; pids+=$b_pid; }
listen_b
expect "other device connects" 10 'grep -q connected $tmp/b.log'
sleep 2
copy "from mac"
expect "copy on the Mac reaches the other device" 5 'got "from mac"'
# Apps clear the clipboard first and write the text a moment later; only the first step is signalled.
pbjs "p.clearContents; delay(0.6); p.setStringForType('slow copy',\$.NSPasteboardTypeString); ''" >/dev/null
expect "a slowly written copy is not missed" 5 'got "slow copy"'
echo -n "from phone" | TITIP_HOME=$C $bin send
expect "text from a device that joined through another lands on the Mac clipboard" 5 '[[ $(paste) == "from phone" ]]'
sleep 1
[[ $(grep -c "from phone" $tmp/b.out) == 1 ]] && echo "ok    received text is not sent back" || { echo "FAIL  echo loop"; fail=1; }
copy "secret" "p.setStringForType('','org.nspasteboard.ConcealedType');"
sleep 1.5
copy "after secret"
expect "sync continues after a password" 5 'got "after secret"'
got secret && { echo "FAIL  concealed text was sent"; fail=1; } || echo "ok    concealed text is not sent"
killtree $relay_pid; sleep 2
curl -sf localhost:$port/health >/dev/null && { echo "FAIL  relay is still up"; fail=1; }
copy "copied offline"; sleep 1
relay; up
expect "copy made while the relay was down arrives later" 40 'got "copied offline"'
b_id=$(TITIP_HOME=$B $bin devices | awk '/this device/{print $1}')
TITIP_HOME=$C $bin remove $b_id
expect "a removed device is told so and stops" 5 '! kill -0 $b_pid 2>/dev/null'
TITIP_HOME=$C $bin listen >$tmp/c.out 2>$tmp/c.log & pids+=$!
expect "remaining device connects" 10 'grep -q connected $tmp/c.log'
copy "after removal"
expect "remaining devices still sync" 5 'grep -qx "after removal" $tmp/c.out'
sleep 1
got "after removal" && { echo "FAIL  removed device got text"; fail=1; } || echo "ok    removed device gets nothing"
grep -q $b_id $A/config.json && { echo "FAIL  roster still lists it"; fail=1; } || echo "ok    the other roster dropped it"
kill -0 $app 2>/dev/null && echo "ok    app is still running" || { echo "FAIL  app died"; fail=1; }
[[ $(stat -f %Lp $A/config.json) == 600 ]] && echo "ok    config is private" || { echo "FAIL  config mode"; fail=1; }
(( fail )) && { echo "--- app log"; cat $tmp/a.log; echo "--- device log"; cat $tmp/b.log; }
exit $fail
