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

[[ -f "$HOME/Library/Application Support/Titip/config.json" ]] || {
  echo "Set up first: $app/Contents/MacOS/titip init <relay URL>   (or: titip join)"; exit 1; }
agent=$HOME/Library/LaunchAgents/$id.plist
launchctl bootout gui/$UID/$id 2>/dev/null || true
mkdir -p $HOME/Applications $HOME/Library/LaunchAgents $HOME/Library/Logs
rm -rf $HOME/Applications/Titip.app && cp -R $app $HOME/Applications/
cat > $agent <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$id</string>
  <key>ProgramArguments</key><array><string>$HOME/Applications/Titip.app/Contents/MacOS/titip</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardErrorPath</key><string>$HOME/Library/Logs/Titip.log</string>
</dict></plist>
P
# bootout finishes in the background, so the first bootstrap can be refused.
for i in {1..10}; do launchctl bootstrap gui/$UID $agent 2>/dev/null && { echo "Titip is running"; exit 0; }; sleep .5; done
echo "launchd refused to start $agent"; exit 1
