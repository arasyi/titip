# Development

| Folder | Content |
|---|---|
| `relay/` | The relay, a Cloudflare Worker in TypeScript |
| `desktop/` | The app for Mac, Windows and Linux, and its command line tool, in Rust |
| `android/` | The Android app, in Kotlin |
| `packaging/` | The Fedora package |
| `site/` | The website |
| `scripts/` | Builds, releases and end-to-end checks |

[PROTOCOL.md](../PROTOCOL.md) describes the messages and the encryption. `test-vectors.json` makes sure that the Rust and the Kotlin code agree on them.

## Build

**Mac:** this builds the app, installs it in `~/Applications` and starts it.

```sh
scripts/signing-cert.sh    # once
scripts/install-mac.sh
```

The first script makes a certificate in your keychain. Without it, macOS asks for the permissions again after every build.

**Android:** this needs JDK 21 and the Android SDK, with its path in `android/local.properties`.

```sh
cd android && ./gradlew assembleRelease
```

**Windows and Linux:** GitHub builds these, in the workflows `windows.yml` and `linux.yml`. To build on such a computer, use `scripts/build-windows.sh <version>` in Git Bash, or `scripts/build-linux.sh <version>` on Fedora.

The app is also a command line tool. On a Mac:

```sh
~/Applications/Titip.app/Contents/MacOS/titip help
```

## Test

```sh
(cd relay && npm run check && npm test)
(cd desktop && cargo test && cargo build)
(cd android && ./gradlew testDebugUnitTest)
```

The end-to-end checks are `scripts/e2e*.sh`. Each one says at its top what it checks and how to run it. There are three kinds:

- **Computers only,** such as `e2e.sh`, `e2e-lan.sh` and `e2e-mouse.sh`. They start a relay on this computer, and use a clipboard of their own.
- **With a phone,** such as `e2e-android.sh` and `e2e-notes.sh`. Most need the address of a relay, and its access key in the file `.relay-key`, which git ignores. **Use an emulator only,** because they delete the data of the app.
- **On GitHub only:** `e2e-windows.sh`, `e2e-mouse-windows.sh` and `e2e-linux.sh`. They use the real mouse and keyboard, or change the system.

## Release

Commit and push your work on `main`, then run:

```sh
scripts/release.sh 1.2.3 "What is new, in a sentence."
```

This tests, builds, signs and publishes all apps, and updates the website. With `--dry-run` at the end, it publishes nothing and leaves the files in `dist`. The top of the script explains the other options.

The keys are in `~/.titip-release`, never in this repository. **Keep a backup of that folder.** Without it, installed apps cannot be updated any more.

| File | Use |
|---|---|
| `update-key.pem` | Signs the announcement of a release. The apps refuse any other. |
| `android.jks`, `android.pass` | Sign the Android app. |
| `android.lineage`, `android-old.*` | Let phones move from the first, temporary key to the new one. |

The Mac app is signed with the certificate *Titip Signing* in the login keychain. If it is lost, `scripts/signing-cert.sh` makes a new one, and macOS asks for the permissions again.
