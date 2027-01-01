# Titip

Clipboard sync and file transfer between your own devices, over any network.
*Titip* is Indonesian for handing something to someone to carry for you.

**This is a personal project, and it is vibe coded:** an AI, Claude, wrote nearly all of the code, and a person decided what it should do and tried it on their own devices.
It has many automatic tests, but no security expert has reviewed it. There is no warranty and no promise of support.

The apps are on <https://arasyi.github.io/titip/>. You need a relay of your own, which the next section sets up. There is no public one.

Devices keep a connection to a small Cloudflare Worker, which forwards messages encrypted end to end.
[PROTOCOL.md](PROTOCOL.md) describes the format.

| Part | Folder | State |
|---|---|---|
| Relay (Cloudflare Worker) | `relay/` | fits in the free plan |
| Mac app and CLI (Rust) | `desktop/` | clipboard with pictures and history, files, browsing, control |
| Android app (Kotlin, Android 13+) | `android/` | clipboard with pictures and history, files, browsing, control |
| Windows app and CLI (Rust) | `desktop/`, `desktop/src/win/` | the same as on the Mac |
| Linux app and CLI (Rust) | `desktop/`, `desktop/src/linux/`, `packaging/` | the same, for Fedora with GNOME |

Each device has its own keys. A pairing code works for one device and expires after five minutes.
Any of your devices can remove another one, for example a lost phone.
A device can also belong to *someone else*: it then does not get your clipboard, and cannot add or remove devices.
What is shared with each device can be changed in its settings, on the Mac and on the phone.
A device that is not part of the shared clipboard shares nothing automatically with any of your devices. Any of them can change this, also for itself.
You can still send your clipboard to a single device, or from one: tap the arrow next to *Send clipboard*. Files and browsing are decided by each device for itself.
A server can hold several independent groups, but a device is in one group only.

## Set up

Choose a name for your relay that nobody guesses, such as `relay-` and some random letters, and use it in place of `<name>`.
The address is made of this name and the name of your Cloudflare account. Strangers cannot read anything or start a group there, but they could use up your free requests.

```sh
cd relay && npm install
npx wrangler login
npx wrangler deploy --name <name>       # prints the relay URL
node -p "crypto.randomBytes(32).toString('hex')"    # makes an access key
npx wrangler secret put RELAY_KEY --name <name>     # paste the key
```

