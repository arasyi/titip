# Titip protocol, version 2

A *group* is a set of devices that sync with each other, listed in a *roster* that every member keeps.
Each device has its own X25519 key pair and its own relay token.
The relay forwards encrypted messages between members and cannot read them.

## Cryptography

- Keys, tokens and invites are 32 random bytes. Public keys, private keys and invites are written as base64url without padding, tokens as lowercase hex.
- Device ids are 16 and room ids 32 random lowercase hex characters.
- `KDF(secret, info)` is HKDF-SHA256 with an empty salt and 32 bytes of output.
- `SEAL(key, aad, text)` is base64 of `nonce (12) || AES-256-GCM ciphertext and tag`, with a random nonce.
- The pair key of two devices is `KDF(X25519(own private, other public), "titip/v2/pair")`.

## Connecting

`GET /v1/rooms/<room>/ws?device=<device id>` as a WebSocket upgrade, with `Authorization: Bearer <device token>`, and:

- `X-Relay-Key: <RELAY_KEY Worker secret>` to create the room. The connecting device becomes its first member.
- `X-Invite: <invite token>` to register as a new device. An invite works for one device.

Unknown devices get status 401.
A new connection replaces an older one from the same device.
Clients keep the connection alive with WebSocket protocol pings.
The text frame `ping` is answered with `pong`, for clients that need to check the connection at once.
A close frame means the connection is over: do not wait for TCP to end.
Close code 4001 means the device was removed.

## Frames (JSON text)

Client to relay. Each has a random `id` (32 hex) and is answered with `{"t":"ack","id":...}` or `{"t":"err","id":...,"code":...}`:

| Frame | Meaning |
|---|---|
| `{"t":"msg","body":...,"keys":{<device>:<key>},"slot":...,"ttl":<s>}` | Deliver `body` to the devices in `keys`. With `slot`, also store it for `ttl` seconds, replacing the stored message in that slot. Without `slot`, only devices connected now get it. |
| `{"t":"invite","hash":<SHA-256 of the invite token, hex>,"ttl":<s>}` | Allow one new device. Replaces the previous invite and forgets devices that were never approved. |
| `{"t":"approve","device":...}` | Make a registered device a member. |
| `{"t":"remove","device":...}` | Disconnect and forget a device, and delete what it stored. |

A device that is not approved yet can only send messages without a slot.

Relay to client: `{"t":"msg","id":...,"from":<device>,"body":...,"key":<this device's entry in keys>}`, live and again on connect for stored messages.
Clients drop ids they have already seen.

## Messages

The sender picks a random content key for each message:

- `body = SEAL(content key, "v2|<id>|<from>", JSON)`
- `keys[<to>] = SEAL(pair key, "v2|<id>|<from>|<to>", content key)`

Receivers ignore senders that are not in their roster. The JSON is one of:

- `{"kind":"clip","ts":<unix ms>,"text":...}`, slot `clip`, one hour. Receivers drop older clips. Text is limited to 256 KiB of UTF-8.
- `{"kind":"roster","v":<n>,"devices":[{"id":...,"name":...,"pub":...}]}`, slot `roster-<sender>`, 90 days. Receivers adopt it if `v` is higher than their own.

- `{"kind":"file","file":<file id>,"name":...,"size":<bytes>,"key":<file key>}`, slot `file-<first 27 characters of the file id>`, 24 hours. With `"dir":<path>`, a phone saves it in that folder if the sender may browse it, and otherwise in Downloads.
- The messages under "Browsing", without a slot.

## Files

Files go over HTTPS, at `/v1/rooms/<room>/files/<file id>?device=<device id>` with the same `Authorization` header.
The file id is 32 random hex characters, and the file key is 32 random bytes in base64url.
A file is cut into chunks of 1 MiB, and chunk `n` is sent as the raw bytes `nonce || AES-256-GCM ciphertext and tag`, with additional data `v2|file|<file id>|<n>`.
An empty file has one empty chunk.

1. The sender announces the size and the recipients: `POST` with `{"to":[<device>...],"size":<bytes>}`. Status 413 means larger than 200 MiB, 507 that more than 1 GiB would be waiting.
2. It uploads each chunk with `PUT .../<file id>/<n>`, then sends the `file` message.
3. Each recipient fetches the chunks with `GET .../<file id>/<n>`, checks the total size, and confirms with `DELETE .../<file id>`.

The relay deletes the file once every recipient has confirmed, when the sender deletes it, or after 24 hours.
Status 404 means it is gone.

## Browsing

A phone can let chosen devices see its shared storage.
Paths are relative to it, with `/` between the parts, and `""` is the storage itself.
Anything that resolves to a place outside is refused, and names that start with a dot are left out.
These messages go to one device and are not stored, so a device that is offline never sees them.

| Message | Meaning |
|---|---|
| `{"kind":"browse","req":<32 hex>,"path":...,"sort":"name" or "time","from":<n>}` | List a folder, starting with entry `n`. |
| `{"kind":"listing","req":...,"total":<n>,"entries":[{"name","dir","size","time"}],"places":[[<name>,<path>]]}` | At most 1000 entries, folders first. `places` are shortcuts. With `error`, a text for the user, nothing else is set. |
| `{"kind":"fetch","file":<new file id>,"path":...}` | Send a file. It is uploaded under this id and announced with a `file` message. |
| `{"kind":"progress","files":{<file id>:<bytes uploaded>}}` | Sent every two seconds until the files are uploaded, also while they wait. |
| `{"kind":"refused","file":...,"error":...}` | The file will not come. |

Devices that do not share files answer with an error.

## Pairing

1. A member makes an invite and registers `hex(KDF(invite, "titip/v2/invite-token"))` with the relay.
2. It shows `titip://pair?relay=<URL>&room=...&device=<own id>&pub=<own public key>&invite=...` as a QR code, valid for five minutes.
3. The new device connects with the invite token. Until it gets a roster it repeats this message to the member: `keys = {<member>: "join"}`, `body = SEAL(KDF(invite, "titip/v2/invite-key"), "v2|<id>|<from>", {"kind":"join","name":...,"pub":...})`.
4. The member approves it and sends everyone a roster that includes it.

## Removing a device

A member sends `remove` to the relay, and everyone else a roster without the device.
The relay stops serving the device at once, and members stop encrypting for it when they get the roster.
Any member can do this, so remove a lost device before someone else can use it.
