# Konrul API

Konrul connects your phone and computers on the local network. Its local API lets other apps on the same device use that connection:
- list the paired devices;
- send them files and follow the transfers;
- browse a paired device's files, photos, videos and music;
- fetch those files, or play them without downloading.

The API is the same on Linux, Windows and Android: JSON requests and answers, one object per line. This page covers API version **5**.

*[Türkçe](README.tr.md)*

## Quick start

On Linux, with Konrul running:

```python
import json, os, socket

s = socket.socket(socket.AF_UNIX)
s.connect(os.environ["XDG_RUNTIME_DIR"] + "/airlink-api.sock")
f = s.makefile("rwb")

def call(id, method, params={}):
    f.write((json.dumps({"id": id, "method": method, "params": params}) + "\n").encode())
    f.flush()
    while True:
        line = json.loads(f.readline())
        if line.get("id") == id:
            return line

print(call(1, "hello", {"name": "My App", "scopes": {"basic": "To send the exported video to your phone"}}))
print(call(2, "devices"))
```

The first `hello` answers `"state": "asking"` and Konrul asks the user. When the user allows it, `devices` lists the paired devices.

## Connecting

| Platform | Where | Notes |
|---|---|---|
| Linux | Unix socket `$XDG_RUNTIME_DIR/airlink-api.sock` (else `/tmp/airlink-api-<uid>.sock`) | Only the user's own programs can open it (mode 0600). |
| Windows | Named pipe `\\.\pipe\airlink-api-<user name>` | Only the user's own programs; no connections from other computers. |
| Android | `ContentResolver.call(Uri.parse("content://com.plyg.airlink.api"), "request", <request line>, null)` | One request per call; see below. |

The address exists only while Konrul runs. If you can't connect, Konrul isn't running.

### On Android

```kotlin
val uri = Uri.parse("content://com.plyg.airlink.api")

fun call(line: String): String? =  // on a worker thread: it waits for the answer
    context.contentResolver.call(uri, "request", line, null)?.getString("response")

val answer = call("""{"id":1,"method":"hello","params":{"name":"My App","scopes":{"basic":"To send photos to your computer"}}}""")
```

- Declare the provider in your manifest so that Android 11 and later let your app see it:
  `<queries><provider android:authorities="com.plyg.airlink.api" /></queries>`
- `call` returns a Bundle; its `"response"` is the answer line. If Konrul isn't installed, `call` throws `IllegalArgumentException` (an unknown provider).
- The call blocks until the answer comes, at most 25 seconds. Never make it on the UI thread.
- Give every request its own `id`. All of an app's calls are one connection to Konrul and answers are matched to requests by `id`, so two requests in flight with the same `id` (a read, a thumbnail and `devices` from different threads, say) can get each other's answers. Check that the answer's `id` is your request's.
- Events aren't pushed. Ask for them in a loop on a worker thread:
  - Send `{"id": …, "method": "events", "params": {"wait_ms": 20000}}`.
  - It returns `"result": [<event>, …]`: everything since your last call. It waits up to `wait_ms` for at least one.
  - Up to 1000 events are kept for your app.
- Konrul doesn't need to be on screen: its background service answers.

#### plyGround apps: what a fling sends

When the phone is flung, Konrul sends what the app on screen shows. Konrul only tells that the phone was flung; a
plyGround app (Sergi, Raf, Tını) on screen answers with what to send, whether the accessibility service is on or off:

- Konrul sends the ordered broadcast `com.plyg.airlink.action.FLUNG`, which only holders of the signature permission
  `com.plyg.permission.AIRLINK_API` receive.
