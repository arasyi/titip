#!/bin/zsh
# How soon a phone answers three computers that also have addresses where nobody answers, such as those of Docker.
# Usage: scripts/e2e-dead.sh <relay URL> [folder for screenshots]
source ${0:A:h}/android-lib.sh
$adb shell pm clear id.titip.app >/dev/null; $adb shell pm grant id.titip.app android.permission.POST_NOTIFICATIONS
t() { local h=$1; shift; TITIP_HOME=$TITIP_HOME/$h $bin "$@"; }
mkdir $TITIP_HOME/{a,b,c}; t a init $relay < $root/.relay-key >/dev/null || exit 1
for h in b c; do
  rm -f $TITIP_HOME/code; t a pair >$TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .1; done
  t $h join <$TITIP_HOME/code >/dev/null && wait $p || { echo "FAIL  pairing"; exit 1; }
done
rm -f $TITIP_HOME/code; t a pair >$TITIP_HOME/code 2>/dev/null & p=$!; until [[ -s $TITIP_HOME/code ]]; do sleep .1; done
$adb shell am start -W -n id.titip.app/.MainActivity >/dev/null; sleep 2; enter "$(cat $TITIP_HOME/code)"
expect "the phone pairs" 15 '! kill -0 $p 2>/dev/null'; phone=$(t a devices | tail -1 | awk '{print $1}'); sleep 4
export TITIP_DEAD="http://172.17.0.1:39437 http://172.18.0.1:39437"
zmodload zsh/datetime
# The other two first have to hear about the phone.
for h in b c; do t $h routes >/dev/null 2>&1 & pids+=($!); done; wait $pids; pids=()
for n in 1 2 3; do
  for h in a b c; do
    ( s=$EPOCHREALTIME; t $h routes 2>/dev/null | while read -r line; do [[ $line == $phone* ]] && printf '%.1f %s %s\n' $(( EPOCHREALTIME - s )) $h "${line##*: }"; done ) >>$TITIP_HOME/times &
    pids+=($!)
  done
  wait $pids; pids=(); sleep 4
done
sort -n $TITIP_HOME/times | sed 's/^/      /'
# A computer waits 8 seconds, and then shows the phone as not connected.
[[ $(wc -l <$TITIP_HOME/times) -eq 9 ]] && awk '$1 > 4 || $3 == "Offline" {bad = 1} END {exit bad}' $TITIP_HOME/times && echo "ok    it answers all of them soon" || { echo "FAIL  it takes too long"; fail=1; }
exit $fail
