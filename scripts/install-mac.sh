#!/bin/zsh
# Build Titip.app, install it to ~/Applications, and start it at login.
# launchd restarts it after a crash, but not after "Quit Titip".
# With --build-only, just create the app in desktop/target/Titip.app.
set -eu
root=${0:A:h:h}; id=id.titip.desktop
cd $root/desktop && cargo build --release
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
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
codesign --force --sign - $app
[[ ${1:-} == --build-only ]] && { echo "Built $app"; exit 0; }

agent=$HOME/Library/LaunchAgents/$id.plist
launchctl bootout gui/$UID/$id 2>/dev/null || true
mkdir -p $HOME/Applications $HOME/Library/LaunchAgents $HOME/Library/Logs
sleep 1
# A copy that was opened by hand is not stopped by bootout, and keeps the new one from starting.
old=$(pgrep -f "^$HOME/Applications/Titip.app/Contents/MacOS/titip\$" || true)
# The permission to press keys belongs to one build. Its old entry would look on, but do nothing.
cmp -s $app/Contents/MacOS/titip $HOME/Applications/Titip.app/Contents/MacOS/titip ||
  tccutil reset Accessibility $id >/dev/null 2>&1 || true
rm -rf $HOME/Applications/Titip.app && cp -R $app $HOME/Applications/
$HOME/Applications/Titip.app/Contents/MacOS/titip autostart on
# bootout finishes in the background, so the first bootstrap can be refused.
for i in {1..10}; do launchctl bootstrap gui/$UID $agent 2>/dev/null && {
  [[ -n $old ]] && echo "Installed, but the old version is still open: choose Quit Titip in its menu, and the new one starts by itself" || echo "Titip is running"
  exit 0
}; sleep .5; done
echo "launchd refused to start $agent"; exit 1
