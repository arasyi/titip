# Shared by the Android checks. Only for emulators: they clear the app's data.
set -u
root=${0:A:h:h}; bin=$root/desktop/target/debug/titip
adb=(${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}/platform-tools/adb)
# `adb -e` also matches a real phone connected over Wi-Fi, so name the emulator explicitly.
serial=${TITIP_EMULATOR:-$($adb devices | awk '/^emulator-[0-9]+\tdevice$/{print $1; exit}')}
[[ -z $serial || $serial == emulator-* ]] || { echo "not an emulator: $serial"; exit 1; }
[[ -n $serial ]] || { echo "no emulator is running"; exit 1; }
adb+=(-s $serial)
relay=${1:?relay URL}; out=${2:-$(mktemp -d)}; mkdir -p $out
export TITIP_LAN=${TITIP_LAN:-on}
export TITIP_HOME=$(mktemp -d); fail=0
trap 'kill ${${(v)jobstates##*:*:}%%=*} 2>/dev/null; rm -rf $TITIP_HOME' EXIT
ui() { $adb exec-out uiautomator dump /dev/tty 2>/dev/null; }
has() { ui | grep -qF -- "$1"; }
tap() { # text of the element
  local b=$(ui | tr '>' '\n' | grep -iE "(text|content-desc)=\"$1\"" | head -1 | grep -oE '\[[0-9]+,[0-9]+\]' | tr -d '[]' | tr ',\n' '  ')
  [[ -n $b ]] || { echo "      no element: $1"; return 1; }
  local -a c=(${=b}); $adb shell input tap $(( (c[1]+c[3])/2 )) $(( (c[2]+c[4])/2 )); sleep 1; }
expect() { for i in {1..$2}; do eval $3 && { echo "ok    $1"; return; }; sleep 1; done; echo "FAIL  $1"; fail=1; $adb exec-out screencap -p > $out/fail-${1// /-}.png; }
shot() { $adb exec-out screencap -p > $out/$1.png; }

enter() { # a busy emulator sometimes loses characters
  local n w
  for n in 1 2 3 4; do
    for w in {1..10}; do has 'text="Enter pairing code"' && break; sleep 1; done
    tap "Enter pairing code"
    for w in {1..10}; do has 'text="Pair"' && break; sleep 1; done
    for ((w = 1; w <= $#1; w += 40)); do $adb shell "input text '${1[w,w+39]}'"; sleep .3; done
    tap Pair; sleep 1; has "Enter pairing code" || return 0
  done; }

own_clipboard() { tap "Settings"; sleep 1; tap "This phone's clipboard"; }
device_settings() { tap "Settings for .*"; sleep 1; }
allow_files() { # for the first device, which is the computer
  device_settings; tap "File access for .*"; tap Allow; expect "file access is on" 8 'has "Can browse this phone"'
  $adb shell input keyevent BACK; sleep 1; }
