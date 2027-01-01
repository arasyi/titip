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
Clients keep the connection alive with WebSocket protocol pings. Phones send the text frame `ping` instead, and only after 4 minutes without any message, because each one keeps the mobile radio on for seconds.
The text frame `ping` is answered with `pong`, for clients that need to check the connection at once.
After connecting, the `pong` follows all stored messages. Clients wait for it before they send a clipboard text, so that they know the newest roster.
A close frame means the connection is over: do not wait for TCP to end.
Close code 4001 means the device was removed.

## Frames (JSON text)

Client to relay. Each has a random `id` (32 hex) and is answered with `{"t":"ack","id":...}` or `{"t":"err","id":...,"code":...}`:

| Frame | Meaning |
|---|---|
| `{"t":"msg","body":...,"keys":{<device>:<key>},"slot":...,"ttl":<s>}` | Deliver `body` to the devices in `keys`. With `slot`, also store it for `ttl` seconds, replacing the stored message in that slot. Without `slot`, only devices connected now get it. |
| `{"t":"invite","hash":<SHA-256 of the invite token, hex>,"ttl":<s>}` | Allow one new device. Replaces the previous invite and forgets devices that were never approved. |
| `{"t":"approve","device":...,"guest":<bool>,"clip":<bool>}` | Make a registered device a member, or change its role. With `"clip":false`, a stored text that waits for it is withdrawn. |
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
  With `"one":true`, slot `one-<first 13 characters of the sender>-<and of the receiver>`, it was sent to one device by hand. Receivers take it from any device that is not a guest, also without the shared clipboard.
  With `"secret":true`, it was marked as private where it was copied: receivers keep it in no history, and mark it as private, too.
- `{"kind":"image",...}`, a picture for the clipboard. See *Pictures on the clipboard*.
- `{"kind":"roster","v":<n>,"devices":[{"id":...,"name":...,"pub":...,"guest":<bool>,"clip":<bool>,"rev":<n>}],"removed":[<device id>]}`, slot `roster-<sender>`, 90 days. See *Changing the roster*.

- `{"kind":"file","file":<file id>,"name":...,"size":<bytes>,"key":<file key>}`, slot `file-<first 27 characters of the file id>`, 24 hours. With `"dir":<path>`, the receiver saves it in that folder if the sender may change its files, and otherwise where it saves other files.
- `{"kind":"relay","url":<https URL>}`, slot `relay`, 90 days: the relay has another address now. Ignored if it comes from a guest.
  The receiver first asks there for a file that does not exist. Only a server that knows the device answers `404` and `no such file`, and only then it uses the address.
- The messages under "Browsing", without a slot.

## Files

Files go over HTTPS, at `/v1/rooms/<room>/files/<file id>?device=<device id>` with the same `Authorization` header.
The file id is 32 random hex characters, and the file key is 32 random bytes in base64url.
A file is cut into chunks of 1 MiB, and chunk `n` is sent as the raw bytes `nonce || AES-256-GCM ciphertext and tag`, with additional data `v2|file|<file id>|<n>`.
An empty file has one empty chunk.

1. The sender announces the size and the recipients: `POST` with `{"to":[<device>...],"size":<bytes>}`. Status 413 means larger than 200 MiB, 507 that more than 1 GiB would be waiting.
2. It uploads each chunk with `PUT .../<file id>/<n>`, then sends the `file` message. If the answer to `POST` was `early`, it can send the message before the chunks. It does not do that for pictures and for files of up to 3 chunks.
3. Each recipient fetches the chunks with `GET .../<file id>/<n>`, checks the total size, and confirms with `DELETE .../<file id>`.

Both sides begin with 3 chunks at once, and go up to 8 while each takes less than 1.5 seconds.

A chunk that is not there yet is held for up to 8 seconds until it arrives. Then the answer is status 503 with `not here yet`, and the recipient asks again.
When nothing has arrived for 3 minutes, the relay deletes the unfinished file.
Status 410 for a `PUT` means that every recipient has confirmed the file already, for example because it had come directly, so the rest is not needed.

The relay deletes the file once every recipient has confirmed, when the sender deletes it, or after 24 hours.
Status 404 means it is gone.
`DELETE` also stops the relay from announcing the file to that device again.

## Files on the local network

A computer can serve the same requests itself, over plain HTTP, so that files do not have to pass the relay.
The chunks are encrypted in the same way.

