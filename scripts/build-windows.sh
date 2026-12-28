#!/bin/bash
# Builds desktop/target/Titip.exe: one file that needs nothing else, and installs itself when it is opened.
# Runs in Git Bash on Windows. Usage: scripts/build-windows.sh <version>
set -euo pipefail
cd "$(dirname "$0")/../desktop"; v=${1:?version}
[[ $v =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "not a version: $v"; exit 1; }
mkdir -p target
sed -i "1,/^version/s/^version = .*/version = \"$v\"/" Cargo.toml
# As in install-mac.sh, neither the readable page nor the folders of this computer are in it.
node ../scripts/small-page.mjs src/ui.html target/page.html
export TITIP_PAGE; TITIP_PAGE=$(cygpath -w "$PWD/target/page.html")
sep=$'\x1f'; home=$(cygpath -w "$HOME"); root=$(cygpath -w "$(cd .. && pwd)")
export CARGO_ENCODED_RUSTFLAGS="-Ctarget-feature=+crt-static${sep}--remap-path-prefix=$root=titip${sep}--remap-path-prefix=$home=home${sep}-Clink-arg=/PDBALTPATH:titip.pdb"
cargo build --release
cp target/release/titip.exe target/Titip.exe
