#!/bin/bash
# Builds desktop/target/Titip.rpm for Fedora. Runs on Fedora. Usage: scripts/build-linux.sh <version>
set -euo pipefail
cd "$(dirname "$0")/../desktop"; root=$(cd .. && pwd); v=${1:?version}
[[ $v =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "not a version: $v"; exit 1; }
mkdir -p target
sed -i "1,/^version/s/^version = .*/version = \"$v\"/" Cargo.toml
# As in install-mac.sh, neither the readable page nor the folders of this computer are in it.
node ../scripts/small-page.mjs src/ui.html target/page.html
TITIP_PAGE=$PWD/target/page.html RUSTFLAGS="--remap-path-prefix=$root=titip --remap-path-prefix=$HOME=home" cargo build --release
rpmbuild -bb --quiet --define "v $v" --define "root $root" --define "_topdir $PWD/target/rpm" ../packaging/titip.spec
cp target/rpm/RPMS/*/titip-"$v"-1.*.rpm target/Titip.rpm
rm -r target/rpm
