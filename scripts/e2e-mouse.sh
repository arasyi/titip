#!/bin/zsh
# The mouse and keyboard of one computer are used on another one. Nothing real is moved or pressed: what would happen is written to files.
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip; port=${1:-8815}
tmp=$(mktemp -d); fail=0; export TITIP_LAN=on
relay() { (cd $root/relay && exec npx wrangler dev --port $port --inspector-port $((port + 1000)) --var RELAY_KEY:k --persist-to $tmp/state) >$tmp/relay.log 2>&1 & relay_pid=$!; }
killtree() { for c in $(pgrep -P $1); do killtree $c; done; kill $1 2>/dev/null; }
trap 'for p in ${${${(v)jobstates##*:*:}%%=*}} $relay_pid; do killtree $p; done; rm -rf "${tmp:?}"' EXIT
relay; for i in {1..60}; do curl -sf localhost:$port/health >/dev/null && break; kill -0 $relay_pid 2>/dev/null || relay; sleep .5; done
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
expect() { for i in {1..$(( $2 * 20 ))}; do eval $3 && { ok "$1"; return; }; sleep .05; done; no "$1"; }
A=$tmp/a B=$tmp/b; mkdir -p $A $B $tmp/in; touch $tmp/mouse $tmp/a.keys $tmp/b.keys
echo -n k | TITIP_HOME=$A $bin init http://127.0.0.1:$port >/dev/null || exit 1
TITIP_HOME=$A $bin pair >$tmp/code 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .1; done
TITIP_HOME=$B $bin join <$tmp/code >/dev/null && wait $p && ok paired || no pairing
b=$(TITIP_HOME=$A $bin devices | awk '!/this device/{print $1}'); a=$(TITIP_HOME=$B $bin devices | awk '!/this device/{print $1}')
TITIP_HOME=$A $bin beside $b right
A() { TITIP_HOME=$A TITIP_KEYS=$tmp/a.keys TITIP_MOUSE=$tmp/mouse $bin listen $tmp/in >/dev/null 2>$tmp/a.log & pa=$!; }
B() { TITIP_HOME=$B TITIP_SCALE=${scale:-1} TITIP_KEYS=$tmp/b.keys $bin listen $tmp/in >/dev/null 2>$tmp/b.log & pb=$!; }
did() { print -l "$@" >>$tmp/mouse; }
there() { grep -qx -- "$1" $tmp/b.keys; }; here() { grep -qx -- "$1" $tmp/a.keys; }
B; A
expect "without permission, it is refused" 25 'grep -q "mouse $b: refused" $tmp/a.log'
kill $pb; wait $pb 2>/dev/null; TITIP_HOME=$B $bin allow $a pointer on >/dev/null; B
expect "with permission, they connect" 25 'grep -q "mouse $b: on" $tmp/a.log'
did '{"button":[0,true]}' '{"move":[30,0,false]}' '{"key":[4,true]}'; sleep .5
[[ ! -s $tmp/a.keys && ! -s $tmp/b.keys ]] && ok "nothing goes over while the pointer is here" || no "went over early"
did '{"move":[600,0,false]}' '{"move":[30,0,false]}'; sleep .3
[[ ! -s $tmp/a.keys ]] && ok "nor when it only touches the edge" || no "went over by accident"
did '{"move":[15,0,false]}'
expect "the pointer goes over the right edge" 3 'here grabbed && there "at 1 400"'
did '{"move":[100,50,false]}' '{"button":[0,true]}' '{"button":[0,false]}' '{"key":[224,true]}' '{"key":[6,true]}' '{"key":[6,false]}' '{"key":[224,false]}' '{"scroll":[0,-30]}'
expect "it moves there" 3 'there "at 101 450"'
expect "clicks, keys and the wheel arrive in order" 3 '[[ $(grep -vn at $tmp/b.keys | cut -d: -f2 | tr "\n" ,) == "button 0 true,button 0 false,key e0 true,key 6 true,key 6 false,key e0 false,scroll 0 -30," ]]'
did '{"key":[225,true]}' '{"move":[-200,0,false]}'; sleep .2; did '{"move":[-60,0,false]}'
expect "it comes back over the left edge" 3 'here "given back"'
expect "and a key that is still held is let go of" 3 'there "key e1 false"'
n=$(wc -l <$tmp/b.keys); did '{"key":[225,false]}' '{"key":[5,true]}' '{"move":[-50,0,false]}'; sleep .5
[[ $(wc -l <$tmp/b.keys) == $n ]] && ok "after that, nothing goes there" || no "still goes there"
did '{"move":[700,0,false]}' '{"move":[50,0,false]}'
expect "it goes over again" 3 '[[ $(grep -c grabbed $tmp/a.keys) == 2 ]]'
did '{"key":[224,true]}' '{"key":[226,true]}' '{"key":[41,true]}'
expect "Ctrl, Alt and Esc bring it back" 3 '[[ $(grep -c "given back" $tmp/a.keys) == 2 ]]'
expect "and the keys are let go of" 3 'there "key e0 false" && there "key e2 false"'
did '{"key":[224,false]}' '{"key":[226,false]}' '{"move":[900,0,false]}' '{"move":[50,0,false]}' '{"button":[0,true]}'
expect "it goes over a third time, with a button held" 3 '[[ $(grep -c "button 0 true" $tmp/b.keys) == 2 ]]'
# The other computer hangs: it is there, but says nothing.
kill -STOP $pb
expect "if the other computer hangs, the mouse comes back" 6 '[[ $(grep -c "given back" $tmp/a.keys) == 3 ]]'
kill -CONT $pb
expect "and the other one lets go of the button" 6 '[[ $(grep -c "button 0 false" $tmp/b.keys) == 2 ]]'
expect "they connect again" 25 '[[ $(grep -c "mouse $b: on" $tmp/a.log) -ge 2 ]]'
did '{"button":[0,false]}' '{"move":[900,0,false]}' '{"move":[50,0,false]}' '{"key":[7,true]}'
expect "it goes over again after that" 3 'there "key 7 true"'
kill -STOP $pa
expect "if this computer hangs, the other one lets go of the key" 7 'there "key 7 false"'
kill -CONT $pa; kill $pa $pb; wait $pa $pb 2>/dev/null
# A screen where a point is two pixels, and a pointer that is twice as fast.
jq --arg b $b '.speeds[$b]=2' $A/settings.json >$tmp/s && mv $tmp/s $A/settings.json; : >$tmp/mouse; : >$tmp/b.keys; scale=2; B; A
expect "connected to a screen with a high resolution" 25 'grep -q "mouse $b: on" $tmp/a.log'
did '{"move":[900,0,false]}' '{"move":[50,0,false]}'; expect "the pointer goes over" 3 'there "at 1 400"'; did '{"move":[50,10,false]}'
expect "and moves four times as far" 3 'there "at 201 440"'
kill $pa $pb; wait $pa $pb 2>/dev/null
# The switch in the app, also while the pointer is on the other computer.
: >$tmp/mouse; : >$tmp/a.keys; B
press() { print -r -- "{\"do\":\"shareMouse\",\"id\":\"$b\",\"on\":$1}" >>$tmp/do; }; : >$tmp/do
TITIP_HOME=$A TITIP_KEYS=$tmp/a.keys TITIP_MOUSE=$tmp/mouse TITIP_PASTEBOARD=id.titip.e2e.$$ TITIP_NOTES=$tmp/notes TITIP_DO=$tmp/do $bin 2>$tmp/app.log & pa=$!
expect "the app connects" 25 'grep -q "mouse: on" $tmp/app.log'
over() { did '{"move":[900,0,false]}' '{"move":[50,0,false]}'; sleep .4; }; grabs() { grep -c grabbed $tmp/a.keys; }
over; expect "the pointer goes over" 3 '[[ $(grabs) == 1 ]]'; press false
expect "turning it off brings the mouse back" 8 'here "given back"'
over; over; [[ $(grabs) == 1 ]] && ok "and the edge is only an edge" || no "it went over although it is off"
jq -e --arg b $b '.places[$b]=="right" and .mouse_off==[$b]' $A/settings.json >/dev/null && ok "its side is kept" || no "settings: $(cat $A/settings.json)"
press true; expect "turned on again, it connects" 8 '[[ $(grep -c "mouse: on" $tmp/app.log) == 2 ]]'; over; expect "and the pointer goes over" 3 '[[ $(grabs) == 2 ]]'
pause() { print -r -- "{\"do\":\"pauseMouse\",\"on\":$1}" >>$tmp/do; }; n=$(grep -c "given back" $tmp/a.keys); pause true; expect "a pause brings the mouse back" 8 '(( $(grep -c "given back" $tmp/a.keys) > n ))'
over; over; jq -e '.mouse_paused and .mouse_off==[]' $A/settings.json >/dev/null && [[ $(grabs) == 2 ]] && ok "and keeps which ones are on" || no "pause: $(cat $A/settings.json)"
pause false; expect "then it goes on" 8 '[[ $(grep -c "mouse: on" $tmp/app.log) == 3 ]]'; over; expect "as before" 3 '[[ $(grabs) == 3 ]]'
kill $pa $pb; wait $pa $pb 2>/dev/null
grep -qiE "panick|not understood" $tmp/a.log $tmp/b.log && no "errors in the logs" || ok "no errors in the logs"
(( fail )) && { echo "--- a"; tail -20 $tmp/a.log; cat $tmp/a.keys; echo "--- app"; tail -20 $tmp/app.log 2>/dev/null; echo "--- b"; tail -20 $tmp/b.log; tail -30 $tmp/b.keys; }
exit $fail
