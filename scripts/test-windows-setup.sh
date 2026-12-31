#!/bin/bash
# Installs a release build, starts it a second time, and installs it again over the running one. Only for GitHub's computers.
set -u
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo "this would install Titip here"; exit 1; }
exe=${1:?Titip.exe}; fail=0; to=$(cygpath "$LOCALAPPDATA")/Programs/Titip/Titip.exe; log=$(cygpath "$APPDATA")/Titip/Titip.log
running() { powershell -NoProfile -Command "(Get-Process Titip -ErrorAction SilentlyContinue | Where-Object Path -like '*Programs*').Id" | tr -d '\r'; }
expect() { local i; for ((i = 0; i < ${3:-40}; i++)); do eval "$2" && { echo "ok    $1"; return; }; sleep .5; done; echo "FAIL  $1"; fail=1; }
"$exe" install; expect "it is in the folder for programs" 'cmp -s "$exe" "$to"'
expect "it runs from there" '[[ $(running | wc -w) == 1 ]]'; first=$(running)
expect "it is in the Start menu" '[[ -f "$(cygpath "$APPDATA")/Microsoft/Windows/Start Menu/Programs/Titip.lnk" ]]'
expect "it starts with Windows" 'reg query "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" //v Titip 2>/dev/null | grep -q Programs'
"$to" & sleep 5; expect "opening it again keeps the one that runs" '[[ $(running) == "$first" ]]'
# The old one may be busy for longer than usual, and the new one has to wait for it.
cat >freeze.ps1 <<'P'
param($id)
$t = Add-Type -PassThru -Name N -Namespace T -MemberDefinition @'
[DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h);
[DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr h);
'@
$p = Get-Process -Id $id; $h = $p.Handle
"frozen: $($t::NtSuspendProcess($h))"; Start-Sleep 25; "released: $($t::NtResumeProcess($h))"
P
powershell -NoProfile -ExecutionPolicy Bypass -File freeze.ps1 "$first" >freeze.txt 2>&1 &
expect "the old one is frozen" 'grep -q "frozen: 0" freeze.txt' 120
"$exe" install; expect "a new version takes over" '[[ $(running | wc -w) == 1 && $(running) != "$first" ]]' 120
expect "the old one was released" 'grep -q "released: 0" freeze.txt'; cat freeze.txt
sleep 8; expect "and goes on" '[[ $(running | wc -w) == 1 ]]'
find "$(cygpath "$APPDATA")/Titip" -maxdepth 1; cat "$log"; taskkill //F //IM Titip.exe
exit $fail
