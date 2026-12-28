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
  RPM=$(get .files.linux.path) RPM_SIZE=$(size linux) RPM_SHA=$(get .files.linux.sha256) \
  EXE=$(get .files.windows.path) EXE_SIZE=$(size windows) EXE_SHA=$(get .files.windows.sha256)
# A release can be without the Windows or the Linux app.
export DROP="$([[ $EXE == null ]] && echo Windows) $([[ $RPM == null ]] && echo Linux)"
perl -0pe 'for my $x (split " ", $ENV{DROP}) { s{    <section class="card">\s*<h2>$x.*?</section>\n}{}s; s{<p class="dim">SHA-256 of the $x.*?</p>}{}s } s{\{\{(\w+)\}\}}{exists $ENV{$1} ? $ENV{$1} : die "no $1"}ge' site/index.html > "$out/index.html"
