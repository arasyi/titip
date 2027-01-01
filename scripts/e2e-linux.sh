#!/bin/bash
# Two devices on one Fedora computer, and the app in a real GNOME session on Wayland, without a screen.
# Only for a computer that is thrown away, as root. Usage: scripts/e2e-linux.sh <folder for screenshots>
set -u
if [[ ${2:-} != inside ]]; then
  root=$(cd "$(dirname "$0")/.." && pwd); out=${1:?folder}; mkdir -p "$out" /run/dbus /run/user/1000 /tmp/.X11-unix; chmod 1777 /tmp/.X11-unix
  id u >/dev/null 2>&1 || useradd -m -u 1000 u; chown u "$out" /run/user/1000; chmod 700 /run/user/1000
  [[ -S /run/dbus/system_bus_socket ]] || dbus-daemon --system --fork
  # GNOME asks the login service about the user, and there is none here.
  python3 -m dbusmock --system --template logind >/dev/null 2>&1 & sleep 2
  gdbus call --system -d org.freedesktop.login1 -o /org/freedesktop/login1 -m org.freedesktop.DBus.Mock.AddSession c1 seat0 1000 u true >/dev/null
  (cd "$root/relay" && exec npx wrangler dev --port 8796 --var RELAY_KEY:k --persist-to /tmp/relay-state) >"$out/relay.log" 2>&1 & relay=$!
  for i in {1..90}; do curl -sf http://127.0.0.1:8796/health >/dev/null && break; sleep 1; done
  chmod o+x "$root" "$root/.." 2>/dev/null
  export XDG_RUNTIME_DIR=/run/user/1000 XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=GNOME XDG_SESSION_ID=c1 LIBGL_ALWAYS_SOFTWARE=1 LANG=C.UTF-8 NO_AT_BRIDGE=1 HOME=/home/u USER=u
  cd /home/u && timeout 480 setpriv --reuid u --regid u --init-groups dbus-run-session bash "$root/scripts/e2e-linux.sh" "$out" inside; r=$?
  pkill -u u; kill $relay; exit $r
fi

root=$(cd "$(dirname "$0")/.." && pwd); bin=$root/desktop/target/debug/titip; out=$1; fail=0; tmp=$(mktemp -d)
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
expect() { local i; for ((i = 0; i < $2 * 4; i++)); do eval "$3" && { ok "$1"; return; }; sleep .25; done; no "$1"; shot "fail-${1// /-}"; }
gsettings set org.gnome.desktop.interface enable-hot-corners false
gsettings set org.gnome.shell welcome-dialog-last-shown-version 99999
gnome-shell --headless --unsafe-mode --virtual-monitor 1280x800 >"$out/gnome.log" 2>&1 & 
for i in {1..60}; do [[ -S $XDG_RUNTIME_DIR/wayland-0 ]] && ls "$XDG_RUNTIME_DIR"/.mutter-Xwaylandauth.* >/dev/null 2>&1 && break; sleep .5; done; sleep 4
export WAYLAND_DISPLAY=wayland-0 DISPLAY=:0 XAUTHORITY; XAUTHORITY=$(ls "$XDG_RUNTIME_DIR"/.mutter-Xwaylandauth.*)
pipewire >/dev/null 2>&1 & wireplumber >/dev/null 2>&1 &
dbus-update-activation-environment --all 2>/dev/null
shot() { gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell/Screenshot -m org.gnome.Shell.Screenshot.Screenshot true false "$out/$1.png" >/dev/null 2>>"$out/shot.log"; }

# A keyboard for this session.
cat >"$tmp/keyb.py" <<'P'
import sys, time
from gi.repository import Gio, GLib
b = Gio.bus_get_sync(Gio.BusType.SESSION); n = 'org.gnome.Mutter.RemoteDesktop'
c = lambda path, i, m, a=None: b.call_sync(n, path, i, m, a, None, 0, 5000, None)
s = c('/org/gnome/Mutter/RemoteDesktop', n, 'CreateSession').unpack()[0]; S = n + '.Session'; c(s, S, 'Start')
def click(x, y):
    # From the last corner, because the first one opens the overview.
    for d in ((4000, 4000), (x - 1279, y - 799)): c(s, S, 'NotifyPointerMotionRelative', GLib.Variant('(dd)', d)); time.sleep(.1)
    for down in (True, False): c(s, S, 'NotifyPointerButton', GLib.Variant('(ib)', (0x110, down))); time.sleep(.05)
