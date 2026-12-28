#!/bin/bash
# Fills in the download page. Usage: scripts/page.sh <folder with latest.json>
set -euo pipefail
out=$(cd "${1:?folder}" && pwd)
cd "$(dirname "$0")/.."
data=$(jq -r .data "$out/latest.json")
get() { jq -r "$1" <<<"$data"; }
size() { echo "$(( ($(get ".files.$1.size // 0") + 500000) / 1000000 )) MB"; }
cp site/icon.png "$out/"
export VERSION=$(get .version) NOTES=$(get '.notes | @html') MAC=$(get .files.mac.path) MAC_SIZE=$(size mac) MAC_SHA=$(get .files.mac.sha256) \
  APK=$(get .files.android.path) APK_SIZE=$(size android) APK_SHA=$(get .files.android.sha256) \
  EXE=$(get .files.windows.path) EXE_SIZE=$(size windows) EXE_SHA=$(get .files.windows.sha256)
# A release can be without the Windows app.
if [[ $EXE == null ]]; then drop=1; else drop=0; fi; export drop
perl -0pe 'if ($ENV{drop}) { s{    <section class="card">\s*<h2>Windows.*?</section>\n}{}s; s{<p class="dim">SHA-256 of the Windows.*?</p>}{}s } s{\{\{(\w+)\}\}}{exists $ENV{$1} ? $ENV{$1} : die "no $1"}ge' site/index.html > "$out/index.html"