- The app registers its receiver only while it is on screen (`onResume` to `onPause`), with that permission and
  `RECEIVER_EXPORTED` on Android 13 and later. So only the app on screen gets it:

  ```kotlin
  val flung = object : BroadcastReceiver() {
      override fun onReceive(context: Context, intent: Intent) {
          resultCode = Activity.RESULT_OK
          setResultExtras(bundleOf("com.plyg.airlink.extra.URIS" to arrayListOf(shownUri.toString())))
      }
  }
  // onResume:
  ContextCompat.registerReceiver(this, flung, IntentFilter("com.plyg.airlink.action.FLUNG"),
      "com.plyg.permission.AIRLINK_API", null, ContextCompat.RECEIVER_EXPORTED)
  // onPause:
  unregisterReceiver(flung)
  ```
- The answer: `RESULT_OK` and `com.plyg.airlink.extra.URIS`, a string list of `content://` or `file://` URIs Konrul can
  read. An empty list means nothing to send (Konrul then sends what plays, or says there was nothing). Answer in
  `onReceive` itself.
- If no app answers, Konrul goes on as for any app: with the accessibility service it reads the screen, and asks an
  older plyGround app its `content://<package>.airlink/shown` provider (rows with a `uri` column).

## Lines

- **Request:** `{"id": <any JSON value>, "method": "<name>", "params": {…}}`. `params` may be left out.
- **Answer:** `{"id": <the same>, "result": …}` or `{"id": <the same>, "error": {"code": "<code>"}}`. Answers can come in any order; match them by `id`.
- **Event:** `{"event": "<name>", …}`, with no `id`. Desktop connections get events after `subscribe`; `access`, `files.got` and `files.copied` events always come.

## Access

Konrul asks the user before an app can use it.

- **plyGround's own apps** (Sergi, Raf, Tını and the ones to come) need no permission, and the **Other apps** setting doesn't concern them.
  - On Android, they are the apps signed with Konrul's key.
  - On a computer, Konrul recognizes them by their program name (`sergi`, `raf`, `tini`, optionally with a `plyground-` prefix, also as a cargo build such as `sergi-0711691057901d8b`), and any program named `plyground-<name>`; a Flatpak by its `com.plyg.` id.
- **Every other app** can use the API only if all of these are true:
  1. The user turned on **Settings → Other apps → Let other apps use Konrul**. It is off by default. While it is off, every request answers `apps_disabled`.
  2. The app said, in `hello`, which scopes it uses and **why**, for each one. It can use only those scopes (others answer `undeclared`).
  3. The user allowed it. Konrul shows the app's scopes with its reasons, in its window, its tray panel and a notification, with **Always allow**, **Allow for 30 days** and **Decline**.

If your app can't do its work without a scope the user declined or turned off, that's for your app to handle: Konrul won't ask again.

Konrul tells apps apart like this:

| Platform | What identifies the app |
|---|---|
| Linux | Its executable's path, or its Flatpak app id. A script run by an interpreter (Python, Node, a shell, Java and others): the interpreter's path and the script's path (or `-m <module>`); an interpreter running no script file (`-c`, `-e`, a prompt) is refused with `not_allowed`. |
| Windows | Its `.exe` path. Scripts run by an interpreter are refused (`not_allowed`) for now: package them as an `.exe`. |
| Android | Its package name and its signing certificate: if another app later takes the same package name, what the user answered is forgotten and Konrul asks again. |

An app that runs from a temporary folder or Downloads (or a folder anyone may write to) is asked with a warning in the question.