- `{"kind":"lan","urls":["http://<address>:<port>"]}`, slot `lan-<sender>`, 24 hours, says where. No URLs means nowhere.
- Requests have `Authorization: Bearer hex(KDF(pair key, "titip/v2/lan|<method>|<path after /files/>"))`.
- `GET .../files/ping/<nonce>` is answered with `hex(KDF(pair key, "titip/v2/lan|PONG|<nonce>"))`, which shows that it is the right computer.

A device that sends to one computer first tries to reach it.
If that works it uploads there, and the `file` message has `"lan":true`. The computer then confirms to the relay, too.

A computer that sends a file first offers it with `{"kind":"offer",...}`, which has the fields of a `file` message but no slot.
The other device fetches it and answers `{"kind":"offered","file":...,"ok":<bool>}`.
Without that, or when nothing happens for 4 seconds before or 12 seconds during the transfer, the file goes through the relay under the same id.
Receivers therefore remember the ids of files they have saved.

A file larger than 200 MiB only goes these two ways, never through the relay, and to each recipient by itself.
There the sender waits 10 seconds for the start and 80 seconds during the transfer, and both sides repeat a request for about a minute.
A computer accepts such an upload only from devices whose files it takes. Versions before 0.4.7 refuse it with status 413.
A sender that cancels no longer serves the file, or deletes what it has uploaded.

Two computers can do both, so one open direction is enough: a computer whose offer to a single device was not taken tries to upload there before it uses the relay.
Addresses are only used if they are in a private network.

A phone also sends its finished `answer` messages there, if it has reached the computer within the last 30 seconds:
`POST .../files/message/<id>` with `{"body":...,"key":...}` as the relay would deliver them. If that fails, it sends the same message through the relay.
A device that asks a computer does so with `POST .../files/ask/<id>`, with the same body, and gets the sealed answer as `{"id":...,"body":...,"key":...}`.
If that fails, or takes more than 10 seconds, it asks the same question through the relay.
Questions to a phone go through the relay, because phones do not accept connections, or through the request described next.

## Without internet

Devices on the same network go on without the relay. They remember the last addresses of the computers, and a computer uses the same port again after a restart.

A phone keeps one request open at every computer it can reach: `POST .../files/link/<nonce>` with `{"online":<bool>,"told":<bool or null>,"got":[<id>...]}`.
`online` says whether the phone reaches the relay, `told` is what the computer last said about itself, and `got` confirms messages from earlier answers.
The computer answers `{"online":<bool>,"messages":[{"id":...,"from":...,"body":...,"key":...}]}` as soon as it has a message or its `online` differs from `told`, and otherwise after 240 seconds, or 25 if one of the two is offline.
It repeats messages until they are confirmed. The phone then asks again at once. A newer request ends the older one with status 409.

Any message can be brought to a computer with `POST .../files/deliver/<id>`, with the same body as for `message`. (Older versions refuse this, and only take answers as a `message`.)

Messages are the same as for the relay, with the same id, so receivers ignore the second one if both ways work. A device sends one directly, too, when

- it does not reach the relay itself,
- the other device has said that it does not, or has delivered something directly in the last minute, or
- the relay has not confirmed it within 3 seconds.

When every recipient has a message, it is not sent to the relay any more. Rosters and addresses are, for devices that come later.
Pairing, removing a device, and everything between two phones need the relay.
When Android uses mobile data because the Wi-Fi has no internet, the phone sends these requests over the Wi-Fi.

`{"kind":"check"}` asks a device whether it is there. It answers `{"kind":"route","lan":<bool>,"phone":<bool>,"control":<bool>}`, which says whether it can reach the asking device directly (a computer that gets a no then looks for itself), whether it can be browsed at all, and whether it has keys to press.
To devices of the same person it adds `"battery":<percent>` and `"plugged":true` if it has a battery, `"ring":true` if it can ring, and `"ringing":true` while it does.
`"at"` in a `route` message is the start of the SHA-256 of the address of the relay that the device uses, 8 hexadecimal digits.
Both have no slot. The apps ask every 15 seconds, but only while their window shows the answer.
`progress` messages can have `"lan":{id:<bool>}` for the files whose way is known.

## Pictures on the clipboard