for l in sys.stdin:
    if l.startswith('click'): click(*map(float, l.split()[1:])); continue
    k = [int(x, 16) for x in l.split()]
    for x in k: c(s, S, 'NotifyKeyboardKeysym', GLib.Variant('(ub)', (x, True)))
    for x in reversed(k): c(s, S, 'NotifyKeyboardKeysym', GLib.Variant('(ub)', (x, False)))
    time.sleep(.2)
P
mkfifo "$tmp/keyb"; python3 "$tmp/keyb.py" <"$tmp/keyb" & exec 9>"$tmp/keyb"; type_() { echo "$*" >&9; sleep .6; }; sleep 1
# GNOME starts with the overview, which would get the keys.
leave() { gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell -m org.freedesktop.DBus.Properties.Set org.gnome.Shell OverviewActive "<false>" >/dev/null 2>>"$out/shot.log"; sleep 1; }
leave
# The title bar is as dark as the page, also with a theme that GTK does not find, which it then draws light.
cat >"$tmp/dark.py" <<'P'
import sys, gi
gi.require_version('GdkPixbuf', '2.0')
from gi.repository import GdkPixbuf
p = GdkPixbuf.Pixbuf.new_from_file(sys.argv[1]); d = p.get_pixels()
at = [d[y * p.get_rowstride() + x * p.get_n_channels()] < 100 for x, y in ((300, 96), (900, 600))]
print({(True, True): 'dark', (False, False): 'light'}.get(tuple(at), 'mixed'))
P
scheme() { gsettings set org.gnome.desktop.interface color-scheme "$1"; sleep 1.5; }
look() { shot "$2"; local is; is=$(python3 "$tmp/dark.py" "$out/$2.png"); [[ $is == "$3" ]] && ok "$1" || no "$1: $is"; }
gsettings set org.gnome.desktop.interface gtk-theme not-installed; scheme prefer-dark
(export TITIP_HOME=$tmp/t1; exec "$bin") 2>/dev/null & t=$!; sleep 4; leave; look "the title bar is dark with the page" dark dark
scheme default; look "and light with it" light light; kill $t; wait $t 2>/dev/null
mkdir "$tmp/t2"; echo '{"theme":"dark"}' >"$tmp/t2/settings.json"
(export TITIP_HOME=$tmp/t2; exec "$bin") 2>/dev/null & t=$!; sleep 4; leave; scheme prefer-dark; scheme default; look "dark that was chosen in Titip stays" own-dark dark; kill $t; wait $t 2>/dev/null
gsettings reset org.gnome.desktop.interface gtk-theme

# A Wayland window that copies with F7, pastes with F8, copies a picture with F9, and writes down what it gets.
cat >"$tmp/win.py" <<'P'
import sys, gi
gi.require_version('Gtk', '3.0'); gi.require_version('Gdk', '3.0')
from gi.repository import Gtk, Gdk, GdkPixbuf
log = open(sys.argv[1], 'a', buffering=1); say = lambda *a: print(*a, file=log)
w = Gtk.Window(title='Window'); w.set_default_size(500, 300); e = Gtk.TextView(); w.add(e); c = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
def key(_, ev):
    k = Gdk.keyval_name(ev.keyval)
    if k == 'F7': c.set_text('copied in a window: é', -1)
    elif k == 'F8': c.request_text(lambda c, t: say('pasted', t)); c.request_image(lambda c, p: say('picture', p and p.get_width()))
    elif k == 'F9': p = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, 640, 400); p.fill(0x208040ff); c.set_image(p)
    else: say('key', k, 'shift' if ev.state & Gdk.ModifierType.SHIFT_MASK else '', 'control' if ev.state & Gdk.ModifierType.CONTROL_MASK else '')
w.connect('key-press-event', key); e.connect('button-press-event', lambda _, ev: say('button', ev.button)); w.connect('scroll-event', lambda *a: say('scroll')); e.connect('scroll-event', lambda *a: say('scroll'))
e.get_buffer().connect('changed', lambda b: say('text', b.get_text(*b.get_bounds(), True).replace('\n', '|')))
w.connect('destroy', Gtk.main_quit); w.show_all(); Gtk.main()
P

