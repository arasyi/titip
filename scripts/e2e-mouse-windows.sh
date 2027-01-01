#!/bin/bash
# The real mouse and keyboard of Windows, in both directions. It moves the pointer and types, so only for a computer that nobody uses.
# Runs in Git Bash, on GitHub.
set -u
root=$(cd "$(dirname "$0")/.." && pwd); bin=$root/desktop/target/debug/titip.exe; fail=0
[[ ${GITHUB_ACTIONS:-} ]] || { echo "only on GitHub"; exit 2; }
tmp=$(mktemp -d); w() { cygpath -w "$1"; }; export TITIP_LAN=on
(cd "$root/relay" && exec npx wrangler dev --port 8798 --inspector-port 9798 --var RELAY_KEY:k --persist-to "$(w "$tmp/state")") >"$tmp/relay.log" 2>&1 &
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
expect() { local i; for ((i = 0; i < $2 * 5; i++)); do eval "$3" && { ok "$1"; return; }; sleep .2; done; no "$1"; }
expect "the relay runs" 90 'curl -sf http://127.0.0.1:8798/health >/dev/null'
A() { TITIP_HOME=$(w "$tmp/a") "$bin" "$@"; }; B() { TITIP_HOME=$(w "$tmp/b") "$bin" "$@"; }
mkdir -p "$tmp"/{a,b,in}; : >"$tmp/keys"; : >"$tmp/mouse"; : >"$tmp/got"
echo -n k | A init http://127.0.0.1:8798 >/dev/null || exit 1
A pair >"$tmp/code" 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .2; done
B join <"$tmp/code" >/dev/null && wait $p && ok paired || no pairing
a=$(B devices | awk '!/this device/{print $1; exit}'); b=$(A devices | awk '!/this device/{print $1; exit}')
A beside "$b" right; B allow "$a" pointer on >/dev/null
# A window that says what reaches it, and then a person who reads what to do from a file.
cat >"$tmp/window.ps1" <<'P'
param($log)
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object Windows.Forms.Form; $f.Text = 'Keys'; $f.KeyPreview = $true; $f.TopMost = $true; $f.StartPosition = 'Manual'; $f.Location = '0,0'; $f.Size = '700,700'
$t = New-Object Windows.Forms.TextBox; $t.Multiline = $true; $t.Dock = 'Fill'; $f.Controls.Add($t)
$say = { param($s) [IO.File]::AppendAllText($log, "$s`n") }
$f.add_KeyDown({ & $say "key $($_.KeyData)" }); $t.add_MouseDown({ & $say "mouse $($_.Button) $($_.Clicks)" }); $t.add_MouseWheel({ & $say "wheel $($_.Delta)" })
$t.add_TextChanged({ & $say "text $($t.Text)" }); $f.add_Shown({ $f.Activate(); & $say 'ready' })
$timer = New-Object Windows.Forms.Timer; $timer.Interval = 150000; $timer.add_Tick({ $f.Close() }); $timer.Start()
[void]$f.ShowDialog()
P
cat >"$tmp/hand.ps1" <<'P'
param($todo, $done)
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Name M -Namespace W -MemberDefinition '[DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, int e); [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, int f, int e); [DllImport("user32.dll")] public static extern bool SystemParametersInfo(int a, int n, int[] v, int w);'
[void][W.M]::SystemParametersInfo(4, 0, @(0, 0, 0), 0) # no acceleration, so that distances are known
$n = 0
while ($true) {
  $all = @(Get-Content $todo); while ($n -lt $all.Count) { $x = $all[$n].Split(' '); $n++
    switch ($x[0]) {
      'move' { [W.M]::mouse_event(1, [int]$x[1], [int]$x[2], 0, 0) }
      'click' { [W.M]::mouse_event(2,0,0,0,0); [W.M]::mouse_event(4,0,0,0,0) }
      'wheel' { [W.M]::mouse_event(0x800,0,0,[int]$x[1],0) }
      'down' { [W.M]::keybd_event([int]$x[1], [int]$x[2], 0, 0) }
      'up' { [W.M]::keybd_event([int]$x[1], [int]$x[2], 2, 0) }
      'where' { $p = [Windows.Forms.Cursor]::Position; [IO.File]::AppendAllText($done, "$($p.X) $($p.Y) of $([Windows.Forms.Screen]::PrimaryScreen.Bounds.Width)`n") }
      'end' { exit } }
    Start-Sleep -Milliseconds 30 }
  Start-Sleep -Milliseconds 50 }
P
powershell -NoProfile -STA -ExecutionPolicy Bypass -File "$(w "$tmp/window.ps1")" "$(w "$tmp/got")" & expect "a window waits" 30 'grep -q ready "$tmp/got"'
: >"$tmp/todo"; : >"$tmp/where"; powershell -NoProfile -ExecutionPolicy Bypass -File "$(w "$tmp/hand.ps1")" "$(w "$tmp/todo")" "$(w "$tmp/where")" &
hand() { printf '%s\n' "$@" >>"$tmp/todo"; }
where() { local n; n=$(wc -l <"$tmp/where"); hand where; until (( $(wc -l <"$tmp/where") > n )); do sleep .1; done; tail -1 "$tmp/where" | tr -d '\r'; }
there() { tr -d '\r' <"$tmp/keys" | grep -qx -- "$1"; }