A PNG or JPEG file of up to 20 MiB travels like other files, with the same chunks, ways and confirmations, but with this message:
`{"kind":"image","ts":<unix ms>,"file":...,"size":<bytes>,"key":<file key>,"format":"image/png" or "image/jpeg"}`, and `one` and `lan` as for texts and files.
It uses the slots of texts, so the newest clip of either kind replaces the last one, and the same rules say who gets it and whose is taken.

With `"offer":true` and without a slot, it can be fetched from the sender now, and is answered with `offered`.
The sender waits 1.5 seconds for that to begin, uploads the picture for the devices that did not take it, and then sends the message with the slot to all of them.
Receivers know by the file id that they have it already.
When something else is copied, the sender deletes the last picture from the relay.
A picture can take longer than what was copied after it, so receivers only put a clip on the clipboard if its `ts` is not older than that of the last one from the same device.

## Browsing

A device can let chosen others see its files, with or without the right to change them.
Paths have `/` between the parts. On a phone they are relative to its shared storage, and `""` is the storage itself.
On a computer `""` lists the folders that the user has chosen to share, and every other path starts with the name of one of them.
Anything that resolves to a place outside is refused, and names that start with a dot are left out.
These messages go to one device and are not stored, so a device that is offline never sees them.

| Message | Meaning |
|---|---|
| `{"kind":"ask","req":<32 hex>,"ts":<unix ms>,"ask":{...}}` | A question, see below. |
| `{"kind":"answer","req":...,"done":<bool>,"answer":{...}}` | `done` is false while the device is still working, which it says every few seconds. An answer with `error`, a text for the user, has nothing else. |
| `{"kind":"fetch","file":<new file id>,"path":...}` | Send a file. It is uploaded under this id and announced with a `file` message. With `"items":[[<path below path>,<size of the file>,<offset>,<length>]]`, these parts of files are sent as one bundle, and the message has `"bundle":true`. |
| `{"kind":"progress","files":{<file id>:<bytes uploaded>}}` | Sent every few seconds until the files are uploaded, also while they wait. |
| `{"kind":"refused","file":...,"error":...}` | The file will not come. |

Devices that do not share files answer with an error.

What can be asked:

- `{"what":"list","path":...,"sort":"name", "time" or "size","reverse":<bool>,"from":<n>,"find":<text>}` gives `{"total","entries":[{"name","dir","size","time"}],"places":[[<name>,<path>]],"trash":<bytes>,"readonly":<bool>}`, where `readonly` means that nothing can be changed in this folder, with at most 1000 entries from entry `n`, folders first. With `find`, it searches the names in the folder and below, and `name` is a path relative to the folder.
- `{"what":"tree","path":...,"from":<n>}` gives `{"total","files":[[<path below path>,<size, or -1 for a folder>,<time>]]}`, everything in a folder, with as many entries as fit in one message.
- `{"what":"pictures","size":<64 to 1600 px>,"paths":[...]}` gives `{"pictures":{<path>:<JPEG in base64, or "">}}` for up to 12 images, videos or audio files.
- `{"what":"change","op":...}` gives `{"done":<items>,"name":<new name>}`, and `problem` if it stopped early. The operations are `folder` (`to`, `name`), `rename` (`paths`, `name`), `copy` and `move` (`paths`, `to`), `delete` (`paths`; also gives `undo`), `restore` (`paths`, and `undo` as `to`) and `empty`, for the trash.

A bundle has each part after its index in `items`, as 4 bytes, big endian.
Files that were changed or deleted since they were listed are left out.
A device asks for a folder in bundles of about 48 MiB, two at a time, and asks again for one that does not come.

A change is made once per `req`, and refused if `ts` is more than two minutes off.
A device repeats its open questions, with the same `req` and `ts`, when it has connected to the relay, because an answer that came before that is lost. A device that still works on a `req` ignores the repetition.
A refusal because of `ts` has `now`, the time of the device that refuses. The other one uses the difference from then on, and asks again at once if that was just now.
Nothing is ever replaced: a taken name gets a number.
Deleted files are kept in `.Titip Trash/<unix ms>/` for a week, on a computer in each shared folder.

## Control

A computer can let chosen devices press some of its keys. The question is an `ask` as under "Browsing", with:

`{"what":"control","key":<name>}`