The answer is remembered:
- **Always allow** lasts until the user changes it. **Allow for 30 days** ends after 30 days, and Konrul asks again the next time the app needs it.
- **Decline** is not asked again.
- An app that doesn't use Konrul for 60 days loses what it was allowed; Konrul asks again the next time.
- In **Settings → Other apps** the user sees each app's scopes with its reasons and when each was last used, its recent activity, and can turn each one off or on.
- There the user can also limit an app to some devices and to some folders (full paths on those devices). A request past them answers `outside_limits`; `devices` and the `devices` event list only the allowed devices; `media.list` pages hold only the items inside the folders (`total` stays the device's count), and `media.thumb` works only for items it listed. A scope turned off answers `denied` and isn't asked again. Removing the app forgets everything; Konrul then asks again.
- If a later `hello` gives a different reason for an allowed scope, **every** scope the app was allowed is taken away and asked again with the new reasons (`hello` answers `asking`). Declining takes them away for good. A declined scope stays declined.

### Scopes

| Scope | Methods |
|---|---|
| `basic` | `devices`, `subscribe`, `send`, `transfers`, `cancel`, `received`, `clip`, `paste` |
| `files` | Looking at and fetching another device's files: `files.list`, `files.thumb`, `files.get`, `files.read`, `files.stream`, `media.*` |
| `files.write` | Changing another device's files: `files.mkdir`, `files.rename`, `files.delete`, `files.copy`, `files.move`, `files.upload` |

`hello`, `status`, `unsubscribe` and `events` need no scope.

### hello

Start with `hello`. It names your app in Konrul's question and lists the scopes you use, each with why, in your own words (up to 300 characters). The user reads these reasons:

```json
{"id": 1, "method": "hello", "params": {"name": "My App", "scopes": {
  "basic": "To send the photos you pick to your computer",
  "files": "To show your phone's photos so you can pick them"}}}
```

```json
{"id": 1, "result": {"api_version": 6, "app": "My App", "plyground": false, "state": "asking", "granted": []}}
```

`hello` answers `purpose_required` if `scopes` is missing, is a list, or a scope has no reason, and `unknown_scope` for a scope that doesn't exist. plyGround's apps may still give a plain list (`["basic", "files"]`) or none.

`state` is one of:

| State | Meaning |
|---|---|
| `granted` | Everything asked for is allowed. |
| `asking` | The user is being asked now. An `access` event comes when they answer. |
| `denied` | The user declined (or turned off) what you asked for. It isn't asked again until they remove the app in Settings. `granted` still lists what you may use. |
| `disabled` | "Let other apps use Konrul" is off. |

`granted` lists the scopes allowed so far.

Without `hello`, every request that needs a scope answers `undeclared`. So does a request whose scope your `hello` didn't list: send `hello` again with it.

The `access` event is sent to every connection of your app:

```json
{"event": "access", "granted": ["basic", "files"], "denied": false}
```

It also comes when the user turns a scope off or on in Settings, or when 30 days run out (with `granted` then empty; the next request asks again):

```json
{"event": "access", "granted": ["basic"], "denied": true}
```

On Android, read it from `events`.

## Methods

### Devices and transfers

| Method | Scope | Params | Result |
|---|---|---|---|
| `status` | — | — | `{api_version, ready, device_id, name, platform, fling_target}` |
| `devices` | basic | — | `[{id, name, platform, online, takes_fling}]`: every paired device. `platform` is `android`, `linux` or `windows`. |
| `subscribe` / `unsubscribe` | basic / — | — | `{}`. Starts or stops `transfer`, `devices` and `received` events on this connection. They also stop when the connection closes. |
| `send` | basic | `device` (an id; `""` for the last-used computer), `paths` (absolute files or folders on this device) | `{transfer_id}`. A folder keeps its structure. |
| `transfers` | basic | — | Transfer rows: the running ones, and the ended ones for a minute. |
| `cancel` | basic | `transfer_id` | `{}`. Works on any listed transfer, incoming ones too. |
| `received` | basic | — | The last 50 arrivals, oldest first: `[{transfer_id, device_id, paths, at}]`. `at` is milliseconds since 1970. |
| `clip` | basic | `types` (optional: the kinds the app takes, each a MIME type `image/png`, its first half `image/`, `audio/`, or an extension `flac`; none: everything) | What "Paste from Konrul" would paste now: `{source, device_id, count, names, cut}`. `source` is `copied` (files copied or cut in Konrul's Files on another device, `device_id` theirs), `received` (the files that came last, on this computer) or `""` (nothing; hide or dim the menu item). The newer of the two that has files of `types` wins. With `types`, folders don't count. Where `features` has `paste`. |
| `paste` | basic | `dir` (an absolute folder on this computer), `types` (as in `clip`) | `{count, paste_id}`: those items are being pasted into `dir`; Konrul tells the user when they are done, and subscribers get the `pasted` event with where they went. A cut is taken off the other device. `nothing_to_paste`, `device_offline`, `bad_request` (`dir` isn't a folder). Where `features` has `paste`. |

**Transfer rows**

| Field | Meaning |
|---|---|
| `id`, `device_id` | The transfer and the other device. |
| `name` | The file being sent now. |
| `files_done`, `files_total`, `bytes_done`, `bytes_total` | Progress. |
| `state` | `queued`, `running`, `done`, `failed` or `cancelled`. A send waiting for the other device's user to accept stays `queued`. |
| `error` | A text when the transfer failed or was cancelled, else `""`. |
| `direction` | `outgoing` or `incoming`; `relay` for a copy between two other devices (`files.copy` / `files.move` with `to`). |
| `from_device_id`, `move` | A `relay` row's: the device the files are on (`device_id` is the one they go to), and whether it is a move. |
| `origin` | `api` for transfers an app started, else `airlink`. |

### Another device's files (scopes `files` and `files.write`)

Each of these takes `device`. Paths are the other device's own absolute paths, as `files.list` gives them.

| Method | Params | Result |
|---|---|---|
| `files.list` | `path` (`""` for its root), `offset` (default 0), `limit` (default: all; on Android at most 2000, a binder answer's limit) | `{path, root, entries: [{name, dir, size, mtime}], offset, total}`: `total` is how many the folder has; ask from `offset + entries.length` for more. |
| `files.search` | `path` (the folder to search under, `""` for the root), `query`, `hidden` (default false), `offset` (default 0), `limit` (at most 2000; on Android 1000), `cancel` (true: stop it) | `{path, query, entries: [{path, name, dir, size, mtime}], offset, total, done, cut}`: entries under `path`, in its subfolders too, whose name holds `query`. Case doesn't matter, and Turkish's i, I, İ and ı are one letter. Shallow folders come first. A link to a folder is listed but not searched. Hidden entries and the inside of hidden folders are searched only with `hidden`. The search runs on the device: the first call starts it and answers what it has found so far. Ask again with the same `path`, `query` and `hidden` from `offset + entries.length` (a few times a second) until `done`. `total` is how many it has found so far; `cut`: it stopped at 5000. A search not asked about for 30 seconds stops; a device keeps at most four searches from one device. `path` in each entry is the full path on that device, as files.list's. A device whose Konrul lacks it answers `timeout`. |
| `files.thumb` | `path` (a picture, a video or a song), `size` (32–1024, default 256) | `{path, image}`: a small JPEG, base64, at most `size` on its longer side. A video gives its frame about a second in, upright; a song its embedded cover (a computer also takes the folder's cover picture). None: `no_thumb`, which lasts (don't ask again). Another kind of file: `not_a_picture`. Videos and songs: where `features` has `files.thumb.media`. |
| `files.mkdir` | `path` (the parent folder), `name` | `{changed}`: the folder that changed. |
| `files.rename` | `path`, `name` | `{changed}` |
| `files.delete` | `paths` | `{changed}`: moved to that device's trash (Android: the media store's, kept 30 days; a computer: its trash). |
| `files.copy` / `files.move` | `paths`, `dir` (both on that device) | `{changed}` |
| `files.copy` / `files.move` with `to` | `paths` (on `device`), `to` (another paired device's id), `dir` (on `to`) | `{transfer_id}` at once. See "Between two other devices". |
| `files.get` | `paths`, `dest` (an absolute folder on this device; created if missing) | `{transfer_id}` at once. Then `transfer` events, then a `files.got` event with the final paths. |
| `files.upload` | `paths` (on this device), `dir` (on that device) | `{transfer_id}` |
| `files.read` | `path`, `offset` (default 0), `length` (default and at most 524288; on Android 262144, a binder answer's limit) | `{path, offset, size, data}`. `data` is base64 and shorter at the file's end; `size` is the whole file's size. |
| `files.stream` | `path`, optional `quality` (`"original"`, the default, or `"preview"`) | `{url, size, quality}`; a preview's also `seekable: false`. See "Playing without downloading". |

What can be reached:
- A computer answers only while its **Settings → Share my files with paired devices** is on (else `not_shared`). Then its home folder can be browsed.
- A phone shares its storage when Konrul has All-files access (else `no_permission`).

Notes on `files.get`:
- A name that is taken in `dest` gets " (2)", " (3)" and so on.
- The `files.got` event is `{transfer_id, device_id, paths}`.
- On Android, Konrul needs All-files access to write outside its own folder. Without it, the files stay in Konrul's download folder, and `paths` says where they are.

Between two other devices (`files.copy` / `files.move` with `to`): `device` sends the files straight to `to`; they don't pass through this device.
- The answer is `{transfer_id}` at once. Then `transfer` events (`direction: "relay"`): `queued` until `to` says it takes them, then `running` with bytes (at most twice a second), then `done` or `failed`. A move deletes the files on `device` once they are all on `to`.
- Then a `files.copied` event, `{transfer_id, device_id, from_device_id, paths}`: where the items are on `to` (a taken name gets " (2)", " (3)" and so on). It can come just before or after the `done` row.
- Both devices must be paired with this one and online (`not_paired`, `device_offline`). `to` must share its files as for the other methods; a refusal fails the row with its code (`not_shared`, `no_permission`, `not_found` for `dir`).
- `device` and `to` must be paired with each other too: otherwise the row fails with `not_paired`. The row fails with `timeout` if `device`'s Konrul says nothing in 20 s (too old for it), if `to` doesn't answer in 15 s, or if a running copy goes quiet for a minute.
- `to`'s user sees them arrive as usual.
- `features` has `files.relay` where it can be asked. Both other devices need a Konrul with it.

### Photos, videos and music (scope `files`)

Each of these takes `device`. `kind` is `visual` (photos and videos; the default) or `audio` (music).

| Method | Params | Result |
|---|---|---|
| `media.list` | `kind`, `offset` (default 0) | `{offset, total, items}`, 120 items per page. `offset` 0 looks again; later pages page through that look. |
| `media.thumb` | `kind`, `id`, `size` (32–2048, default 256) | `{id, image}`: base64 JPEG or PNG, about `size` pixels on its longer side, at most ~230 KiB (a large one at a lower quality, or smaller). For `audio`, the album cover. |

**A `visual` item:** `{id, name, path, album, size, date, video, width, height, duration}`

- Newest first.
- `album` is the folder it's in.
- `date` is when it was taken, in ms since 1970 (else the file's modification time).
- `width` and `height` are the stored size, before EXIF rotation.
- `duration` is a video's length in ms.

**An `audio` item:** `{id, name, path, size, date, title, artist, album, track, duration, sample_rate, bits_per_sample, bitrate}`

- Sorted by artist, album, track, then title.
- `duration` is in ms.
- `sample_rate` (Hz), `bits_per_sample` (lossless files only: FLAC, WAV, ALAC) and `bitrate` (bits a second) are 0 when not known.
- Unknown values: `track` is 0; `artist` and `album` are `""`.

Where the items come from:

| | Phone | Computer |
|---|---|---|
| Photos and videos | Android's media store | Its Pictures and Videos folders |
| Music | What Android counts as music | Its Music folder |
| Song tags | Android's media store | Read from MP3, FLAC, Ogg Vorbis/Opus, M4A and WAV |

On a computer:
- A video has no size, length or thumbnail.
- A song with no cover answers `no_thumb`. A computer's video gets its frame at one second (or its first) as its picture.

Give an item's `path` to `files.get` to fetch it, or to `files.stream` to play it.

### Playing without downloading

`files.stream` returns a `url` like `http://127.0.0.1:<port>/<token>/<name>`. Give it to any player as an ordinary address: ExoPlayer/Media3, GStreamer, FFmpeg, libVLC, or a web view's `<audio>`/`<video>`.

How it works:
- Konrul answers `GET` and `HEAD`, with byte ranges (`Range`, `206 Partial Content`), so seeking works.
- `Content-Type` comes from the file's name.
- Konrul reads the file from the other device in 512 KiB pieces as the player asks, one piece ahead.

Things to know:
- The token is the address's key. Don't share the address.
- An address unused 5 minutes after it was given, or 30 minutes after its last request, is gone: ask again.
- On Linux and Windows only your app can use it (on Linux, programs your app started too, such as a player you run). Konrul looks up the connection's process; another program gets `403`. Android can't look this up: there the address's secrecy and short life protect it.
- The address works while Konrul runs. Ask again after Konrul restarts.

A lighter copy of a computer's video (`quality: "preview"`): for a phone on a slow network, or a video its player can't play.
- The computer makes it as it plays: 720p (its shorter side; a smaller video keeps its size), H.264 and AAC, as a fragmented MP4 (`ftyp` and `moov`, then a `moof` and `mdat` each second, each starting on a key frame). HDR is made SDR.
- Its `size` is 0: the length isn't known. Konrul answers `GET` and `HEAD` with no `Content-Length` and `Accept-Ranges: none`, and ends the answer when the video ends. A player plays it as it arrives (ExoPlayer/Media3 and KompozR's player do), with no duration and no seeking.
- To seek, open the same `url` with `?start_ms=<ms>`. The new answer starts at that time or a little before it (a key frame before it, on some computers); your player's position starts at 0 there, so add the start yourself.
- Each request is its own copy on the computer; it stops when the player closes the connection, or when nothing reads it for a minute. A device makes at most 3 at once (the oldest stops).
- Only a computer's videos (by their name's extension): `not_a_video` for another file, `unsupported` for a phone's. A computer that can't make one (no H.264 or AAC encoder), or whose Konrul is too old, answers the `GET` with `502`. `features` has `files.stream.preview` where the Konrul you talk to can ask for one.
- On Android, your app must allow plain HTTP to 127.0.0.1. In `res/xml/network_security_config.xml`:

  ```xml
  <network-security-config>
    <domain-config cleartextTrafficPermitted="true">
      <domain includeSubdomains="false">127.0.0.1</domain>
    </domain-config>
  </network-security-config>
  ```

- If the other device can't give the first piece, the answer is `502`. If it fails later, the answer ends early.

### Messages between plyGround's apps

Only plyGround's own apps can use these (others get `not_allowed`). An app sends a JSON body to an app on a paired device; Konrul carries it and doesn't look inside. Apps are named by their short name: `tini`, `sergi`, `raf`.

| Method | Params | Result |
|---|---|---|
| `apps.send` | `device`, `app`, `body` (any JSON, at most 64 KiB as text), `open` (default false) | `{}` once the other device's Konrul handed it over. |
| `apps.has` | `device`, `app` | `{installed, running}` |

The app there gets an `apps.message` event on every connection it has (no `subscribe` needed):

```json
{"event": "apps.message", "device": "<sender's device id>", "app": "tini", "body": {"tini": 1, "play": "…"}}
```

- `device` may be this device itself (its own id, or `""`): the app on this device gets the message, opened the same way; `apps.has` answers for this device. `apps.message`'s `device` is then this device's id.
- If the app isn't running there, `apps.send` answers `not_running`, unless `open` is true: then Konrul starts it.
  - On a computer, Konrul starts the program where it last saw it connect (or `<app>` / `plyground-<app>` on `PATH`, or its Flatpak) and keeps the message 15 s for it. It arrives as soon as the app makes its first request.
  - On Android, Konrul starts the app's exported service that takes the action `com.plyg.airlink.action.APP_MESSAGE` behind `com.plyg.permission.AIRLINK_API`, as a foreground service (the app must call `startForeground` within a few seconds). It does so with `open` even while the app runs, since an app in the background can't start its own foreground service and Android mutes its sound without one; the message then comes only with that start, not as an event too. An app with no such service, or one Android won't start, gets an explicit broadcast with the same action instead, which starts its process. Some phones (Xiaomi's) don't start an app that isn't running for a broadcast; so when the app isn't connected, the message is also kept 15 s and comes as an `apps.message` event on its first connection (opened by the user or by the sending app). An app whose receiver did get it may get it once more that way. Only holders of `com.plyg.permission.AIRLINK_API` can send either. Declare the service or a receiver for it in the manifest. Extras: `com.plyg.airlink.extra.DEVICE`, `com.plyg.airlink.extra.APP` (the sender) and `com.plyg.airlink.extra.BODY` (the body as JSON text).
  - On Android, an app counts as running while it keeps calling Konrul (within 45 s), for example by waiting on `events`.
- Errors: `not_paired`, `device_offline`, `app_missing` (not installed there), `not_running`, `too_big`, `timeout`.
- Konrul asks the user nothing for these. Asking whether to accept a device's messages is up to the receiving app.

## Events

| Event | Fields | Comes |
|---|---|---|
| `transfer` | `transfer`: a transfer row | after `subscribe`; at most 4 times a second while a transfer runs |
| `devices` | `devices`: as `devices` returns | after `subscribe`, when the paired devices change |
| `received` | `transfer_id`, `device_id`, `paths`, `at` | after `subscribe`, when files arrive (not those of `files.get`) |
| `pasted` | `paste_id`, `dir`, `paths` | after `subscribe`, when a `paste` is in: the absolute paths of what was pasted, each with a name of its own (`name (2).flac`) where `dir` had one already; empty if nothing could be pasted. Files from another device come once they are fetched. |
| `files.got` | `transfer_id`, `device_id`, `paths` | always, when a `files.get` finishes |
| `files.copied` | `transfer_id`, `device_id`, `from_device_id`, `paths` | always, when a copy between two other devices has placed its items |
| `access` | `granted`, `denied` | always, when the user answers for your app |

## Error codes

| Code | Meaning |
|---|---|
| `bad_request` | A missing or empty parameter, or a line that isn't a request. |
| `unknown_method` | No such method. |
| `not_ready` | Konrul is still starting. |
| `apps_disabled` | "Let other apps use Konrul" is off. |
| `asking` | The user is being asked now. Wait for the `access` event. |
| `denied` | The user declined your app, or turned this scope off. |
| `undeclared` | Your `hello` didn't list this scope (or there was no `hello`). |
| `purpose_required` | `hello` without a reason for each scope. |
| `unknown_scope` | `hello` named a scope that doesn't exist. |
| `outside_limits` | A device or folder the user's limits for your app don't include. |
| `not_allowed` | Konrul couldn't tell which app you are, or `apps.*` from an app that isn't plyGround's. |
| `app_missing`, `not_running` | `apps.send` / `apps.has`: that app isn't on that device, or isn't running and `open` wasn't asked. |
| `too_big` | An `apps.send` body over 64 KiB; on Android, an answer past what a binder call carries (about 1 MB). |
| `not_paired`, `device_offline`, `no_device` | That device can't be used now. |
| `read_failed` | A path on this device isn't absolute or doesn't exist. |
| `write_failed` | `dest` can't be created. |
| `timeout` | The other device didn't answer within 20 s: it went away, or its Konrul is too old for the method. On Android it can also mean the call's own 25 s ran out. |
| `no_thumb` | That item has no picture. |
| `is_a_folder` | `files.read` / `files.stream` on a folder. |
| `not_a_video`, `unsupported` | `files.stream` with `quality: "preview"` for a file that isn't a video, or on a phone. |
| `not_found`, `not_shared`, `no_permission`, `exists`, `bad_name`, `into_itself` | The other device's own answer. |

## More examples

### Windows (C#)

```csharp
using System.IO.Pipes;
using System.Text;

using var pipe = new NamedPipeClientStream(".", "airlink-api-" + Environment.UserName, PipeDirection.InOut);
pipe.Connect(2000);
var reader = new StreamReader(pipe, Encoding.UTF8);
var writer = new StreamWriter(pipe, new UTF8Encoding(false)) { AutoFlush = true };

writer.WriteLine("{\"id\":1,\"method\":\"hello\",\"params\":{\"name\":\"My App\",\"scopes\":{\"basic\":\"To send reports to your phone\"}}}");
Console.WriteLine(reader.ReadLine());
```

### Sending a file and following it (Python)

```python
call(1, "subscribe")
phone = next(d for d in call(2, "devices")["result"] if d["platform"] == "android" and d["online"])
transfer = call(3, "send", {"device": phone["id"], "paths": ["/home/me/photo.jpg"]})["result"]["transfer_id"]
while True:
    event = json.loads(f.readline())
    if event.get("event") == "transfer" and event["transfer"]["id"] == transfer:
        print(event["transfer"]["state"], event["transfer"]["bytes_done"])
        if event["transfer"]["state"] in ("done", "failed", "cancelled"):
            break
```

### Playing a song from the phone (Kotlin, Media3)

```kotlin
val songs = JSONObject(call("""{"id":2,"method":"media.list","params":{"device":"$phoneId","kind":"audio"}}"""))
    .getJSONObject("result").getJSONArray("items")
val path = songs.getJSONObject(0).getString("path")
val url = JSONObject(call("""{"id":3,"method":"files.stream","params":{"device":"$phoneId","path":${JSONObject.quote(path)}}}"""))
    .getJSONObject("result").getString("url")
player.setMediaItem(MediaItem.fromUri(url))
player.prepare()
player.play()
```

## Versions

`status` and `hello` return `api_version`. They also return `features`, a list of what can be checked by name: `apps.relay` (the `apps.*` methods), `apps.local` (`apps.*` to this device itself), `files.search`, `files.stream.preview` (`quality: "preview"`), `files.relay` (`files.copy` / `files.move` with `to`), `files.thumb.media` (`files.thumb` of videos and songs), `paste` (`clip` and `paste`). Each version only adds to the one before, so an app written for an older version keeps working, except where a row says otherwise.

| Version | Added |
|---|---|
| 6 | Other apps must give a reason for each scope in `hello` (`scopes` as an object) and may use only those; the `files.write` scope (changing files was in `files`); allowing for 30 days; turning scopes off in Settings; scripts told apart by their path; Android apps by their signer; 60 days unused; limits (`outside_limits`); short-lived `files.stream` addresses for the app that asked; `undeclared`, `purpose_required`, `unknown_scope`. plyGround's apps are unaffected. Messages between plyGround's apps: `apps.send`, `apps.has`, the `apps.message` event. `files.search`. `files.stream`'s `quality: "preview"`. `files.copy` / `files.move` with `to`, the `files.copied` event. `files.thumb` of videos and songs, and its `size`; videos' `duration` in a computer's `media.list`. |
| 5 | `media.list`, `media.thumb`, `files.read`, `files.stream`, `received`; other apps (`hello`, scopes, the `access` event) |
| 4 | The API on Linux and Windows; another device's files (`files.*`); phones in `devices` |
| 3 | Android only: `send`, `transfers`, `cancel`, `devices` for plyGround's apps |

The messages between Konrul devices that these methods rely on are described in [protocol.md](../protocol.md).
