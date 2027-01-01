#!/bin/bash
# Two devices on one Windows computer, and the app with its window. Runs in Git Bash, on GitHub.
# Usage: scripts/e2e-windows.sh <folder for screenshots>
set -u
root=$(cd "$(dirname "$0")/.." && pwd); bin=$root/desktop/target/debug/titip.exe; out=${1:?folder}; mkdir -p "$out"; fail=0
tmp=$(mktemp -d); w() { cygpath -w "$1"; }
export TITIP_LAN=on TITIP_KEYS; TITIP_KEYS=$(w "$tmp/keys"); : >"$tmp/keys"
(cd "$root/relay" && exec npx wrangler dev --port 8796 --var RELAY_KEY:k --persist-to "$(w "$tmp/state")") >"$tmp/relay.log" 2>&1 &
ok() { echo "ok    $1"; }; no() { echo "FAIL  $1"; fail=1; }
expect() { local i; for ((i = 0; i < $2 * 2; i++)); do eval "$3" && { ok "$1"; return; }; sleep .5; done; no "$1"; }
expect "the relay runs" 90 'curl -sf http://127.0.0.1:8796/health >/dev/null'
A() { TITIP_HOME=$(w "$tmp/a") "$bin" "$@"; }; B() { TITIP_HOME=$(w "$tmp/b") "$bin" "$@"; }
mkdir -p "$tmp"/{a,b,in,got,shared/deep}
echo -n k | A init http://127.0.0.1:8796 >/dev/null || exit 1
A pair >"$tmp/code" 2>/dev/null & p=$!; until [[ -s $tmp/code ]]; do sleep .2; done
B join <"$tmp/code" >/dev/null && wait $p && ok paired || no pairing
a=$(B devices | awk '!/this device/{print $1; exit}'); b=$(A devices | awk '!/this device/{print $1; exit}')
head -c 3000000 /dev/urandom >"$tmp/one.bin"; cp "$tmp/one.bin" "$tmp/shared/two.bin"; echo deep >"$tmp/shared/deep/x.txt"; echo secret >"$tmp/shared/marked.txt"; attrib +h "$(w "$tmp/shared/marked.txt")"
B share "$(w "$tmp/shared")" >/dev/null; for what in browse control pointer; do B allow "$a" $what on >/dev/null; done
(export TITIP_HOME; TITIP_HOME=$(w "$tmp/b"); exec "$bin" listen "$(w "$tmp/in")") >"$tmp/b.out" 2>"$tmp/b.log" & l=$!; expect "one listens" 20 'grep -q connected "$tmp/b.log"'; sleep 2
echo "Grüße from A" | A send 2>/dev/null; expect "a text arrives" 10 'grep -q "Grüße from A" "$tmp/b.out"'
A send-file "$(w "$tmp/one.bin")" "$b" 2>"$tmp/how"; expect "a file arrives" 10 'cmp -s "$tmp/one.bin" "$tmp/in/one.bin"'; grep -q "local network" "$tmp/how" && ok "directly" || no "not directly: $(cat "$tmp/how")"
A ask "$b" '{"what":"list","path":"shared","sort":"name"}' >"$tmp/list" 2>/dev/null; grep -q two.bin "$tmp/list" && ! grep -q marked "$tmp/list" && ok "a folder is listed, without what is hidden" || no "list: $(cat "$tmp/list")"
A get "$b" shared/marked.txt "$(w "$tmp/got")" 2>/dev/null; [[ -e $tmp/got/marked.txt ]] && no "a hidden file came" || ok "and that cannot be fetched"
A get-folder "$b" shared "$(w "$tmp/got")" 2>/dev/null; cmp -s "$tmp/one.bin" "$tmp/got/shared/two.bin" && [[ -f $tmp/got/shared/deep/x.txt ]] && ok "a folder comes" || no "folder: $(find "$tmp/got")"
A ask "$b" '{"what":"control","key":"next"}' 2>/dev/null | grep -q '"windows":true' && grep -qx next "$tmp/keys" && ok "a key would be pressed" || no "key"
kill $l; wait $l 2>/dev/null
# Real keys and a real pointer, in a window that writes down what it gets.
cat >"$tmp/keys.ps1" <<'P'
param($log)
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object Windows.Forms.Form; $f.Text = 'Keys'; $f.KeyPreview = $true; $f.TopMost = $true; $f.StartPosition = 'Manual'; $f.Location = '100,100'; $f.Size = '600,400'
$t = New-Object Windows.Forms.TextBox; $t.Multiline = $true; $t.Dock = 'Fill'; $f.Controls.Add($t)
$say = { param($s) [IO.File]::AppendAllText($log, "$s`n") }
$f.add_KeyDown({ & $say "key $($_.KeyData)" }); $t.add_MouseDown({ & $say "mouse $($_.Button)" }); $t.add_MouseWheel({ & $say "wheel $($_.Delta)" })
$t.add_TextChanged({ & $say "text $($t.Text -replace "`r`n", '|')" })
$f.add_Shown({ $f.Activate(); [Windows.Forms.Cursor]::Position = '300,300'; & $say 'ready' })
$timer = New-Object Windows.Forms.Timer; $timer.Interval = 40000; $timer.add_Tick({ $f.Close() }); $timer.Start()
[void]$f.ShowDialog()
P
(unset TITIP_KEYS; export TITIP_HOME; TITIP_HOME=$(w "$tmp/b"); exec "$bin" listen "$(w "$tmp/in")") >/dev/null 2>"$tmp/b.log" & l=$!; expect "it listens for real keys" 20 'grep -q connected "$tmp/b.log"'
: >"$tmp/got.txt"; powershell -NoProfile -STA -ExecutionPolicy Bypass -File "$(w "$tmp/keys.ps1")" "$(w "$tmp/got.txt")" & expect "a window waits for them" 20 'grep -q ready "$tmp/got.txt"'; sleep 1
press() { A ask "$b" "{\"what\":\"control\",\"key\":\"$1\"}" 2>/dev/null; }
echo "      in front: $(press hello)"
press start >/dev/null; expect "F5 starts a talk" 5 'grep -qx "key F5" "$tmp/got.txt"'
press resume >/dev/null; expect "Shift and F5 go on with it" 5 'grep -q "key F5, Shift" "$tmp/got.txt"'
press next >/dev/null; expect "the next slide" 5 'grep -qx "key Right" "$tmp/got.txt"'
A ask "$b" '{"what":"control","key":"pointer","acts":[["type","Grüße 👋\nok"],["press","a",["control"]],["click","left",1],["scroll",0,-200]]}' 2>/dev/null
expect "text is typed" 5 'grep -q "text Grüße 👋|ok" "$tmp/got.txt"'
expect "a shortcut" 5 'grep -q "key A, Control" "$tmp/got.txt"'; expect "a click and scrolling" 5 'grep -q "mouse Left" "$tmp/got.txt" && grep -q "wheel -" "$tmp/got.txt"'
cat "$tmp/got.txt"; kill $l; wait $l 2>/dev/null; powershell -NoProfile -Command "Get-Process powershell | Where-Object MainWindowTitle -eq Keys | Stop-Process"
# The app itself, first new, then as the second device.
shot() { powershell -NoProfile -Command "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \$b=[Windows.Forms.SystemInformation]::VirtualScreen; \$i=New-Object Drawing.Bitmap \$b.Width,\$b.Height; [Drawing.Graphics]::FromImage(\$i).CopyFromScreen(\$b.Location,[Drawing.Point]::Empty,\$b.Size); \$i.Save('$(w "$out/$1.png")')"; }
mkdir -p "$tmp/c"; TITIP_HOME=$(w "$tmp/c") "$bin" 2>"$out/new.log" & app=$!; sleep 12; kill -0 $app 2>/dev/null && ok "the app starts" || no "the app ended: $(cat "$out/new.log")"; shot new; kill $app; wait $app 2>/dev/null
TITIP_HOME=$(w "$tmp/b") "$bin" 2>"$out/app.log" & app=$!; sleep 6; kill -0 $app 2>/dev/null && ok "it runs as the second device" || no "it ended: $(cat "$out/app.log")"; TITIP_HOME=$(w "$tmp/b") "$bin" 2>/dev/null; sleep 6; shot second
echo "copied on another device" | A send 2>/dev/null; expect "the app puts a text on the clipboard" 15 '[[ $(powershell -NoProfile -Command Get-Clipboard) == "copied on another device"* ]]'
(export TITIP_HOME; TITIP_HOME=$(w "$tmp/a"); exec "$bin" listen "$(w "$tmp/in")") >"$tmp/a.out" 2>/dev/null & l=$!; sleep 4; powershell -NoProfile -Command "Set-Clipboard 'copied in Windows'"; expect "and sends what is copied here" 15 'grep -q "copied in Windows" "$tmp/a.out"'
powershell -NoProfile -STA -Command "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; [Windows.Forms.Clipboard]::SetImage((New-Object Drawing.Bitmap 40,30))"; expect "also a picture" 20 'grep -q "^image" "$tmp/a.out"'
kill $l; wait $l 2>/dev/null
# A notification of a phone, for which another computer stands in here. This answers it as a person would.
cat >"$tmp/toast.ps1" <<'P'
param($ready, $button, $text)
# The accessibility functions do not find it, so this clicks where it is on a screen of 1024 × 768.
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
Add-Type -Name M -Namespace W -MemberDefinition '[DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, int e);'
$one = New-Object Drawing.Bitmap 1,1; $g = [Drawing.Graphics]::FromImage($one)
function Color { $g.CopyFromScreen(652, 560, 0, 0, $one.Size); $one.GetPixel(0, 0).ToArgb() }
function Click($x, $y) { [Windows.Forms.Cursor]::Position = "$x,$y"; Start-Sleep -Milliseconds 200; [W.M]::mouse_event(2,0,0,0,0); Start-Sleep -Milliseconds 60; [W.M]::mouse_event(4,0,0,0,0); Start-Sleep -Milliseconds 400 }
$before = Color; [IO.File]::WriteAllText($ready, 'ready')
foreach ($i in 1..100) { if ((Color) -ne $before) { break }; Start-Sleep -Milliseconds 100 }
if ($i -eq 100) { 'nothing appeared'; exit }
Start-Sleep -Milliseconds 800
if ($text) { Click 795 627; [Windows.Forms.SendKeys]::SendWait($text); Start-Sleep -Milliseconds 300; Click 966 628 } else { Click 826 675 }
'pressed'
P
note() { : >"$tmp/asked"; (export TITIP_HOME TITIP_PHONE=1; TITIP_HOME=$(w "$tmp/a"); exec "$bin" note "$b" "$1") >"$tmp/asked" 2>/dev/null & n=$!; }
toasts() { powershell -NoProfile -Command "[void][Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]; [Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory('Titip.Test') | Measure-Object | ForEach-Object Count"; }
press_toast() { rm -f "$tmp/ready"; powershell -NoProfile -STA -ExecutionPolicy Bypass -File "$(w "$tmp/toast.ps1")" "$(w "$tmp/ready")" "$@" & local p=$!; until [[ -s $tmp/ready ]]; do sleep .2; done; note "$chat"; wait $p; }
chat='{"id":"aa","ts":1767225600000,"app":"Chat","title":"Ana","text":"Lunch at 12 & <cake>?","actions":[{"name":"Reply","reply":true},{"name":"Mark as read"}]}'
# GitHub's computers do not disturb. This is the button for it.
cat >"$tmp/disturb.ps1" <<'P'
param($folder)
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase,System.Windows.Forms,System.Drawing
Add-Type -Name M -Namespace W -MemberDefinition '[DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, int e);'
function Shot($n) { $b = [Windows.Forms.SystemInformation]::VirtualScreen; $i = New-Object Drawing.Bitmap $b.Width,$b.Height; [Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location,[Drawing.Point]::Empty,$b.Size); $i.Save("$folder\$n.png") }
function At { $e = [Windows.Automation.AutomationElement]::FromPoint((New-Object Windows.Point 913, 33)); "$($e.Current.ClassName): $($e.Current.Name)" }
Start-Process ms-actioncenter:; Start-Sleep 4; At; Shot panel-1
[Windows.Forms.Cursor]::Position = '913,33'; Start-Sleep -Milliseconds 500; [W.M]::mouse_event(2,0,0,0,0); Start-Sleep -Milliseconds 80; [W.M]::mouse_event(4,0,0,0,0); Start-Sleep 2; At; Shot panel-2
[Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep 1; Shot panel-3
P
note "$chat"; sleep 5; powershell -NoProfile -STA -ExecutionPolicy Bypass -File "$(w "$tmp/disturb.ps1")" "$(w "$out")"; kill $n; wait $n 2>/dev/null
press_toast Reply "Ja & ok"; shot toast; expect "an answer in the notification of Windows reaches the phone" 8 'grep -q "\"text\":\"Ja & ok\"" "$tmp/asked"'; cat "$tmp/asked"; kill $n; wait $n 2>/dev/null
press_toast "Mark as read"; expect "and so does a button" 8 'grep -q "\"n\":1" "$tmp/asked"'; grep -q dismiss "$tmp/asked" && no "it was dismissed, too"; kill $n; wait $n 2>/dev/null
allowed() { powershell -NoProfile -Command "\$k='HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings\\Titip.Test'; if (!(Test-Path \$k)) { New-Item -Force \$k | Out-Null }; Set-ItemProperty \$k Enabled $1 -Type DWord"; }
allowed 0; note "$chat"; expect "it notices that Windows shows none" 12 'grep -q "blocked: true" "$out/app.log"'; kill $n; wait $n 2>/dev/null; allowed 1; key='HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\Titip.Test'; reg query "$key"; sleep 5
grep -q "blocked: false" "$out/app.log" || { echo "      without the value"; reg delete "$key" //v Enabled //f; sleep 5; }
grep -q "blocked: false" "$out/app.log" || { echo "      without the key"; reg delete "$key" //f; sleep 5; }
expect "and that it does again, without a new one" 12 'grep -q "blocked: false" "$out/app.log"'; cat "$out/app.log"
note "$chat"; expect "Windows keeps it in its list" 12 '[[ $(toasts) == 1* ]]'; kill $n; wait $n 2>/dev/null; note '{"id":"aa","ts":1,"gone":true}'; expect "until it is gone on the phone" 12 '[[ $(toasts) == 0* ]]'; kill $n; wait $n 2>/dev/null; cat "$out/app.log"
sleep 8; shot app; TITIP_HOME=$(w "$tmp/b") "$bin" autostart on; TITIP_HOME=$(w "$tmp/b") reg query 'HKCU\Software\Microsoft\Windows\CurrentVersion\Run' //v Titip >/dev/null && ok "it can start with Windows" || no autostart; "$bin" autostart off
# The window has to react all the time: while a folder is chosen, and while a large file is sent.
printf quit >"$tmp/b/signal"; expect "it quits after showing notifications" 10 '! kill -0 $app 2>/dev/null'; tail -5 "$out/app.log"; kill -9 $app 2>/dev/null; B unshare "$(w "$tmp/shared")" >/dev/null 2>&1; head -c 150000000 /dev/urandom >"$tmp/large.bin"
B allow "$a" browse off >/dev/null
export TITIP_SHOW=1 TITIP_TEST_JS="setTimeout(()=>send('allow',{id:s.others[0].id,what:'browse',on:true}),4000)"
TITIP_HOME=$(w "$tmp/b") "$bin" 2>"$out/busy.log" & app=$!; unset TITIP_TEST_JS
echo "      starting hostname takes $( { TIMEFORMAT=%R; time hostname >/dev/null; } 2>&1) s"; sleep 1; cat >"$tmp/watch.ps1" <<'P'
param($seconds)
Add-Type 'using System; using System.Text; using System.Runtime.InteropServices; public class W { public delegate bool F(IntPtr h, IntPtr p);
[DllImport("user32.dll")] public static extern bool EnumWindows(F f, IntPtr p); [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint t, out IntPtr r);
public static IntPtr Find(string name) { IntPtr found = IntPtr.Zero; EnumWindows((h, p) => { var s = new StringBuilder(99); GetWindowText(h, s, 99); if (IsWindowVisible(h) && s.ToString() == name) { found = h; return false; } return true; }, IntPtr.Zero); return found; }
public static long Wait(IntPtr h) { IntPtr r; var c = System.Diagnostics.Stopwatch.StartNew(); SendMessageTimeout(h, 0, IntPtr.Zero, IntPtr.Zero, 0, 5000, out r); return c.ElapsedMilliseconds; } }'
$h = [W]::Find('Titip'); $worst = 0; $n = 0; $dialog = 0; $end = (Get-Date).AddSeconds($seconds)
while ((Get-Date) -lt $end) { $t = [W]::Wait($h); $n++; if ($t -gt $worst) { $worst = $t }; if ([W]::Find('Share a Folder') -ne [IntPtr]::Zero) { $dialog = 1 }; Start-Sleep -Milliseconds 20 }
"$worst $n $dialog $h"
P
watch() { powershell -NoProfile -ExecutionPolicy Bypass -File "$(w "$tmp/watch.ps1")" "$1" | tr -d '\r'; }
read -r worst n dialog h < <(watch 12); echo "      longest wait $worst ms in $n tries, window $h"; shot dialog
[[ $dialog == 1 && $h != 0 && $worst -lt 400 ]] && ok "the window reacts while a folder is chosen" || no "a dialog blocks the window"
A send-file "$(w "$tmp/large.bin")" "$b" 2>/dev/null & (sleep 1.5; shot moving) & read -r worst n dialog h < <(watch 10); echo "      longest wait $worst ms in $n tries"
[[ $h != 0 && $worst -lt 400 ]] && ok "and while a large file comes" || no "a transfer blocks the window"
cat "$out/busy.log"
printf quit >"$tmp/b/signal"; expect "it ends when it is asked to" 10 '! kill -0 $app 2>/dev/null'
cat "$out/app.log"; taskkill //F //IM workerd.exe >/dev/null 2>&1; kill %1 2>/dev/null
exit $fail