The names are `next`, `previous`, `start` (at the first slide), `resume` (at the current one), `black` and `end` for slides, `play`, `next-track`, `previous-track`, `louder`, `quieter` and `mute` for media, and `hello`, which presses nothing.
The answer is `{"app":<name of the app in front>,"windows":<whether the computer runs Windows or Linux, where `option` is Alt and `command` is the Windows key>}` or `{"error":<text>}`.
A phone waits 1.5 seconds for a direct answer, and then sends the same question through the relay.
The computer presses a key once for each `req`, and not at all if `ts` is more than 10 seconds away from its own time.

The touchpad and the keyboard have a permission of their own, because they can do everything. They use the same question, with the key `pointer` and a list of acts:

`{"what":"control","key":"pointer","acts":[...]}`

| Act | Meaning |
|---|---|
| `["move",<x>,<y>]` | Moves the pointer by this many points. |
| `["scroll",<x>,<y>]` | The fingers moved this far to scroll, in pixels. The direction is the one that is set on the computer. |
| `["click","left" or "right",<n>,[<modifier>]]` | A click, the `n`th in a row. |
| `["down"]`, `["up"]` | Holds the left button, and lets go of it. |
| `["type",<text>]` | Types a text. |
| `["press",<name>,[<modifier>]]` | `return`, `tab`, `delete`, `escape`, `left`, `right`, `up`, `down`, `home`, `end`, `page-up`, `page-down`, `space`, or a letter, digit or sign of an American keyboard. |

The modifiers `control`, `option`, `command` and `shift` can be left out.
Unknown acts are left out, and an empty list only asks whether this is allowed.
A phone has one such question open at a time, so that nothing arrives in the wrong order, and joins the movements in between.
While the button is held it asks at least every 5 seconds. The computer lets go after 12 seconds without a question.

## One mouse and keyboard for several computers

The computer with the mouse connects to the local server of the other one, as for files, and asks for:

`POST /v1/rooms/<room>/files/input/<its nonce>?device=<its id>` with `Upgrade: titip-input`

The answer is 403 if the other computer does not allow it under the same permission as the touchpad. Otherwise it is 101, with the other nonce in the header `titip-input`. Both nonces are 16 random bytes in hex.
From then on, both sides send frames: two bytes for the length (big-endian), and that many bytes sealed as under "Cryptography" (nonce, ciphertext and tag). The key is `HKDF(pair key, "titip/v2/input|<nonce of the one with the mouse>|<nonce of the other>")`, and the additional data is `titip/v2/input|controls|<n>` or `titip/v2/input|controlled|<n>`, where `n` counts the frames in that direction from 1. So nobody can repeat, leave out or move a frame.

A frame is a JSON list of messages. Unknown ones are left out.

| Message | Meaning |
|---|---|
| `{"hello":{"os":"mac" or "windows" or "linux","ready":<bool>}}` | The first one from the controlled computer. If it is not ready, its system does not allow this. |
| `{"enter":{"edge":"left" or "right" or "above" or "below","at":<0 to 1>}}` | The pointer comes in over this edge, this far along it. |
| `{"move":[<x>,<y>]}` | In points. |
| `{"scroll":[<x>,<y>]}` | The content moves this far, in points. |
| `{"button":[<n>,<down>]}` | 0 is left, 1 right, 2 the middle, 3 back and 4 forward. |
| `{"key":[<n>,<down>]}` | The number of the key in the USB standard (HID usage page 7). The layout of the controlled computer applies. |
| `"leave"` | The mouse is back. |
| `{"out":{"at":<0 to 1 or null>}}` | From the controlled computer: the pointer went back over the edge where it came in. `null` if another computer took over. |
| `"ping"`, `"pong"` | Every second while the pointer is there, otherwise every 5 seconds. |

The controlled computer lets go of every key and button when the pointer leaves, when the connection ends, and after 4 seconds without a frame. The other one takes the mouse back after 3 seconds without an answer.
This never goes through the relay.

## Finding a phone

`{"what":"ring","on":<bool>}`, an `ask` as under "Browsing", lets a phone ring as loud as an alarm, or stops it.
The answer is `{"ringing":<bool>}` or `{"error":<text>}`. It rings for a minute at most, and only for devices of the same person.
When it starts or stops, the phone also sends a `route` message to the devices that asked.

## Notifications of a phone