# 1. This computer has the mouse. The other one writes down what it gets.
(export TITIP_HOME TITIP_KEYS; TITIP_HOME=$(w "$tmp/b"); TITIP_KEYS=$(w "$tmp/keys"); exec "$bin" listen "$(w "$tmp/in")") >/dev/null 2>"$tmp/b.log" & l=$!
(export TITIP_HOME TITIP_INJECTED=1; TITIP_HOME=$(w "$tmp/a"); exec "$bin" listen "$(w "$tmp/in")") >/dev/null 2>"$tmp/a.log" & m=$!
expect "the mouse is connected" 30 'grep -q "mouse $b: on" "$tmp/a.log"'
hand "move -3000 -3000" "move 300 300" "down 65 30" "up 65 30"; expect "here, keys go to this computer" 5 'grep -q "key A" "$tmp/got"'
echo "      the pointer is at $(where)"; [[ -s $tmp/keys ]] && no "something went over already" || ok "and not to the other one"
hand "move 3000 0" "move 30 0" "move 30 0"; expect "a push against the edge goes over" 5 'grep -q "^at 1 " "$tmp/keys"'
got=$(wc -l <"$tmp/got"); echo "      the pointer waits at $(where)"
hand "move 50 20" "move 50 20" "click" "wheel -120" "down 17 29" "down 67 46" "up 67 46" "up 17 29"
expect "clicks and keys arrive there" 5 'there "button 0 true" && there "button 0 false" && there "key e0 true" && there "key 6 true" && there "key 6 false" && there "key e0 false" && there "scroll 0 -100"'
last=$(grep ^at "$tmp/keys" | tail -1 | tr -d '\r'); [[ $last == "at 101 "* ]] && ok "and movements are exact" || no "moved to: $last"
[[ $(wc -l <"$tmp/got") == "$got" ]] && ok "and nothing of it on this computer" || { no "this computer got something, too"; tail -5 "$tmp/got"; }
hand "down 17 29" "down 18 56" "down 27 1"; sleep 1; hand "up 27 1" "up 18 56" "up 17 29"; sleep 1
at=$(where); read -r x _ _ width <<<"$at"; (( x >= width - 3 )) && ok "Ctrl, Alt and Esc bring it back to the edge" || no "the pointer is at $at"
hand "move -400 0" "down 66 48" "up 66 48"; expect "and keys belong to this computer again" 5 'grep -q "key B" "$tmp/got"'
echo "--- what the other computer got"; tail -12 "$tmp/keys"; kill $l $m; wait $l $m 2>/dev/null

# 2. This computer is controlled. What the other one does comes from a file.
(export TITIP_HOME; TITIP_HOME=$(w "$tmp/b"); exec "$bin" listen "$(w "$tmp/in")") >/dev/null 2>"$tmp/b.log" & l=$!
(export TITIP_HOME TITIP_KEYS TITIP_MOUSE; TITIP_HOME=$(w "$tmp/a"); TITIP_KEYS=$(w "$tmp/keys-a"); TITIP_MOUSE=$(w "$tmp/mouse"); exec "$bin" listen "$(w "$tmp/in")") >/dev/null 2>"$tmp/a.log" & m=$!
expect "connected the other way around" 30 'grep -q "mouse $b: on" "$tmp/a.log"'
did() { printf '%s\n' "$@" >>"$tmp/mouse"; }
hand "move -3000 -3000"; where >/dev/null; did '{"move":[600,0,false]}' '{"move":[50,0,false]}'; sleep 1; at=$(where); [[ $at == "1 "* ]] && ok "the pointer comes in on the left" || no "it is at $at"
did '{"move":[300,0,false]}'; sleep 1; at=$(where); [[ $at == "301 "* ]] && ok "and moves as far as the hand" || no "it is at $at"
: >"$tmp/got"; did '{"button":[0,true]}' '{"button":[0,false]}' '{"button":[0,true]}' '{"button":[0,false]}'; expect "a double click" 5 'grep -q "mouse Left 2" "$tmp/got"'
did '{"key":[225,true]}' '{"key":[11,true]}' '{"key":[11,false]}' '{"key":[225,false]}' '{"key":[12,true]}' '{"key":[12,false]}'; expect "text with a capital letter" 5 'tr -d "\r" <"$tmp/got" | grep -q "text .*Hi"'
did '{"key":[224,true]}' '{"key":[4,true]}' '{"key":[4,false]}' '{"key":[224,false]}'; expect "a shortcut" 5 'grep -q "key A, Control" "$tmp/got"'
did '{"key":[80,true]}' '{"key":[80,false]}'; expect "an arrow key" 5 'grep -q "key Left" "$tmp/got"'
did '{"scroll":[0,-100]}'; expect "the wheel" 5 'grep -q "wheel -120" "$tmp/got"'
did '{"move":[-900,0,false]}'; sleep .5; did '{"move":[-50,0,false]}'; expect "it goes back over the left edge" 5 'grep -q "given back" "$tmp/keys-a"'
hand "move -3000 200"; where >/dev/null; did '{"move":[900,0,false]}' '{"move":[50,0,false]}'; sleep .5; did '{"move":[5,-3000,false]}'; sleep .5; did '{"move":[-50,0,false]}'; sleep .5; at=$(where); [[ $at == "0 0 "* ]] || no "not in the corner: $at"; did '{"move":[-50,0,false]}'; expect "also in the corner" 5 '[[ $(grep -c "given back" "$tmp/keys-a") == 2 ]]'
cat "$tmp/got"; grep -i panick "$tmp/a.log" "$tmp/b.log" && no "errors in the logs"
(( fail )) && { tail -n 20 "$tmp/a.log"; tail -n 20 "$tmp/b.log"; }
hand end; kill $l $m 2>/dev/null; powershell -NoProfile -Command "Get-Process powershell | Where-Object MainWindowTitle -eq Keys | Stop-Process"
taskkill //F //IM workerd.exe >/dev/null 2>&1; kill %1 2>/dev/null
exit $fail