A() { TITIP_HOME=$tmp/a "$bin" "$@"; }; B() { TITIP_HOME=$tmp/b "$bin" "$@"; }
export TITIP_LAN=on; mkdir -p "$tmp"/{a,b,in,shared}
(cd "$root/desktop" && t=$(ls -t target/debug/deps/titip-* target/debug/build/titip/*/out/titip-* 2>/dev/null | grep -v '\.d$' | while read -r f; do "$f" --list 2>/dev/null | grep -q there_and_back && { echo "$f"; break; }; done); timeout 30 "$t" --ignored --exact linux::clipboard::tests::texts_and_large_pictures_go_there_and_back >"$out/clipboard.txt" 2>&1) && ok "texts and large pictures go over the clipboard" || { no "the clipboard"; tail -5 "$out/clipboard.txt"; }
echo -n k | A init http://127.0.0.1:8796 >/dev/null || exit 1
A pair >"$tmp/code" 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .2; done
B join <"$tmp/code" >/dev/null && wait $p && ok paired || no pairing
a=$(B devices | awk '!/this device/{print $1; exit}'); b=$(A devices | awk '!/this device/{print $1; exit}')
echo shared >"$tmp/shared/x.txt"; B share "$tmp/shared" >/dev/null; for what in browse control pointer; do B allow "$a" $what on >/dev/null; done
(export TITIP_HOME=$tmp/a; exec "$bin" listen "$tmp/in") >"$tmp/a.out" 2>"$tmp/a.log" & l=$!; expect "one listens" 20 'grep -q connected "$tmp/a.log"'

# Started by hand, so its window opens although it is set up. Later it stays in the background.
(export TITIP_HOME=$tmp/b; exec "$bin") 2>"$out/app.log" & app=$!; sleep 5; leave; shot window; kill -0 $app && ok "the app runs" || { no "the app ended"; cat "$out/app.log"; }
python3 "$tmp/win.py" "$tmp/win.log" & win=$!; sleep 2; leave; type_ ff1b; sed "s/^/      first key: /" "$tmp/win.log"; : >"$tmp/win.log"
type_ ffc4; expect "what is copied in a Wayland window goes to the other device" 10 'grep -q "copied in a window: é" "$tmp/a.out"'
echo '      what the other device got:'; cat "$tmp/a.out" "$tmp/a.log" | sed 's/^/      /'; sed 's/^/      app: /' "$out/app.log"; xclip -selection clipboard -t TARGETS -o | tr '\n' ' ' | sed 's/^/      targets: /'; echo
type_ ffc6; expect "also a picture" 15 'grep -q "^image:" "$tmp/a.out"'
kill $l; wait $l 2>/dev/null
echo "Grüße from A" | A send 2>/dev/null; sleep 1; type_ ffc5; expect "what the other device sends can be pasted" 5 'grep -q "pasted Grüße from A" "$tmp/win.log"'
A send-image "$root/packaging/titip.png" 2>/dev/null; sleep 2; type_ ffc5; expect "also a picture that was sent" 5 'grep -q "picture 256" "$tmp/win.log"'
A ls "$b" shared 2>/dev/null | grep -q x.txt && ok "a shared folder is listed" || no "list"
head -c 3000000 /dev/urandom >"$tmp/one.bin"; A send-file "$tmp/one.bin" "$b" 2>/dev/null; expect "a file arrives" 10 'cmp -s "$tmp/one.bin" "$(ls ~/Downloads/one.bin ~/one.bin 2>/dev/null | head -1)"'

# Pressing keys. GNOME asks first.
: >"$tmp/win.log"; press() { A ask "$b" "{\"what\":\"control\",\"key\":\"$1\"}" 2>&1; }
press start | tee "$tmp/first" | grep -q "asks whether" && ok "GNOME asks first" || no "first press: $(cat "$tmp/first")"
sleep 2; leave; shot asks
type_ click 883 323; sleep .5; shot switched; type_ click 925 188; sleep 1; shot shared
expect "which can be allowed" 5 '[[ -s $tmp/b/control-token ]]'
press start; expect "then F5 starts a talk" 5 'grep -q "key F5" "$tmp/win.log"'
press resume >/dev/null; expect "Shift and F5 go on with it" 5 'grep -q "key F5 shift" "$tmp/win.log"'
A ask "$b" '{"what":"control","key":"pointer","acts":[["type","Hi “é”…\nok"],["press","a",["control"]]]}' 2>&1 | tee "$tmp/typed"
expect "text is typed" 5 'grep -q "text Hi \"\"...|ok" "$tmp/win.log"'; grep -q "“é” is not on the keyboard" "$tmp/typed" && ok "and what cannot be typed is said" || no "nothing is said"; expect "a shortcut" 5 'grep -q "key a  control" "$tmp/win.log"'
A ask "$b" '{"what":"control","key":"pointer","acts":[["move",-3000,-3000],["move",640,400],["click","left",1],["scroll",0,-200]]}' 2>/dev/null
expect "a click and scrolling" 5 'grep -q "button 1" "$tmp/win.log" && grep -q scroll "$tmp/win.log"'
tail -40 "$tmp/win.log" | sed 's/^/      /'; cat "$out/app.log"

# The mouse of this computer on another one, which writes down what it gets.
cat >"$tmp/hand.py" <<'P'
import sys, time
from gi.repository import Gio, GLib
b = Gio.bus_get_sync(Gio.BusType.SESSION); n = 'org.gnome.Mutter.RemoteDesktop'
c = lambda path, i, m, a=None: b.call_sync(n, path, i, m, a, None, 0, 5000, None)
s = c('/org/gnome/Mutter/RemoteDesktop', n, 'CreateSession').unpack()[0]; S = n + '.Session'; c(s, S, 'Start')
for l in sys.stdin:
    w, *a = l.split()
    if w == 'move': c(s, S, 'NotifyPointerMotionRelative', GLib.Variant('(dd)', tuple(map(float, a))))
    if w in ('down', 'up'): c(s, S, 'NotifyKeyboardKeycode', GLib.Variant('(ub)', (int(a[0]), w == 'down')))
    if w == 'click':
        for d in (True, False): c(s, S, 'NotifyPointerButton', GLib.Variant('(ib)', (int(a[0], 16), d)))
    if w == 'wheel': c(s, S, 'NotifyPointerAxisDiscrete', GLib.Variant('(ui)', (0, int(a[0]))))
    if w == 'scroll': c(s, S, 'NotifyPointerAxis', GLib.Variant('(ddu)', (0.0, float(a[0]), 0)))
    time.sleep(.03)
P
mkfifo "$tmp/hand"; python3 "$tmp/hand.py" <"$tmp/hand" & exec 8>"$tmp/hand"; hand() { printf '%s\n' "$@" >&8; sleep .4; }
at() { gnome_eval 'global.get_pointer().slice(0, 2).join(" ")' | grep -oE '[0-9]+ [0-9]+' | tail -1; }; gnome_eval() { gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell -m org.gnome.Shell.Eval "$1" 2>&1; }
there() { grep -qx -- "$1" "$tmp/keys"; }; : >"$tmp/keys"; A allow "$b" pointer on >/dev/null; B beside "$a" right
printf quit >"$tmp/b/signal"; expect "it ends for the next part" 5 '! kill -0 $app 2>/dev/null'
(export TITIP_HOME=$tmp/a TITIP_KEYS=$tmp/keys; exec "$bin" listen "$tmp/in") >/dev/null 2>"$tmp/a.log" & l=$!
(export TITIP_HOME=$tmp/b TITIP_EVENTS=1; exec "$bin") 2>"$out/mouse.log" & app=$!; expect "the page says that the desktop asks" 30 'grep -q "mouse: asking" "$out/mouse.log"'
sleep 3; leave; shot mouse-asks; cat "$out/mouse.log"
type_ ffe9 69; sleep .5; shot mouse-switched; type_ ffe9 73; sleep 1; shot mouse-allowed; expect "the mouse is connected" 10 'grep -q "mouse: on" "$out/mouse.log"'
gnome_eval "global.get_window_actors().map(a => a.meta_window).find(w => w.title === 'Window').activate(global.get_current_time())" >/dev/null; sleep .5
hand "move -4000 -4000" "move 600 400"; echo "      the pointer is at $(at)"; type_ ff1b; : >"$tmp/win.log"
hand "move 660 0" "move 30 0"; sleep .5; there grabbed && no "a touch is enough" || ok "a touch of the edge is not enough"; hand "move -100 0"; echo "      then at $(at)"
hand "move 300 0" "move 30 0" "move 30 0" "move 30 0"; expect "a push goes over" 5 'grep -q "^at 1 " "$tmp/keys"'
hand "move 100 50" "click 110" "click 111" "down 30" "up 30" "down 29" "down 46" "up 46" "up 29" "wheel 1" "scroll 25"; sleep .5
expect "the pointer moves there" 5 'grep -qE "^at (9|10|11)[0-9] " "$tmp/keys"'; there "button 0 true" && there "button 0 false" && there "button 1 true" && ok "clicks arrive" || no "clicks"
there "key 4 true" && there "key 4 false" && there "key e0 true" && there "key 6 true" && ok "keys arrive" || no "keys"; grep -q "^scroll" "$tmp/keys" && ok "scrolling arrives" || no "scrolling"
grep -q "key a" "$tmp/win.log" && no "keys stay here, too" || ok "and not here"
hand "move -150 0" "move -30 0" "move -30 0"; sleep .5; p=$(at); echo "      back at $p"; hand "move -50 0"; (( ${p% *} > 1200 )) && [[ $(at) != "$p" ]] && ok "it comes back at the edge" || no "not back: $(at)"
hand "move 300 0" "move 30 0" "move 30 0" "move 30 0"; sleep .5; : >"$tmp/keys"; hand "down 29" "down 56" "down 1" "up 1" "up 56" "up 29" "move -50 0"; p=$(at); (( ${p% *} > 1000 )) && [[ ! $(grep "^at" "$tmp/keys") ]] && ok "Ctrl, Alt and Esc bring it back" || no "the keys do nothing: $p"
hand "move 300 0" "move 30 0" "move 30 0" "move 30 0"; sleep .5; kill $l; wait $l 2>/dev/null; sleep 5; hand "move -60 0"; p=$(at); hand "move -60 0"; [[ $(at) != "$p" ]] && ok "it comes back when the other computer is gone" || no "stuck"
# And the other way around: the other computer, which stands on the right, uses the mouse of this one.
: >"$tmp/keys"; : >"$tmp/mouse"; A beside "$b" left; (export TITIP_HOME=$tmp/a TITIP_KEYS=$tmp/keys TITIP_MOUSE=$tmp/mouse; exec "$bin" listen "$tmp/in") >/dev/null 2>"$tmp/a.log" & l=$!
expect "the other one is connected" 20 'grep -q "mouse $b: on" "$tmp/a.log"'; cat "$tmp/a.log"; expect "and this one, too" 10 '[[ $(grep "mouse: \(on\|away\|asking\)" "$out/mouse.log" | tail -1) == *on ]]'
user() { printf '%s\n' "$@" >>"$tmp/mouse"; sleep .5; }; over='{"move":[-30,0,false]}'; : >"$tmp/win.log"
hand "move -3000 -3000" "move 200 100"; user '{"move":[-500,0,false]}' "$over" "$over" "$over"; sleep 1; p=$(at); echo "      comes in at $p"; x=${p% *} y=${p#* }; (( x >= 1240 && x < 1279 && y > 380 && y < 420 )) && ok "the pointer comes in over the edge" || no "came in at $p"
user '{"move":[-638,0,false]}' '{"move":[0,30,false]}'; p=$(at); echo "      goes to $p"; (( ${p% *} > 590 && ${p% *} < 660 )) && ok "and moves" || no "moved to $p"
user '{"button":[0,true]}' '{"button":[0,false]}' '{"key":[4,true]}' '{"key":[4,false]}' '{"key":[224,true]}' '{"key":[5,true]}' '{"key":[5,false]}' '{"key":[224,false]}' '{"scroll":[0,-50]}'; sleep .5; cat "$tmp/win.log" | sed 's/^/      here: /'
grep -q "button 1" "$tmp/win.log" && ok "it clicks here" || no "no click"; grep -q "key a" "$tmp/win.log" && grep -q "key b  control" "$tmp/win.log" && ok "it types here" || no "no keys"; grep -q scroll "$tmp/win.log" && ok "it scrolls here" || no "no scrolling"
user '{"move":[700,0,false]}'; user '{"move":[30,0,false]}'; user '{"move":[30,0,false]}'; # at once, they would be one movement
 grep -q "given back" "$tmp/keys" && ok "and goes back over the edge" || no "it does not go back"; sleep 1
n=$(grep -c . "$tmp/keys"); hand "move -50 0"; p=$(at); hand "move -50 0"; [[ $(at) != "$p" ]] && ok "the mouse of this computer works again" || no "stuck after that"; kill $l; wait $l 2>/dev/null; A beside "$b" off
sed 's/^/      there: /' "$tmp/keys" | tail -60; sed 's/^/      mouse: /' "$out/mouse.log" | tail -80; exec 8>&-

# The first key that a new session sends to a web page is lost, whichever program it is. A person has typed before.
cat >"$tmp/bare.py" <<'P'
import gi; gi.require_version('Gtk', '3.0'); gi.require_version('WebKit2', '4.1')
from gi.repository import Gtk, WebKit2
w = Gtk.Window(title='Bare'); v = WebKit2.WebView(); w.add(v); w.set_default_size(600, 300); w.show_all()
v.load_html("<input autofocus>", None)
Gtk.main()
P
python3 "$tmp/bare.py" 2>&1 & bare=$!; sleep 5; leave; type_ 67; kill $bare; sleep 1
# Notifications of a phone, for which another computer stands in here. GNOME has no field for an answer, so Titip opens its own.
note() { : >"$tmp/asked"; (export TITIP_HOME=$tmp/a TITIP_PHONE=1; exec "$bin" note "$b" "$1") >"$tmp/asked" 2>/dev/null & n=$!; }
gnome() { gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell -m org.gnome.Shell.Eval "const all = Main.messageTray.getSources().flatMap(s => s.notifications); const n = all.find(n => n.title === 'Ana'); $1" 2>&1; }
chat='{"id":"aa","ts":1767225600000,"app":"Chat","title":"Ana","text":"Lunch <b>at</b> 12 & cake?","actions":[{"name":"Reply","reply":true},{"name":"Mark as read"}]}'
note "$chat"; expect "GNOME shows it with its buttons" 10 'gnome "n ? [n.body, ...n.actions.map(a => a.label)].join(\"|\") : all.length" | tee "$tmp/gnome" | grep -q "Lunch.*12.*Reply….*Mark as read"'; cat "$tmp/gnome"; sleep .5; shot note
gnome "n.actions.find(a => a.label === 'Mark as read').activate()" >/dev/null; expect "its button reaches the phone" 10 'grep -q "\"do\":\"act\".*\"n\":1" "$tmp/asked"'; sleep 1; grep -q dismiss "$tmp/asked" && no "it was dismissed, too" || ok "and nothing else"; kill $n; wait $n 2>/dev/null
note "$chat"; expect "it comes again" 10 'gnome "!!n" | grep -q "true, .true"'; # Only a real click gives Titip the permit to come to the front.
find="const f = (x) => x.label?.startsWith?.('Reply') ? x : x.get_children().map(f).find(Boolean); const at = f(Main.messageTray)"
gnome "Main.messageTray._banner?.expand(false)" >/dev/null; sleep 1; at=$(gnome "$find; if (at) { const [x, y] = at.get_transformed_position(), [w, h] = at.get_transformed_size(); [x + w / 2, y + h / 2].join(' '); }" | tee "$tmp/at" | grep -oE '[0-9.]+ [0-9.]+' | head -1)
shot buttons; echo "      Reply is at ${at:-$(cat "$tmp/at")}"; type_ click $at; sleep 2
shot reply; type_ 67; type_ 65; type_ 72; type_ 6e; type_ ff0d; expect "an answer is typed in Titip" 10 'grep -q "\"text\":\"gern\"" "$tmp/asked"'; cat "$tmp/asked"; shot replied; kill $n; wait $n 2>/dev/null
note "$chat"; expect "and again" 10 'gnome "!!n" | grep -q "true, .true"'; gnome "n.destroy(2)" >/dev/null; expect "dismissing it reaches the phone" 10 'grep -q "\"do\":\"dismiss\"" "$tmp/asked"'; kill $n; wait $n 2>/dev/null
note "$chat"; expect "and once more" 10 'gnome "!!n" | grep -q "true, .true"'; kill $n; wait $n 2>/dev/null; note '{"id":"aa","ts":1,"gone":true}'; expect "it goes away with the one on the phone" 10 'gnome "!!n" | grep -q "true, .false"'; kill $n; wait $n 2>/dev/null

# Hidden behind another window, it has to go on: Wayland then does not draw it.
stuck() { gdb -p $app -batch -ex 'thread apply all bt 25' 2>/dev/null | grep -E '^(Thread|#)' | cut -c1-160 >"$out/stuck.txt"; sed -n 1,40p "$out/stuck.txt"; }
cat >"$tmp/cover.py" <<'P'
import gi; gi.require_version('Gtk', '3.0')
from gi.repository import Gtk
w = Gtk.Window(title='Cover'); w.fullscreen(); w.show_all(); Gtk.main()
P
python3 "$tmp/cover.py" & cover=$!; sleep 2; leave; shot covered
(export TITIP_HOME=$tmp/a; exec "$bin" listen "$tmp/in") >"$tmp/a.out" 2>"$tmp/a.log" & l=$!; sleep 3
for n in 1 2 3 4 5; do echo -n "hidden $n" | xclip -selection clipboard -i; sleep 1.5; done
grep -q "hidden 5" "$tmp/a.out" && ok "it goes on while its window is hidden" || { no "a hidden window stops it"; cat "$tmp/a.out" "$tmp/a.log"; stuck; }
sed 's/^/      app: /' "$out/app.log"
kill $l $cover; wait $l 2>/dev/null
kill $win; sleep 1; TITIP_HOME=$tmp/b timeout 5 "$bin"; [[ $? == 0 ]] && ok "starting it again shows the one that runs" || no "a second copy"; sleep 2; shot again
printf quit >"$tmp/b/signal"; expect "it ends when it is asked to" 5 '! kill -0 $app 2>/dev/null'; kill -0 $app 2>/dev/null && { stuck; kill -9 $app; }
(export TITIP_HOME=$tmp/b; exec "$bin" run) 2>>"$out/app.log" & app=$!; sleep 4; press start >/dev/null; sleep 1; shot background; echo -n "from the background" | xclip -selection clipboard -i; sleep 2; grep -q "copied: text of 19" "$out/app.log" && ok "it also works without a window" || no "nothing happens without a window"
printf quit >"$tmp/b/signal"; sleep 1; HOME=$tmp B autostart on; grep -q "titip\" run" "$tmp/.config/autostart/id.titip.Titip.desktop" && ok "it can start at login" || no "autostart"
# KDE has a field for the answer. This stands in for it.
cat >"$tmp/kde.py" <<'P'
import sys
from gi.repository import Gio, GLib
x = Gio.DBusNodeInfo.new_for_xml("""<node><interface name='org.freedesktop.Notifications'>
<method name='GetCapabilities'><arg type='as' direction='out'/></method><method name='CloseNotification'><arg type='u' direction='in'/></method>
<method name='Notify'><arg type='s' direction='in'/><arg type='u' direction='in'/><arg type='s' direction='in'/><arg type='s' direction='in'/><arg type='s' direction='in'/><arg type='as' direction='in'/><arg type='a{sv}' direction='in'/><arg type='i' direction='in'/><arg type='u' direction='out'/></method>
</interface></node>""")
def call(bus, by, path, i, m, a, answer):
    if m == 'GetCapabilities': return answer.return_value(GLib.Variant('(as)', (['actions', 'body', 'inline-reply'],)))
    if m == 'CloseNotification': return answer.return_value(None)
    print(a.unpack(), flush=True); answer.return_value(GLib.Variant('(u)', (7,)))
    def reply():
        bus.emit_signal(None, path, i, 'NotificationReplied', GLib.Variant('(us)', (7, 'Gern ü')))
        bus.emit_signal(None, path, i, 'NotificationClosed', GLib.Variant('(uu)', (7, 2)))
    GLib.timeout_add(500, reply)
Gio.bus_own_name(Gio.BusType.SESSION, 'org.freedesktop.Notifications', 0, lambda b, n: b.register_object('/org/freedesktop/Notifications', x.interfaces[0], call, None, None), None, None)
GLib.MainLoop().run()
P
TITIP_HOME=$tmp/b dbus-run-session bash -c 'python3 "$1" & sleep 1; exec "$2"' _ "$tmp/kde.py" "$bin" >"$out/kde.log" 2>&1 & sleep 6
note "$chat"; expect "KDE's field for an answer works" 12 'grep -q "Gern ü" "$tmp/asked"'; grep -q dismiss "$tmp/asked" && no "it was dismissed, too"; grep -q "inline-reply" "$out/kde.log" || no "no field"; cat "$out/kde.log"; kill $n; printf quit >"$tmp/b/signal"; sleep 1
exec 9>&-; exit $fail