Install Titip on a computer, from the [download page](https://arasyi.github.io/titip/#download) or, on a Mac, with `scripts/install-mac.sh`.
Choose *Start a new group*, and enter the relay URL and the access key.
The scripts that test against a relay read the key from the file `.relay-key` in this folder, which git ignores.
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

To send files from the phone, share them to Titip from any app, or tap *Send file* under a device.
Received files are saved in Downloads.
On the same network a file can have any size. Otherwise it goes through the relay, which takes up to 200 MB. Between two phones it always does.

Files and pictures go directly between two devices when both are on the same network, and through the relay otherwise.
When the internet is down, computers and phones on the same network go on without the relay. Only pairing, removing a device, and anything between two phones have to wait.
Both apps show this for each device and each transfer. *Not connected* means that the device does not answer now. Phones with Android 17 or later, and Macs that have found another computer, ask for a permission first, and *Settings* on the Mac can turn it off.
Two phones always use the relay, because phones do not accept connections.
The Mac listens on a random port, for paired devices only. A firewall must let Titip accept connections.

## Add a computer with Fedora

Install the package from the download page, and open Titip from the apps. It needs GNOME on Wayland, which is the standard in Fedora Workstation.
GNOME has no icons beside the clock, so Titip has none there: it goes on when you close its window, and *Quit* is in its settings.
The clipboard goes over X11, which GNOME keeps the same as the one of Wayland. KDE has its own way, which Titip does not use yet.
Slides, media and the touchpad go through the desktop portal: GNOME asks once, and shows an indicator while it is used. Wayland does not tell which app is in front, so the phone does not show it.
An update asks for your password, because `dnf` installs it. The settings are in `~/.config/Titip`, and the messages in `journalctl --user`.

## Change the address of the relay

A second Worker can lead to the same storage, so that both addresses work while your devices move, one by one:

1. In `relay/second-address.jsonc`, put the name of your first Worker at `script_name`.
2. Run `npx wrangler deploy -c second-address.jsonc --name <new name>`, and set `RELAY_KEY` for it as above.
3. In Titip on a computer, open *Settings*, choose *Change…* under *Server*, and enter the new address. Every device needs version 0.5.3.
   Each device checks that the server there knows the group before it uses it. *Settings* says which devices have not confirmed it yet.
4. When all have, turn the first address off: set `workers_dev` to `false` in `relay/wrangler.jsonc`, and deploy the first Worker again under its name.
   Do not delete it, because it holds the storage.

## The clipboard

What you copy on the Mac goes to the devices that share the clipboard: texts, and pictures of up to 20 MB, such as screenshots.
On the phone, tap *Send clipboard* or the tile, because Android does not let apps read the clipboard in the background. What arrives there can be pasted at once.
Something that a password manager has marked as private is never sent by itself. If you send it from the phone by hand, it stays marked and is not kept.

Both apps keep the last 20 texts and pictures, under *Clipboard* on the Mac and *Clipboard history* on the phone, and the Mac also under *Recent Clips* in its menu.
Each device keeps its own list, on the Mac in `~/Library/Application Support/Titip/clips`. It can be cleared, or turned off in the settings, which also deletes it.
Copying something from the list on the Mac shares it again, like any other copy.

## Browse another device

Each device decides who may browse it, in the settings of the other device:

- On a phone, turn on *Browse files*, and allow *All files access* in the settings page that opens. This shows the whole shared storage.
- On a Mac, turn on *Browse files*, and choose folders to share. Only these can be seen, without hidden files. A folder that holds the settings of your apps, such as your home folder, cannot be shared.

*Read-only* lets the other device look and download, but not add, change or delete anything.

On the Mac, use *Browse* in the Titip window. It shows icons or a list, previews photos and videos, and searches folders.
Double-click opens, and a right-click or the strip at the bottom has the rest: download, rename, copy, move and delete.
Folders can be downloaded too, and files of any size. Files dropped on the window are added to the open folder.

On the phone, tap *Browse* under a device. A tap opens a folder, a preview, or a file, which is first downloaded. Hold an entry to select it.
Whole folders and files of any size can be downloaded, too. They are put into Downloads.

What you delete stays in a trash folder on that device for a week. *Undo* brings it back, and *Empty Trash*, shown at the top level, removes it at once.

## Control slides and music

On the Mac, turn on *Control slides and music* in the settings of the phone. It is off by default.
macOS then asks you to turn on Titip under *Privacy & Security > Accessibility*, because it presses keys for you.
On the phone, tap *Control* under the Mac:

- *Slides* has next, previous, start, resume, black screen, end, and a timer. The volume buttons of the phone change slides too. *Start* begins at the first slide and *Resume* at the current one, in Keynote, PowerPoint and Google Slides.
- *Media* has play, tracks and volume.

The keys go to the app in front, which the phone shows at the top.

macOS ties this permission to the signature of the app. Run `scripts/signing-cert.sh` once to make a certificate for Titip in your keychain, which `scripts/install-mac.sh` then uses, so the permission stays when you install a new build.
Without it, macOS asks again after every update.

*Touchpad* moves the pointer, clicks, scrolls, drags and types. What you type arrives letter by letter, and Enter presses Return.
The row above the keyboard has arrows and other keys. *Ctrl*, *Cmd*, *Option* and *Shift* apply to the next key or click, for example Ctrl and C; tap one twice to keep it on. Shortcuts go by the keys of an American keyboard. It needs *Touchpad and keyboard* in the settings of the phone on the Mac, which is separate because it allows everything that you can do there.
On the local network it follows the finger closely. Through Cloudflare it lags behind a little.

## Use one mouse and keyboard for several computers

1. On the computer that is controlled, open the other one in Titip, and turn on *Mouse & Keyboard* under *What it may do on this computer*. On a Mac, also allow Titip under *Accessibility* when it asks.
2. On the computer with the mouse, open *Mouse & Keyboard* in Titip, and click the place in the picture where the other computer stands. A Mac needs *Accessibility* for this, too. On Linux, the desktop asks with a window.

Push the pointer against that edge of the screen to go over, and push it back to return. Ctrl, Alt and Esc together (⌃⌥⎋ on a Mac) always bring it back.

To stop for a while, turn it off on the same page or under *Share Mouse & Keyboard* in the menu of Titip's icon. It keeps its position and its speed. With several computers, *Pause Sharing* in both places stops all of them, and later goes on with the same ones.
Several computers can share the mouse at the same time if they are on different sides. Of those on the same side, such as one at home and one at work, only one is on.

Both computers have to be on the same network, because the relay would be too slow. For both directions, do this on both.

Between a Mac and Windows, Command and Ctrl are swapped, so ⌘C copies on Windows and Ctrl+C on the Mac. The Windows key is then ⌃. This can be turned off on the same page.
Titip watches the mouse only while the other computer is connected, and the keys only while the pointer is there.

What does not work: programs on Windows that run as administrator, and its sign-in screen.

On Linux, this needs GNOME or another desktop with the portals *InputCapture* and *RemoteDesktop*. GNOME 50 cannot remember that Titip may share its mouse, so it asks again after each start of Titip. It does remember that another computer may control it. While that one does, do not move the mouse of the Linux computer itself: the pointer would then come back at the wrong place. Super, Shift and Esc together also bring the mouse back there.

## Find a phone

Open the phone's page under *Devices* on the Mac and choose *Ring*, or its settings on another phone. It rings and vibrates for a minute, as loud as an alarm, even if it is on silent.
It needs a connection. *Do Not Disturb* can still silence it, if alarms are not allowed there. Phones of somebody else do not ring.

## Phone notifications on a computer

On the phone, open the computer's settings and turn on *Show them on this computer*. Android then asks whether Titip may read notifications.
They appear as notifications of that computer, with the buttons of the app, and can be answered there. GNOME has no field for an answer, so *Reply* opens one in Titip.
Dismissing one removes it in both places. With several phones, the page in Titip can show those of one phone only.

*Choose apps* lists every app on the phone, so you can leave some out before they have shown anything. The switch at the top decides about all others.
Silent and ongoing notifications stay on the phone, and so does everything while *Do Not Disturb* is on. Computers of somebody else get none.
The text is encrypted on the way like everything else.
After a restart, the computer asks the phone what it still shows.
Both apps also show how full the batteries of your other devices are.

## Updates and releases

The apps look for a new version once a day and ask before they install it. This can be turned off in the settings on the Mac, and on the phone.
The downloads are on <https://arasyi.github.io/titip/>.

To make a release, commit your work on `main` and run:

```sh
scripts/release.sh 0.2.0 "What is new, in a sentence."
```

It tests, builds and signs both apps here, and publishes them. With `--dry-run` at the end, it leaves the files in `dist` and publishes nothing.
The keys are not in this repository and not on GitHub. **Keep a backup of the folder `~/.titip-release`**: without it, installed apps cannot be updated any more.

| File | Use |
|---|---|
| `update-key.pem` | Signs the announcement of a release. The apps refuse any other. |
| `android.jks`, `android.pass` | Sign the Android app. |
| `android.lineage`, `android-old.*` | Let phones move from the first, temporary key to the new one. |

The Mac app is signed with *Titip Signing* from the login keychain. If that is lost, `scripts/signing-cert.sh` makes a new one, and macOS asks for the permissions again.

## Test

```sh
(cd relay && npm run check && npm test)
(cd desktop && cargo test && cargo build)
scripts/e2e.sh                         # private pasteboard, not your clipboard
scripts/e2e-clips.sh                   # pictures and the history; the same
scripts/e2e-lan.sh                     # two computers on one network
scripts/e2e-large.sh                   # files that are too large for the relay
scripts/e2e-outage.sh                  # the same without internet
                                       # e2e-linux.sh and e2e-windows.sh run on GitHub
(cd android && ./gradlew testDebugUnitTest)
scripts/e2e-android.sh <relay URL>     # emulator only, clears the app's data
scripts/e2e-browse.sh <relay URL>      # the same
scripts/e2e-folder.sh <relay URL>      # the same
scripts/e2e-fetch.sh <relay URL>       # the same, for folders that the phone downloads
                                       # TITIP_LAN=off tests without the local network
scripts/e2e-image.sh <relay URL>       # pictures and the history on the phone
scripts/e2e-routes.sh <relay URL>      # two emulators with different routes
scripts/e2e-move.sh                   # the relay gets another address, and the devices follow
scripts/e2e-move-android.sh           # the same with a phone; needs the debug build
scripts/e2e-guests.sh                 # what somebody else's device gets, without a phone
scripts/e2e-perms.sh <relay URL>      # the same on an emulator
scripts/e2e-explore.sh <relay URL>     # browses a computer from the phone
scripts/e2e-control.sh <relay URL>     # controls a computer; the keys go to a file
scripts/e2e-phones.sh                 # notifications of two phones on one computer
scripts/e2e-notes.sh <relay URL>       # notifications of the emulator on this computer, without showing any
scripts/e2e-ring.sh <relay URL>        # lets the emulator ring, and shows its battery
scripts/e2e-cutoff.sh <relay URL> <folder> [mobile]   # no internet, or only mobile data, on the same network
scripts/e2e-direct.sh <relay URL>      # loses the local network in the middle of a transfer
scripts/e2e-large-android.sh <relay URL>   # files that are too large for the relay
```

## Licence

[MIT](LICENSE)
