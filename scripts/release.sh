#!/bin/zsh
# Makes a release: tests, builds, signs, and publishes it, so that installed apps offer the update.
# The keys stay on this computer, in ~/.titip-release and in the login keychain.
# Usage: scripts/release.sh <version> <what is new, in a sentence> [--dry-run] [--without-windows] [--without-linux] [--windows=<file>] [--seen=<run>,<run>]
# GitHub builds the Windows and the Linux app. If it cannot, for example because its free minutes are used up, leave them out:
# those computers then keep their version, and the page does not offer it.
# --windows publishes this file, built earlier on GitHub, because Windows Security judges every build anew: it is the one that was tried.
# It does not publish while GitHub's tests are running, or when any have failed since the last release. --seen names failed runs
# that somebody has looked at and that are no reason to wait any more.
set -eu
others=(windows linux); [[ " $* " == *" --without-windows "* ]] && others=(${others:#windows}); [[ " $* " == *" --without-linux "* ]] && others=(${others:#linux})
tried=${${(M)@:#--windows=*}#--windows=}; [[ -z $tried ]] || { [[ -f $tried ]] || { echo "no such file: $tried"; exit 1; }; tried=${tried:A}; others=(${others:#windows}); }
seen=${${(M)@:#--seen=*}#--seen=}
set -- ${${${${@:#--without-windows}:#--without-linux}:#--windows=*}:#--seen=*}
root=${0:A:h:h}; cd $root; v=${1:?version, such as 0.2.0}; notes=${2:?what is new}
keys=$HOME/.titip-release; repo=arasyi/titip; out=$root/dist/$v; work=$root/dist/work
[[ $v =~ '^[0-9]+\.[0-9]+\.[0-9]+$' ]] || { echo "not a version: $v"; exit 1; }
[[ $(git branch --show-current) == main && -z $(git status --porcelain) ]] || { echo "commit your work on main first"; exit 1; }
git fetch -q origin main; [[ $(git rev-parse HEAD) == $(git rev-parse origin/main) ]] || { echo "push main first, because GitHub builds the other apps"; exit 1; }
git rev-parse -q --verify refs/tags/v$v >/dev/null && { echo "v$v exists"; exit 1; }
security find-certificate -c "Titip Signing" login.keychain-db >/dev/null || { echo "run scripts/signing-cert.sh first"; exit 1; }
export JAVA_HOME=${JAVA_HOME:-/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home}
tools=(${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}/build-tools/*(On))
# Both apps must trust the key that signs here.
public=$(/usr/bin/openssl ec -in $keys/update-key.pem -pubout -outform DER 2>/dev/null | base64)
[[ $public == $(<update-key.pub) ]] && grep -qF $public android/app/src/main/java/id/titip/app/Updates.kt || { echo "the update keys differ"; exit 1; }

# Known failures stop it now, and the end of the tests is awaited before anything is published.
[[ ${3:-} == --dry-run ]] || scripts/tests-passed.sh HEAD "$seen" || (( $? == 2 ))
head=$(git rev-parse HEAD)
# GitHub builds these meanwhile. The tag tells these runs from others.
tag=$(openssl rand -hex 6); for o in $others; do gh workflow run $o.yml --repo $repo --ref main -f version=$v -f tag=$tag; done
n=(${(s:.:)v})
sed -i '' "1,/^version/s/^version = .*/version = \"$v\"/" desktop/Cargo.toml
sed -i '' "s/versionCode = .*/versionCode = $((n[1]*10000 + n[2]*100 + n[3]))/; s/versionName = .*/versionName = \"$v\"/" android/app/build.gradle.kts
(cd desktop && cargo test --quiet)
(cd relay && npm test >/dev/null)
(cd android && ./gradlew --quiet testDebugUnitTest assembleRelease)
scripts/install-mac.sh --build-only
win=$(mktemp -d); [[ -z $tried ]] || cp $tried $win/Titip.exe
for o in $others; do
run=""; for i in {1..200}; do
  [[ -n $run ]] || run=$(gh run list --repo $repo --workflow $o.yml --limit 10 --json databaseId,displayTitle -q ".[]|select(.displayTitle|endswith(\"$tag\"))|.databaseId")
  [[ -n $run && $(gh run view $run --repo $repo --json status -q .status) == completed ]] && break; sleep 10
done
[[ $(gh run view $run --repo $repo --json conclusion -q .conclusion) == success ]] && gh run download $run --repo $repo -n $o-app -D $win || { echo "the $o app was not built: run $run. --without-$o leaves it out"; exit 1; }
done
# No paths of this computer and no comments. This also looks for the key of the relay, if it is here.
check=$(mktemp -d); unzip -qo android/app/build/outputs/apk/release/app-release.apk -d $check/apk; cp -R desktop/target/Titip.app $win/*(N) $check/
bad=$(grep -rlaE "$HOME|D:.a.titip|^/\*\* |^// ----" $check || true); [[ -f .relay-key ]] && bad+=$(grep -rlaF -- "$(<.relay-key)" $check || true)
rm -rf "${check:?}"; [[ -z $bad ]] || { echo "this must not be published: $bad"; exit 1; }

rm -rf "${out:?}"; mkdir -p $out $work; mac=Titip-$v-mac.zip; apk=Titip-$v.apk; exe=Titip-$v.exe; rpm=Titip-$v.x86_64.rpm
[[ ! -f $win/Titip.exe ]] || cp $win/Titip.exe $out/$exe
[[ ! -f $win/Titip.rpm ]] || cp $win/Titip.rpm $out/$rpm
/usr/bin/ditto -c -k --keepParent desktop/target/Titip.app $out/$mac
# Phones that got Titip with the old key take the new one because of the lineage.
$tools[1]/apksigner sign --ks $keys/android-old.keystore --ks-pass file:$keys/android-old.pass \
  --next-signer --ks $keys/android.jks --ks-pass file:$keys/android.pass --lineage $keys/android.lineage \
  --rotation-min-sdk-version 33 --v4-signing-enabled false --out $out/$apk android/app/build/outputs/apk/release/app-release.apk
$tools[1]/apksigner verify $out/$apk
file() { jq -n --arg p files/$1 --argjson s $(stat -f %z $out/$1) --arg h $(shasum -a 256 $out/$1 | cut -d' ' -f1) '{path:$p,size:$s,sha256:$h}'; }
printf %s "$(jq -cn --arg v $v --arg n $notes --argjson m "$(file $mac)" --argjson a "$(file $apk)" --argjson w "$([[ -f $out/$exe ]] && file $exe || echo null)" --argjson l "$([[ -f $out/$rpm ]] && file $rpm || echo null)" '{version:$v,notes:$n,files:({mac:$m,android:$a}+if $w then {windows:$w} else {} end+if $l then {linux:$l} else {} end)}')" > $work/data
/usr/bin/openssl dgst -sha256 -sign $keys/update-key.pem -out $work/sig $work/data
jq -n --rawfile d $work/data --arg s "$(base64 < $work/sig)" '{data:$d,sig:$s}' > $out/latest.json
[[ ${3:-} == --dry-run ]] && { echo "Made $out, and published nothing"; exit 0; }

scripts/tests-passed.sh $head "$seen" --wait
git commit -qam "Release $v"; git tag v$v; git push -q origin main v$v
gh release create v$v --repo $repo --title "Titip $v" --notes $notes $out/$mac $out/$apk $out/$exe(N) $out/$rpm(N) $out/latest.json
gh workflow run page.yml --repo $repo --ref main
echo "The page is updated in a minute or two: https://arasyi.github.io/titip/"
