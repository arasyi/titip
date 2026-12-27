# Titip

Clipboard sync and file transfer between your own devices, over any network.
*Titip* is Indonesian for handing something to someone to carry for you.

Devices keep a connection to a small Cloudflare Worker, which forwards messages encrypted end to end.
[PROTOCOL.md](PROTOCOL.md) describes the format.

| Part | Folder | State |
|---|---|---|
| Relay (Cloudflare Worker) | `relay/` | deployed |
| Mac app and CLI (Rust) | `desktop/` | text clipboard, files |
| Android app (Kotlin, Android 13+) | `android/` | text clipboard, files, browsing |
| Presentation control, Windows, Linux | | planned, in that order |

Each device has its own keys. A pairing code works for one device and expires after five minutes.
Any of your devices can remove another one, for example a lost phone.
A device can also belong to *someone else*: it then does not get your clipboard, and cannot add or remove devices.
What is shared with each device can be changed in its settings, on the Mac and on the phone.
A device that is not part of the shared clipboard shares no copied text automatically with any of your devices. Any of them can change this, also for itself.
You can still send your clipboard to a single device, or from one: *Send* in the settings of a device. Files and browsing are decided by each device for itself.
A server can hold several independent groups, but a device is in one group only.

## Set up

```sh
cd relay && npm install
npx wrangler login
npx wrangler deploy                     # prints the relay URL
openssl rand -hex 32 > ../.relay-key    # ignored by git
npx wrangler secret put RELAY_KEY < ../.relay-key

cd .. && scripts/install-mac.sh
```

Titip opens its window. Choose *Start a new group*, and enter the relay URL and the content of `.relay-key`.
Only this first device needs them. Every other device gets the address from the pairing code.

This device's private key is stored in `~/Library/Application Support/Titip/config.json`, readable only by your user.
The log is `~/Library/Logs/Titip.log`.
The same program is also a command line tool: `~/Applications/Titip.app/Contents/MacOS/titip help`.

## Add a phone

```sh
export JAVA_HOME=/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home
echo sdk.dir=/opt/homebrew/share/android-commandlinetools > android/local.properties
(cd android && ./gradlew assembleRelease)
adb install --user 0 -r android/app/build/outputs/apk/release/app-release.apk
```

`--user 0` keeps a second copy out of Samsung's Dual Messenger profile.

On the Mac choose *Add Device* in the Titip window. Then scan the code in the phone app.
Then allow running in the background, and add the Quick Settings tile.

To send files from the phone, share them to Titip from any app, or tap the file button next to a device.
Received files are saved in Downloads.

Files go directly between the phone and the Mac when both are on the same network, and through the relay otherwise.
Both apps show this for each device and each transfer. *Not connected* means that the device does not answer now. Phones with Android 17 or later ask for a permission first, and *Settings* on the Mac can turn it off.
The Mac listens on a random port, for paired devices only. A firewall must let Titip accept connections.

## Browse the phone from the Mac

On the phone, turn on the computer under *File access*, and allow *All files access* in the settings page that opens.
Then use *Browse Phone* in the Titip window. It shows icons or a list, previews photos and videos, and searches folders.
Double-click opens, and a right-click or the strip at the bottom has the rest: download, rename, copy, move and delete.
Folders can be downloaded too, and files of any size.
Files dropped on the window are added to the open folder.
What you delete stays in a trash folder on the phone for a week. *Undo* brings it back, and *Empty Trash*, shown at the top level of the phone, removes it at once.
It works over any network and does not need adb.
Every computer is allowed separately, and can then read and change everything in the phone's shared storage.

The APK is signed with this computer's `~/.android/debug.keystore`.
Without that file, updates need the app to be uninstalled and paired again.

## Test

```sh
(cd relay && npm run check && npm test)
(cd desktop && cargo test && cargo build)
scripts/e2e.sh                         # private pasteboard, not your clipboard
(cd android && ./gradlew testDebugUnitTest)
scripts/e2e-android.sh <relay URL>     # emulator only, clears the app's data
scripts/e2e-browse.sh <relay URL>      # the same
scripts/e2e-folder.sh <relay URL>      # the same
                                       # TITIP_LAN=off tests without the local network
scripts/e2e-routes.sh <relay URL>      # two emulators with different routes
scripts/e2e-guests.sh                 # what somebody else's device gets, without a phone
scripts/e2e-perms.sh <relay URL>      # the same on an emulator
scripts/e2e-direct.sh <relay URL>      # loses the local network in the middle of a transfer
```
