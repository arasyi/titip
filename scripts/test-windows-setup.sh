#!/bin/bash
# Installs a release build, starts it a second time, and installs it again over the running one. Only for GitHub's computers.
set -u
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo "this would install Titip here"; exit 1; }
exe=${1:?Titip.exe}; fail=0; to=$(cygpath "$LOCALAPPDATA")/Programs/Titip/Titip.exe; log=$(cygpath "$APPDATA")/Titip/Titip.log
running() { powershell -NoProfile -Command "(Get-Process Titip -ErrorAction SilentlyContinue | Where-Object Path -like '*Programs*').Id" | tr -d '\r'; }
expect() { local i; for ((i = 0; i < 40; i++)); do eval "$2" && { echo "ok    $1"; return; }; sleep .5; done; echo "FAIL  $1"; fail=1; }
"$exe" install; expect "it is in the folder for programs" 'cmp -s "$exe" "$to"'
expect "it runs from there" '[[ $(running | wc -w) == 1 ]]'; first=$(running)
expect "it is in the Start menu" '[[ -f "$(cygpath "$APPDATA")/Microsoft/Windows/Start Menu/Programs/Titip.lnk" ]]'
expect "it starts with Windows" 'reg query "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" //v Titip 2>/dev/null | grep -q Programs'
"$to" & sleep 5; expect "opening it again keeps the one that runs" '[[ $(running) == "$first" ]]'
"$exe" install; expect "a new version takes over" '[[ $(running | wc -w) == 1 && $(running) != "$first" ]]'
sleep 8; expect "and goes on" '[[ $(running | wc -w) == 1 ]]'
find "$(cygpath "$APPDATA")/Titip" -maxdepth 1; cat "$log"; taskkill //F //IM Titip.exe
exit $fail
