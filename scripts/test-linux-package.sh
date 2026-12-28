#!/bin/bash
# Installs the package the way an update does, and removes it. Only for a computer that is thrown away, as root.
set -u; rpm=$(realpath "${1:?package}"); fail=0
check() { if eval "$2"; then echo "ok    $1"; else echo "FAIL  $1"; fail=1; fi; }
rpm -qp --requires "$rpm" | grep -v rpmlib | sed 's/^/      needs /'
check "it can be installed" '/usr/bin/dnf install -y "$rpm" >/tmp/dnf.txt 2>&1 || { tail -5 /tmp/dnf.txt; false; }'
check "the program runs" 'titip help | grep -q "clipboard sync"'
check "it is in the menu, with an icon" '[[ -f /usr/share/applications/id.titip.Titip.desktop && -f /usr/share/icons/hicolor/256x256/apps/id.titip.Titip.png ]]'
check "nothing of this computer is in it" '! grep -qaE "/__w|/root/|^// ----" /usr/bin/titip'
check "it can be removed" 'dnf remove -y titip >/dev/null 2>&1 && [[ ! -e /usr/bin/titip ]]'
exit $fail
