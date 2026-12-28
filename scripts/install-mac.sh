#!/bin/zsh
# Build Titip.app, install it to ~/Applications, and start it at login.
# launchd restarts it after a crash, but not after "Quit Titip".
# With --build-only, just create the app in desktop/target/Titip.app.
set -eu
root=${0:A:h:h}; id=id.titip.desktop
cd $root/desktop; mkdir -p target
# What is published has neither the readable page nor the folders of this computer in it.
node $root/scripts/small-page.mjs src/ui.html target/page.html
TITIP_PAGE=$root/desktop/target/page.html RUSTFLAGS="--remap-path-prefix=$root=titip --remap-path-prefix=$HOME=home" cargo build --release
version=$(awk -F\" '/^version/{print $2; exit}' Cargo.toml)
app=$root/desktop/target/Titip.app
rm -rf $app && mkdir -p $app/Contents/{MacOS,Resources}
cp $root/assets/Titip.icns $app/Contents/Resources/
cp target/release/titip $app/Contents/MacOS/titip
cat > $app/Contents/Info.plist <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$id</string>
  <key>CFBundleName</key><string>Titip</string>
  <key>CFBundleExecutable</key><string>titip</string>
  <key>CFBundleIconFile</key><string>Titip</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSUIElement</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Titip sends files directly to your other computers on the same network.</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
# With the certificate of signing-cert.sh, macOS sees every build as the same app, and keeps its permissions.
cert=$(security find-certificate -c "Titip Signing" -Z login.keychain-db 2>/dev/null | awk '/SHA-1/{print $NF}')
if [[ -n $cert ]]; then
  codesign --force --sign $cert -r="designated => identifier \"$id\" and certificate leaf = H\"$cert\"" $app
else
  codesign --force --sign - $app
fi
codesign --verify --strict $app
[[ ${1:-} == --build-only ]] && { echo "Built $app"; exit 0; }

agent=$HOME/Library/LaunchAgents/$id.plist
launchctl bootout gui/$UID/$id 2>/dev/null || true
mkdir -p $HOME/Applications $HOME/Library/LaunchAgents $HOME/Library/Logs
sleep 1
# A copy that was opened by hand is not stopped by bootout, and keeps the new one from starting.
old=$(pgrep -f "^$HOME/Applications/Titip.app/Contents/MacOS/titip\$" || true)
# The permission to press keys belongs to one signature. An entry for another one would look on, but do nothing.
signature() { codesign -d -r- $1 2>/dev/null | grep designated || true; }
[[ $(signature $app) == $(signature $HOME/Applications/Titip.app) ]] ||
  tccutil reset Accessibility $id >/dev/null 2>&1 || true
rm -rf $HOME/Applications/Titip.app && cp -R $app $HOME/Applications/
$HOME/Applications/Titip.app/Contents/MacOS/titip autostart on
# bootout finishes in the background, so the first bootstrap can be refused.
for i in {1..10}; do launchctl bootstrap gui/$UID $agent 2>/dev/null && {
  [[ -n $old ]] && echo "Installed, but the old version is still open: choose Quit Titip in its menu, and the new one starts by itself" || echo "Titip is running"
  exit 0
}; sleep .5; done
echo "launchd refused to start $agent"; exit 1