A computer that shows them says `"notes":true` in its `route` messages, and only then does the phone offer to turn them on.
The phone decides which computers get them and from which apps. They only go to devices of the same person.

`{"kind":"note","id":<16 hex>,"ts":<unix ms>,"app":<name>,"title":...,"text":...,"quiet":<bool>,"actions":[{"name":...,"reply":<bool>}]}`

- It goes through the relay without a slot, so a computer that is off does not get it later. The phone repeats it after a lost connection, for ten minutes at most.
- The same `id` replaces the notification that was there. With `quiet`, without a sound.
- `{"kind":"note","id":...,"ts":...,"gone":true}` takes it away, because it was dismissed or answered on the phone.
- Silent and ongoing ones stay on the phone, as do secret ones, those marked as local, and all that Do Not Disturb holds back.
- In a conversation, the text is what others have written since the user's last message.

What the user does with it is an `ask` as under "Browsing":

- `{"what":"note","id":...,"do":"dismiss"}`
- `{"what":"note","id":...,"do":"act","n":<number of the button>,"name":<its name>,"text":<the answer, for a button with `reply`>}`

- `{"what":"note","id":"","do":"list"}`, answered with `{"notes":[<as above, without "kind">]}`: what the phone shows now, at most 50, the newest first.

A phone that shows its notifications on a computer says `"notes":true,"since":<number>` in its `route` messages to it.
The number changes when the phone was away. The computer asks for the list when it changes, and after it was away itself. Nothing pops up for what is in the list.

The answer to the first two is `{}` or `{"error":<text>}`. The phone does this once for each `req`, and not at all if the button has another name by now, if `ts` is more than two minutes away from its own time, or if the app wants the phone to be unlocked first.

## Pairing

1. A member makes an invite and registers `hex(KDF(invite, "titip/v2/invite-token"))` with the relay.
2. It shows `titip://pair?relay=<URL>&room=...&device=<own id>&pub=<own public key>&invite=...` as a QR code, valid for five minutes.
3. The new device connects with the invite token. Until it gets a roster it repeats this message to the member: `keys = {<member>: "join"}`, `body = SEAL(KDF(invite, "titip/v2/invite-key"), "v2|<id>|<from>", {"kind":"join","name":...,"pub":...})`.
4. The member approves it and sends everyone a roster that includes it.

## Removing a device

A member sends `remove` to the relay, and everyone else a roster without the device.
The relay stops serving the device at once, and members stop encrypting for it when they get the roster.
Any member that is not a guest can do this, so remove a lost device before someone else can use it.

## Changing the roster

Two members can change the roster at the same time, or while one of them is offline, so receivers merge rosters:

- `rev` counts the changes of an entry, and the entry with the higher one wins. For the same `rev`, that is the guest, then the one without the clipboard, then the one with the higher name.
- A device in `removed` is no longer a member, whatever other rosters say. Device ids are never used again.
- A member that is not a guest sends its own roster if the merged one says more than the one it received, and it has not sent that yet.

`clip` says whether a device takes part in the shared clipboard. It is missing if that is the default, which is yes, except for guests.
All members obey it, so turning it off on one device is enough. A device that is off for the clipboard gets no texts, and none are taken from it.
That is about automatic sharing: a text can still be sent to one device by hand.
Changes that the relay has not confirmed are sent again after a restart.

## Guests

A *guest* is a member that belongs to somebody else. The roster and the relay both say which devices are guests.
The relay refuses `invite`, `approve` and `remove` from a guest, except that it can remove itself, and a guest cannot replace stored messages of others.
From a roster that a guest sends, receivers only take its own new name, or that it has left.

Each device decides for itself whether it exchanges files with another one, and lets it browse its own files. A guest can also stop sharing its clipboard with a device.
Without files, files from it are not fetched, except those that were asked for.

## Updates

`https://arasyi.github.io/titip/latest.json` is `{"data":<string>,"sig":<base64>}`.
`sig` is an ECDSA P-256 signature with SHA-256, in DER, of the UTF-8 bytes of `data`. The public key is in `update-key.pub`.
`data` is JSON: `{"version":"1.2.3","notes":<text>,"files":{"mac":{"path":<relative to the page>,"size":<bytes>,"sha256":<hex>},"android":{...},"windows":{...},"linux":{...}}}`.
An app takes a release only if the signature is right, the version is higher than its own, and the file matches its size and hash.
