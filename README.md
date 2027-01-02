# <img src="site/icon.png" width="36" alt=""> Titip

Copy on one device, paste on another, on any network.

Titip connects your own computers and phones: Mac, Windows, Fedora Linux and Android.
*Titip* is Indonesian for handing something to someone to carry for you.

**[Website and downloads](https://arasyi.github.io/titip/)** · [User guide](docs/GUIDE.md) · [Protocol](PROTOCOL.md) · [Development](docs/DEVELOPMENT.md)

<picture>
  <source srcset="site/devices-dark.png" media="(prefers-color-scheme: dark)">
  <img src="site/devices-light.png" width="720" alt="The Titip window with a phone and two other computers">
</picture>

## What it does

- **Clipboard:** copy text or a picture on one computer and paste it on the others. On the phone, one tap sends its clipboard.
- **Files:** send files, or browse another device and download from it.
- **Notifications:** see your phone's notifications on your computers, and reply there.
- **One mouse and keyboard:** push the pointer over the edge of the screen to use the computer next to it.
- **Remote control:** use the phone as a touchpad, a keyboard, or a remote for slides and music.
- **Find a phone:** make it ring, even on silent.

You choose what each device may do.

## How it works

Devices on the same network connect directly where they can.
Everything else goes through a relay, a small Cloudflare Worker that you run in your own account. Cloudflare's free plan is enough.
Messages and files are encrypted on your device, so the relay cannot read them.

## Get started

1. [Set up a relay](https://arasyi.github.io/titip/#relay). You do this once, with a few commands.
2. [Install Titip](https://arasyi.github.io/titip/#download) on a computer, choose *Start a new group*, and enter the address and access key of your relay.
3. Choose *Add Device*, and scan or paste the code on your next device.

## About this project

This is a personal project, and it is vibe coded: an AI, Claude, wrote nearly all of the code. A person decided what it should do and tried it on their own devices.

It has many automatic tests, but no security expert has reviewed it. It comes without a warranty or a promise of support.

Titip is under the [MIT licence](LICENSE).
