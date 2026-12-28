#!/bin/bash
# Fills in the download page. Usage: scripts/page.sh <folder with latest.json>
set -euo pipefail
out=$(cd "${1:?folder}" && pwd)
cd "$(dirname "$0")/.."
data=$(jq -r .data "$out/latest.json")
get() { jq -r "$1" <<<"$data"; }
size() { echo "$(( ($(get ".files.$1.size") + 500000) / 1000000 )) MB"; }
cp site/icon.png "$out/"
export VERSION=$(get .version) NOTES=$(get '.notes | @html') MAC=$(get .files.mac.path) MAC_SIZE=$(size mac) MAC_SHA=$(get .files.mac.sha256) \
  APK=$(get .files.android.path) APK_SIZE=$(size android) APK_SHA=$(get .files.android.sha256) \
  EXE=$(get .files.windows.path) EXE_SIZE=$(size windows) EXE_SHA=$(get .files.windows.sha256)
perl -pe 's{\{\{(\w+)\}\}}{exists $ENV{$1} ? $ENV{$1} : die "no $1"}ge' site/index.html > "$out/index.html"
