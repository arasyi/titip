#!/bin/zsh
# Builds the chat app for scripts/e2e-notes.sh. Usage: build.sh <apk> [another package name]
set -eu
here=${0:A:h}; out=${1:?apk}; sdk=${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}; t=($sdk/build-tools/*(On)); jar=($sdk/platforms/*/android.jar(On)); w=$(mktemp -d)
export JAVA_HOME=${JAVA_HOME:-/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home}
name=(); [[ -n ${2:-} ]] && name=(--rename-manifest-package $2)
$JAVA_HOME/bin/javac --release 17 -cp $jar[1] -d $w $here/Chat.java
$t[1]/d8 --release --min-api 33 --lib $jar[1] --output $w $w/id/titip/chat/*.class
$t[1]/aapt2 link -I $jar[1] --manifest $here/AndroidManifest.xml $name -o $w/a.apk
(cd $w && zip -q a.apk classes.dex)
$t[1]/zipalign -f 4 $w/a.apk $w/b.apk
$t[1]/apksigner sign --ks ~/.android/debug.keystore --ks-pass pass:android --out $out $w/b.apk
