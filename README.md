# Titip

Clipboard sync between your own devices, over any network.
*Titip* is Indonesian for handing something to someone to carry for you.

Devices keep a connection to a small Cloudflare Worker, which forwards messages encrypted end to end.
[PROTOCOL.md](PROTOCOL.md) describes the format.

| Part | Folder | State |
|---|---|---|
| Relay (Cloudflare Worker) | `relay/` | works locally, not deployed |
| Mac menu bar app and CLI (Rust) | `desktop/` | text clipboard |
| Android app (Kotlin) | `android/` | not started |
| Presentation control, files, Windows, Linux | | planned, in that order |

## Set up

```sh
cd relay && npm install
npx wrangler login
npx wrangler deploy                     # prints the relay URL
openssl rand -hex 32 > ../.relay-key    # ignored by git
npx wrangler secret put RELAY_KEY < ../.relay-key

cd .. && scripts/install-mac.sh --build-only
desktop/target/Titip.app/Contents/MacOS/titip init https://<relay URL> < .relay-key
scripts/install-mac.sh
```

The group secret is stored in `~/Library/Application Support/Titip/config.json`, readable only by your user.
The log is `~/Library/Logs/Titip.log`.

## Test

```sh
(cd relay && npm run check && npm test)
(cd desktop && cargo test && cargo build)
scripts/e2e.sh    # uses a private pasteboard, not your clipboard
```
