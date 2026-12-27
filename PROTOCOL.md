# Titip protocol, version 1

A *group* is a set of devices that share one random 32-byte secret.
The relay forwards encrypted messages between the devices of a group and cannot read them.

## Keys

HKDF-SHA256 with the group secret as input key, an empty salt, and these `info` strings:

| info | length | use |
|---|---|---|
| `titip/v1/room` | 16 | room id, lowercase hex |
| `titip/v1/auth` | 32 | room token, lowercase hex |
| `titip/v1/enc` | 32 | AES-256-GCM key |

Pairing string (shown as a QR code): `titip://pair?relay=<url-encoded https URL>&key=<relay key>&secret=<base64url, no padding>`.
Anyone who has it can read the group's messages.

## Connecting

`GET /v1/rooms/<room>/ws?device=<device id>` as a WebSocket upgrade, with headers:

- `X-Relay-Key`: admission key for the whole relay (the `RELAY_KEY` Worker secret).
- `Authorization: Bearer <room token>`: the first connection to a room fixes its token.

A device id is 16 lowercase hex characters, random per installation.
A new connection replaces an older one from the same device.
Clients keep the connection alive with WebSocket protocol pings.

## Frames (JSON text)

Client to relay:

`{"t":"msg","id":"<32 hex>","slot":"clip","ttl":3600,"body":"<base64>"}`

- `slot` (optional): the relay stores the message until `ttl` seconds pass. A newer message replaces the stored one in the same slot.
- Without `slot` the message is only forwarded to devices that are connected now.

Relay to client:

- `{"t":"ack","id":"..."}`: accepted. Clients resend a slot message until it is acknowledged.
- `{"t":"msg","id":"...","from":"<device id>","body":"..."}`: sent live, and again on connect for stored messages the device has not sent itself. Clients drop ids they have already seen.
- `{"t":"err","id":"...","code":"..."}`: rejected, do not resend.

## Body

base64 (standard, padded) of `nonce (12) || AES-256-GCM ciphertext and tag`.
Additional data is the ASCII string `v1|<id>|<sender device id>`.
The plaintext is JSON: `{"kind":"clip","ts":<unix ms>,"text":"..."}`.
Receivers drop clips older than one hour, and unknown kinds.
Clipboard text is limited to 256 KiB of UTF-8.
