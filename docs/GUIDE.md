# User guide

To install Titip and set up a relay, follow the [website](https://arasyi.github.io/titip/). This guide covers what comes after that.

- [Devices](#devices)
- [Clipboard](#clipboard)
- [Files](#files)
- [Browse another device](#browse-another-device)
- [Phone notifications](#phone-notifications)
- [One mouse and keyboard](#one-mouse-and-keyboard)
- [Use the phone as a remote](#use-the-phone-as-a-remote)
- [Find a phone](#find-a-phone)
- [Fedora](#fedora)
- [Connection problems](#connection-problems)
- [Change the address of the relay](#change-the-address-of-the-relay)
- [Settings and logs](#settings-and-logs)

## Devices

To add a device, choose *Add Device* on a computer, and scan or paste the code on the new device. A code works once and expires after five minutes.

On a phone, also let Titip run in the background, and add its Quick Settings tile.

Open a device in Titip to choose what you share with it. You can remove any of your devices from any other one, for example when you lose a phone.

If a device belongs to someone else, say so when you add it. It then gets neither your clipboard nor your notifications, and cannot add or remove devices.

## Clipboard

What you copy on a computer goes to all devices that share the clipboard. That includes pictures of up to 20 MB, such as screenshots.

Android does not let apps read the clipboard in the background. To send from a phone, tap *Send clipboard* or the Quick Settings tile. What arrives on the phone is ready to paste.

To send to one device only, use the arrow next to the button. This also works for devices that do not share the clipboard.

Titip never sends by itself what a password manager has marked as private.

Each device keeps its last 20 texts and pictures, under *Clipboard* on a computer and *Clipboard history* on a phone. You can clear this list, or turn it off in the settings.

## Files

Choose *Send File…* next to a device. On a phone, you can also share files to Titip from any app. Received files are in Downloads.

| Between | Way | Largest file |
|---|---|---|
| Devices on the same network, at least one of them a computer | direct | no limit |
| Devices on different networks | relay | 200 MB |
| Two phones | relay | 200 MB |

## Browse another device

Each device decides who may browse it. On the device whose files you want to see, open the settings of the other device and turn on browsing:

- **On a computer,** choose the folders to share, in Titip's *Settings*. Other folders and hidden files stay out of sight. To show a device only some of them, set *Folders* on its page to *Only some*. You cannot share a folder that holds the settings of your apps, such as your home folder.
- **On a phone,** also allow *All files access* when Android asks. This shares the whole storage.

*Read-only* lets the other device look and download, but not change anything.

Then choose *Browse* next to the device. You can preview, download, rename, copy, move and delete, and download whole folders. On a computer, drop files on the window to add them. On a phone, hold an entry to select it.

Deleted files stay in a trash folder on that device for a week. *Empty Trash*, at the top level, removes them at once.

## Phone notifications

On the phone, open the settings of the computer and turn on *Show them on this computer*. Android asks whether Titip may read notifications.

They appear as normal notifications of the computer, with the buttons of the app. If you dismiss one, it goes away on both devices.

With *Choose apps* in the settings of the phone, you can leave out some apps. Silent and ongoing notifications never leave the phone, and nothing is sent while *Do Not Disturb* is on.

## One mouse and keyboard

Both computers must be on the same network.

1. On the computer you want to control, open the other one in Titip and turn on *Mouse & Keyboard*.
2. On the computer with the mouse, open the *Mouse & Keyboard* page and click the place where the other computer stands.

Push the pointer against that edge of the screen to go over, and push it back to return. To use it the other way round too, do the same with the computers swapped.

**If the pointer is stuck,** press Ctrl+Alt+Esc (⌃⌥⎋ on a Mac) to bring it back.

**To stop for a while,** turn the computer off on that page or in the menu of Titip's icon. It keeps its place. With several computers, *Pause Sharing* stops all of them at once.

**Keys:** between a Mac and a PC, Command and Ctrl are swapped, so ⌘C on the Mac copies on the PC. You can turn this off on the same page.

Permissions and limits:

- A Mac needs the *Accessibility* permission, both to control and to be controlled.
- Windows does not allow it in programs that run as administrator, or on the sign-in screen.
- Linux needs GNOME, or another desktop with the portals *InputCapture* and *RemoteDesktop*. GNOME 50 asks again after each start of Titip before it shares its own mouse.
- While a Linux computer is controlled, do not move its own mouse. The pointer would come back at the wrong place.

## Use the phone as a remote

On the computer, open the settings of the phone and allow what you need. Both are off at first:

- *Control slides and music* allows the pages *Slides* and *Media*.
- *Touchpad and keyboard* allows everything that you can do at that computer.

A Mac also asks for the *Accessibility* permission. Then tap *Control* next to the computer on the phone.

**Slides:** *Start* begins at the first slide and *Resume* at the current one. The volume buttons change slides too. This works with PowerPoint, Keynote and Google Slides.

**Touchpad:** the button between *Left* and *Right* opens the keyboard, with arrows and other special keys above it. *Ctrl*, *Cmd*, *Option* and *Shift* apply to the next key or click. Tap one twice to keep it on.

Keys go to the app in front.

## Find a phone

Open the phone in Titip and choose *Ring*. It rings as loud as an alarm for a minute, even on silent. It has to be connected, and *Do Not Disturb* can still silence it if it does not allow alarms.

## Fedora

Titip needs GNOME on Wayland, the standard in Fedora Workstation. KDE is not supported yet.

GNOME has no icons beside the clock, so Titip has none there. It keeps running when you close its window. *Quit* is in its settings.

An update asks for your password, because `dnf` installs it.

## Connection problems

Each device shows how it is connected: over the local network or through Cloudflare. *Not connected* means that it does not answer now.

If two devices on the same network do not connect directly:

- Let Titip accept connections in the firewall of the computer.
- Allow access to the local network when macOS or Android asks.
- Check for a VPN, or a guest Wi-Fi that keeps devices apart.

Without internet, devices on the same network go on working. Only pairing, removing a device, and anything between two phones have to wait.

## Change the address of the relay

Do this if strangers use up your free requests. A second Worker leads to the same storage, and both addresses work while your devices move. Every device needs Titip 0.5.3 or newer.

1. In `relay/second-address.jsonc`, set `script_name` to the name of your first Worker.
2. In the folder `relay`, run `npx wrangler deploy -c second-address.jsonc --name <new name>`.
3. Give it the same access key: `npx wrangler secret put RELAY_KEY --name <new name>`.
4. In Titip on a computer, open *Settings*, choose *Change…* under *Server*, and enter the new address. *Settings* shows which devices have not moved yet.
5. When all have moved, set `workers_dev` to `false` in `relay/wrangler.jsonc`, and deploy the first Worker again under its own name.

**Do not delete the first Worker.** It holds the storage.

## Settings and logs

| | Settings | Log |
|---|---|---|
| Mac | `~/Library/Application Support/Titip` | `~/Library/Logs/Titip.log` |
| Windows | `%APPDATA%\Titip` | `%APPDATA%\Titip\Titip.log` |
| Fedora | `~/.config/Titip` | `journalctl --user` |

The settings contain the private key of the device. Do not share that folder.

Titip looks for updates once a day and asks before it installs one. You can turn this off in the settings.
