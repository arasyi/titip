#!/bin/zsh
# Whether GitHub's tests passed for a commit and for everything since the release before it, including that release.
# One good run is not enough: a fault that only shows now and then was published twice, because the last run was good.
# Usage: scripts/tests-passed.sh [commit] [<run>,<run> that failed and were looked at] [--wait]
# Ends with 0 if they passed, 1 if not, and 2 if they are still running.
set -eu
cd ${0:A:h:h}; repo=arasyi/titip; commit=$(git rev-parse ${1:-HEAD}); seen=(${(s:,:)${2:-}})
last=$(git describe --tags --abbrev=0 --match 'v*' $commit^)
since=($(git rev-list $last^..$commit))
desktop=(desktop scripts/e2e-windows.sh test-vectors.json update-key.pub .github/workflows/test.yml)
waited=0
while true; do
  runs=$(gh run list --repo $repo --workflow test.yml --branch main --limit 60 --json databaseId,headSha,status,conclusion,displayTitle \
    -q '.[]|[.databaseId,.headSha,.status,(.conclusion|if .=="" then "-" else . end),.displayTitle]|@tsv')
  bad=0; open=0; here=0; tested=""
  while IFS=$'\t' read -r id sha state result title; do
    (( ${since[(Ie)$sha]} )) || continue
    [[ $sha != $commit ]] || here=1
    if [[ $state != completed ]]; then open=1; continue; fi
    # Cancelled ones were replaced by a newer push, and say nothing.
    [[ $result != cancelled ]] || continue
    if [[ $result != success ]] && (( ! ${seen[(Ie)$id]} )); then echo "tests failed: run $id, $title"; bad=1; fi
    # The longer Windows run is left out when nothing changed there, so look for the last one that was not.
    [[ -n $tested || $(gh run view $id --repo $repo --json jobs -q '.jobs[]|select(.name=="windows").conclusion') == (skipped|cancelled|) ]] || tested=$sha
  done <<<$runs
  (( ! bad )) || { echo "Look at them: gh run view <run> --log-failed. Then name them with --seen=<run>,<run>"; exit 1; }
  (( open || ! here )) || break
  [[ ${3:-} == --wait ]] || { echo "the tests are still running"; exit 2; }
  (( ++waited < 120 )) || { echo "the tests did not end"; exit 1; }
  sleep 20
done
[[ -n $tested ]] && git diff --quiet $tested $commit -- $desktop || { echo "what is in desktop now was not tested on Windows. Run it again: gh run rerun <run>"; exit 1; }
echo "GitHub's tests passed"
