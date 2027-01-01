#!/bin/zsh
# The relay gets another address, and all devices of the group follow. Usage: scripts/e2e-move.sh [port]
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8883}; tmp=$(mktemp -d); fail=0
relay() { (cd $root/relay && exec npx wrangler dev --port $1 --inspector-port $(($1 + 1000)) --var RELAY_KEY:k --persist-to $tmp/state$1) >$tmp/relay$1.log 2>&1 & }
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in ${${(v)jobstates##*:*:}%%=*}; do killtree $p; done; rm -rf $tmp' EXIT
relay $port; relay $((port + 1)); for q in $port $((port + 1)); do for i in {1..120}; do curl -sf localhost:$q/health >/dev/null && break; sleep .5; done; done
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
expect() { for i in {1..$(( $2 * 5 ))}; do eval $3 && { ok "$1"; return; }; sleep .2; done; no "$1"; }
t() { local h=$1; shift; TITIP_HOME=$tmp/$h $bin "$@"; }
mkdir $tmp/{a,b,late,guest}; export TITIP_PASTEBOARD=titip-move-$$
# One server with two names. The other server knows nothing about this group.
old=http://127.0.0.1:$port; new=http://localhost:$port; other=http://127.0.0.1:$((port + 1))
echo -n k | t a init $old >/dev/null || exit 1
for h in b late guest; do
  rm -f $tmp/code; t a pair $([[ $h == guest ]] && echo guest) >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .1; done
  t $h join <$tmp/code >/dev/null && wait $p || { echo "FAIL  pairing"; exit 1; }
done
[[ $(t a server) == $old ]] && ok "the first address" || no "the first address"
t a server $other 2>$tmp/err; grep -q "does not know this group" $tmp/err && [[ $(t a server) == $old ]] && ok "another server is refused" || no "another server is refused"
t a server http://127.0.0.1:1 2>$tmp/err; grep -q "cannot be reached" $tmp/err && [[ $(t a server) == $old ]] && ok "and one that is not there" || no "and one that is not there"
t a server http://example.org 2>$tmp/err; grep -q "https" $tmp/err && ok "and one without encryption" || no "and one without encryption"
t guest server $new >/dev/null 2>&1 & g=$!; sleep 3; kill $g 2>/dev/null; [[ $(t guest server) == $old ]] && ok "somebody else's device cannot change it" || no "a guest changed it"
t b listen $tmp >$tmp/b.out 2>/dev/null & b=$!; sleep 2
t a server $new && [[ $(t a server) == $new ]] && ok "the new address is used" || no "the new address is used"
expect "a connected device follows" 10 '[[ $(t b server) == $new ]]'
echo -n "after the move" | t a send; expect "and still gets what is copied" 10 'grep -q "after the move" $tmp/b.out'
[[ $(t late server) == $old ]] && ok "one that is off does not know yet" || no "late"
t late listen $tmp >/dev/null 2>&1 & l=$!; expect "and follows when it is back" 10 '[[ $(t late server) == $new ]]'
t guest listen $tmp >/dev/null 2>&1 & g=$!; expect "so does somebody else's device" 10 '[[ $(t guest server) == $new ]]'
kill $b $l $g 2>/dev/null; wait $b $l $g 2>/dev/null
rm -f $tmp/code; mkdir $tmp/fresh; t a pair >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .1; done
t fresh join <$tmp/code >/dev/null; wait $p; [[ $(t fresh server) == $new ]] && ok "a new device gets the new one" || no "a new device"
exit $fail
