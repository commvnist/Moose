# Notifications, mentions and unread badges

> **An account belongs to one server since 0.19.0.** A server wakes the devices of its own accounts alone ([record 0025](../adr/0025-an-account-belongs-to-one-server.md)). What follows on other servers is how it was.

> **Parts removed since 0.19.0.** No conversation is relayed through a home any more: a device sets its wake at the conversation's own server, over its own connection. No conversation moves or is copied to another server. What follows on these is how it was.

> **Devices are woken by tags since 0.20.0** ([record 0011](../adr/0011-content-free-push-wakes.md)). `SetWake`, its levels and places, `/v1/push/tokens`, `push_tokens`, `push_wakes` and the `Wake` of a text are gone. A device leaves tags with `SetTags` and a text is followed by `WakeTags`; the table is `wake_tags`. A push's `t` is the tag. What counts as a mention, the levels and how often a device is pushed are as below.

- Status: approved (2026-12-15, under the owner's delegation: "Go with your recommendation"; three plan reviews)
- Owner: Nick
- Approvers: Nick (delegated: "Go with your recommendation", and merging, releasing and deploying preapproved, 2026-12-15)
- Decision record: docs/adr/0011-content-free-push-wakes.md (proposed)
- Changes: 2027-01-01 the levels of channels, mutes and chosen threads count with the app closed too: `SetWake` names them (design 0022). 2026-12-15 first draft. Same day, after the first review: conversations relayed through the home wake through the hub (SetWake is relayed); a wake's home is the member's home as the log names it, not the device's word; the Android app's push (UnifiedPush) joins this plan as S6; mention hints are stated as disclosing who each message mentions; role mentions follow the role's mentionable flag; desktop app limits stated; a release check against real push services added. After the second review: S4 also grants notifications to the desktop app's own pages; S6 names its no-library approach and grows to ~500 lines; record 0011 states where mention hints fall short of driver 3 and supersedes record 0001 item 13 in part; a real push that is tried and fails holds the release's announcement. After the third review (approved with fixes): the Android receiver's intent check, macOS quitting, failover exemptions. During the build: S3 also makes an engine ask for each open channel's history again after a reconnect, without which messages sent while a device was away never arrived (R2 needs them); the in-app notification is shown by the page only while it isn't looked at; S6 waits for its own pull request once the Android build runs in CI again, since no build or unit test of native code can run where this work was done (GitHub Actions jobs don't start, and the Android SDK can't be fetched here), and code no build has checked should not land unattended. Android phones get push through the web app in Chrome meanwhile.

## Problem

Moose tells nobody that anything happened unless its tab is open and looked at. A server in the rail shows one dot for "something arrived while another server was shown"; channels show nothing; a message that arrived while the device was offline lights nothing at all (`web/src/worker.ts`, `c.unread` is set only for live, non-history messages). There is no way to name someone in a message, no notification on any platform, and a phone with the app closed learns of a direct message only when it is next opened. People coming from Discord expect all three: a push on the phone for a direct message or a mention, an @mention that reaches the person named, and unread and mention badges on channels and servers.

Signals, with readings now:

- Share of direct messages and mentions that reach a device with the app closed before it is opened again: 0% (no push exists).
- Messages that arrived while a device was offline and are marked unread when it reconnects: 0%.

Non-goals:

- Message text or sender in a push. A push carries no content; the device opens and decrypts what arrived (record 0001 item 13).
- Read state shared between an account's devices. Read markers stay on each device; syncing them through the vault is a later step.
- An FCM fallback for Android phones with no UnifiedPush distributor installed. It needs a Firebase project the publisher owns and a gateway he runs (open question 1). Such phones are notified while the app is open; the web app in Chrome, which supports Web Push, notifies them also when closed.
- Push with the desktop app closed. The desktop and Android apps register no service worker; the desktop app notifies only while it runs (minimised or behind other windows; closing its last window quits it, except on macOS, where the app stays in the Dock and notifies nothing until a window is opened again), through the system's notifications.
- iPhone (the owner, 2026-12-15: "except iPhone").
- Notification sounds and per-channel overrides beyond one level per server.

## Requirements and acceptance criteria

- **R1 Mentions.** A sender can name a member (`@name`), a role, `@everyone` or `@here` in a message, picked from a list as they type; the named member sees the mention highlighted. Source: the owner's "Do all the most missed" (2026-12-15), naming "@mentions".
  - Bea types "@er" in #general; the list offers Erin; Enter inserts the mention; Erin sees the message with "@Erin" highlighted and her own line marked.
  - Edge: `@everyone` from a member without Mention @everyone shows as plain text to readers and wakes no one.
- **R2 Unread and mention badges.** Each channel and conversation shows whether it has unread messages and how many unread mentions; each server in the rail shows a dot for unread and a number for mentions; the app's icon badge shows the mention and direct-message count where the platform has one. Messages that arrived while the device was offline count. Source: as R1 ("unread badges").
  - Erin is offline; Bea mentions her twice in #general. Erin opens the app: #general is bold with "2", the server's rail icon shows "2". Opening #general clears both.
  - Edge: a channel Erin's device has never shown starts read at its newest message, so joining a server lights no old history.
- **R3 Notifications while the app runs.** While the app is open but not looked at (another tab, minimised, the desktop app in the background), a direct message, or a mention, or any message in a server set to "All messages", shows a system notification naming the sender, the place and (unless turned off) the text. Clicking it opens that place. Source: as R1 ("push notifications").
  - Erin's tab is hidden; Bea sends her a direct message; a notification "Bea" with the text appears; clicking it shows the conversation.
  - Edge: no notification for Erin's own messages from another device, nor for a channel she is looking at.
- **R4 Push with the app closed.** A device that turned notifications on gets a content-free push when, while it is not connected, a direct message, a mention, or a message in an "All messages" server arrives; the notification says what kind of thing arrived and where (by server name), and opening it shows the message. Source: as R1, and record 0001 item 13 (content-free wake-ups).
  - Erin closes her browser on her phone; Bea mentions her; within seconds her phone shows "You were mentioned on b.example".
  - Edge: a burst of 50 messages in a direct conversation gives one notification, not 50.
  - Edge: the direct conversation is hosted on Bea's home and Erin's device reaches it through Erin's home (the default relay): Erin is still woken.
  - The Android app: over its own line to the home, or, where the person chooses that, through a UnifiedPush distributor (ntfy, say); it shows the same notifications natively.
- **R5 Push learns little.** The push service sees neither content nor sender, and payloads have a fixed size. The server that stores a message learns which of its devices the message wakes and, from the sender's hints, which members and roles it mentions (whether or not they turned notifications on; never stored or logged). It doesn't learn who sent a community message that mentions anyone (record 0006). The home learns which of its account's devices are woken and when, and which server sends each wake by its network address, but not which channel or sender. Source: the request's "privacy-preserving" (coordinator's note, 2026-12-15) and record 0001's drivers.
- **R6 Self-hostable without Google.** The server sends standard Web Push (RFC 8030, 8291, 8292), which works with any push service a browser or UnifiedPush distributor uses; nothing needs an account with Google or anyone else. Source: the request's "self-hostable without depending on Google where possible".
- **R7 Controls.** Notifications are off until the person turns them on (the browser asks permission then); a server's level is "All messages", "Only mentions" (default) or "Nothing"; conversations always notify unless notifications are off; "Show message text" can be turned off. They are offered once on a device, when it has a first conversation or community, with what turning them on tells the browser's company; any answer ends the offer. Where push isn't available (no `PushManager`, the browser refuses, or the Android app with no distributor), the toggle says why and notifications still show while the app runs. Source: Discord's defaults, chosen under the owner's delegation (2026-12-15: "Go with your recommendation").

Quality targets:

- A push reaches the push service within 5 s of the message being stored, at the 95th percentile, when the home and community are up (proposed; measured by the integration test's timing, not in production).
- An `@everyone` in a 1,000-member community costs the community server at most one wake request per member home per 100 devices (batched), and the home one push per device per 30 s for each place.
- Accessibility: badges carry text for screen readers ("3 mentions"), checked by the browser suite's axe pass.

## Options and decision

Drivers: R4 to R6, ease for self-hosters, and the project's reuse rule (reuse only what is well supported and does not weaken security).

1. **Web Push from the home, with wakes from other servers by per-server tokens** (chosen). The home keeps each device's Web Push subscription (made with the home's VAPID key, since a browser's subscription belongs to one origin and one key). Every other server holds, for each device that asked, a random token for that device's home and the level the device chose; when a message should wake the device, it posts the token to the home, which sends the push. One mechanism serves browsers and UnifiedPush distributors, needs no third-party account, and keeps the endpoint (which identifies the device to its push service) on one server.
2. **Each server pushes to the device directly.** Fails for browsers: a subscription accepts pushes signed by one VAPID key only, so every server would need the home's key; and every server would learn the device's endpoint, linking the device across servers.
3. **FCM (Firebase) for everything.** Needs the publisher's Firebase project and credentials on every server, or a gateway the publisher runs, through which every self-hosted server's pushes pass; Google sees every device's timing. Kept only as a later fallback for Android phones without a UnifiedPush distributor (S6).
4. **No push; notifications only while the app runs.** Meets R3 alone, fails R4.

5. **The home wakes its devices from the conversation copy it keeps** (the reviewer's alternative). The home already copies its members' conversations each second (replicas.rs), so it could wake from new messages there with no token. Lost because a community needs the token path anyway, and one path is simpler to keep right than two; a relayed `SetWake` exists exactly where the copy does, so the token path covers the same conversations. Relaying `SetWake` like any other request reaches the hub on the same path the device's messages take.

Detailed in docs/adr/0011-content-free-push-wakes.md.

Mention hints, decided under the owner's delegation: they tell the server that stores a message which members and roles it names, for every message that names anyone. The alternative that hides them, tags only the named member's devices can match, needs a secret every member shares and the server doesn't, stable across a channel's epochs so an offline device's registration stays valid; no such secret exists today (epoch keys change with each commit). Plain hints are chosen; record 0011 lists hidden tags as what reopens it.

Mentions are written in the message text as tokens (`<@{identity hex}>`, `<@&{role id}>`, `@everyone`, `@here`), as Discord does, rather than a new field of the encrypted `Text`: the text is already end-to-end encrypted and every client renders it, the token survives any path a text takes, and a reader decides "mentions me" from what it decrypted. The sender also gives its server the identities and roles the message names (`SendMessage.wake`), in the clear, because the server must choose whom to wake. This tells the server who each message mentions, which it could not read before (see the decision below).

## Design

### Context

```mermaid
flowchart LR
  S[Sender's device] -- "SendMessage + wake hints" --> C[Community or conversation server]
  C -- "POST /v1/push/wake {token, kind} (batched per home)" --> H[Erin's home]
  H -- "Web Push, encrypted, 64 bytes" --> P[Push service: Mozilla, Google, ntfy, ...]
  P --> D[Erin's device: service worker]
  D -- "opens the app, which connects and decrypts" --> C
```

When the community is on Erin's home itself (a self-hoster's own users), the home wakes the device without the HTTP hop. A conversation Erin's device reaches through her home (the default relay) is woken by its hub the same way: her `SetWake` is relayed to the hub like her other requests.

### Contracts

**Home: the device's subscription.** Account session (Bearer), for the session's device.

- `GET /v1/push/key` → `{"key": base64url}`: the home's VAPID public key (uncompressed P-256 point), for `PushManager.subscribe`.
- `PUT /v1/push/subscription` `{"endpoint": "https://…", "p256dh": base64url, "auth": base64url}` → 204. Replaces the session's subscription. 400 for an endpoint that isn't `https`, is over 2,048 bytes, or a `p256dh` that isn't a P-256 point, or an `auth` that isn't 16 bytes. 403 where the server finds no public address for the endpoint's name; what was stored stays, and the app gives it again later. Repeating it changes nothing.
- `DELETE /v1/push/subscription` → 204, also when there was none.
- `POST /v1/push/tokens` → `{"id": base64url (8 bytes), "token": base64url (40 bytes: the id then 32 random bytes)}`: a wake token for this session's device, to give one server. At most 2,000 per session (the oldest dropped past it). The home keeps the id and the SHA-256 of the token, never the token.

**Home: wakes from servers.** No session; the token is the capability.

- The Android app's own line (record 0018): an `endpoint` of `moose-line:` and 64 hex digits the phone drew, of which the home keeps the SHA-256. Pushes to it wait at the home, the newest of each kind for a place, for a day.
  - `GET /v1/push/listen?every=<60 to 240 seconds>` with those digits as the bearer → an event stream: each waiting push as `id` and `data` (the encrypted body, base64url), then each new one, and a comment every `every` seconds. A newer request ends the older; the end of the sign-in ends it. 401 for one no sign-in has, limited by network.
  - `POST /v1/push/heard` `{"ids": […]}` with the same bearer → 204: they wait no more.
- `POST /v1/push/wake` `{"wakes": [{"token": base64url, "kind": "message" | "mention" | "all"}]}`, at most 100 → `{"gone": [index, …]}`: the indexes of tokens this home doesn't know (never made, or their session ended), which the caller forgets. 400 for a malformed body; 429 past 100 requests a second, 200 at once, per sending network, and four times that per site (an IPv6 /56). A known token's device is pushed at most once each 30 s for that token, so no place keeps another's from going, and 20 times a minute for all of them; wakes past that are answered as taken and dropped, except that a mention or direct message after an "all" wake is pushed.
- The push sent: RFC 8291 `aes128gcm` content, one record, 64 bytes of plaintext before padding: `{"t": token id, "k": kind}` padded with spaces, so every push has the same size. `TTL: 86400`, `Urgency: high` for mention and message, `normal` for all. VAPID (RFC 8292) JWT with `aud` the endpoint's origin, `sub` `https://{domain}`, expiry 12 h. A 404 or 410 from the push service deletes the subscription; 429 and 5xx are logged and not retried (the next wake tries again).
- While the account is quiet (`PUT /v1/account/quiet`, do not disturb), none of its devices is pushed for a message, a mention or an inbox item, whichever server asks; one asked for before and not sent yet isn't either. The answer to the server is as ever, so none learns of it. The home compares the time at each push, so they go again with no device open. A push held back doesn't count as one that went: the first message after the quiet time pushes at once. Another server asks for no second one within 30 seconds, so the home sends what it held back for one once those are over, counted from the last, if the account isn't quiet by then. A home restarted within them forgets it: a message of the first seconds after the quiet time then pushes nothing, and is seen when the app is opened or with the next push. Kinds `account` and `sign-in` always go.
- Inbox items (friend requests, conversation invites) wake the recipient's devices at the home directly, kind `message`.
- A changed password wakes the account's other devices at the home directly, kind `account`, whatever was pushed before it. A new sign-in wakes them the same way, kind `sign-in`. No request can ask for these kinds. An app from before them shows "New message".
- A message marked `quiet` (`SendMessage`) wakes no device: the one by which a new group's names key travels, which no app shows.
- The page keeps each wake token's place name for the service worker. With an app lock set and message text off it keeps none, and the notification names no place. Neither does it on any device of an account that chose "Hide text and sender in notifications" (`strict.ts`).

**Gateway: a device's wake at a server.** A new request (`ClientFrame` request 50), on any space (the community, 0, or a conversation hosted or relayed here):

```proto
// Wakes this device, through its home, when a message here should notify
// it while it isn't connected to this server. The home is the member's
// home as the log names it. Replaces the device's earlier one in this
// space; an empty token removes it. NOT_PERMITTED for a device that isn't
// signed in as a member of the space. A home relays it to a hub.
message SetWake {
  bytes token = 1;   // ≤ 64 bytes, from the home's POST /v1/push/tokens
  WakeLevel level = 2;
}
enum WakeLevel {
  WAKE_LEVEL_UNSPECIFIED = 0; // as MENTIONS
  WAKE_LEVEL_MENTIONS = 1;    // mentions and @everyone (a conversation: every message)
  WAKE_LEVEL_ALL = 2;         // every message
  WAKE_LEVEL_NONE = 3;        // none: as an empty token
}
```

`SendMessage` gains `Wake wake = 20` (`repeated bytes identities`, `repeated uint64 roles`, `bool everyone`), the mentions the text names. The server never stores or logs it. In a message sent sealed (record 0006), whose sender the server doesn't know, they count as far as its `mention_payment` pays for: a MENTION token for `identities` and mentionable roles, a MENTION_ALL token for all; without one it wakes only devices at level ALL. It wakes, after storing a non-control message and for each reader device other than the sender's identity's devices that has a wake here and no connection to this process:

- in a conversation: every message;
- in the community: level ALL: every message; MENTIONS: when the device's identity is in `identities`, holds a role in `roles` that is mentionable or the sender has Mention @everyone in the channel, or `everyone` is set and the sender has Mention @everyone there (as Discord). Identities and roles that aren't the channel's readers are ignored. `@here` wakes no one (it names who is online).
- in a channel and its threads (design 0022): `SetWake` also names the channels this device chose a level of their own for and the threads it follows or not, at most 200 of each. A channel's level counts over the community's, and at NONE nothing wakes. In a followed thread a reply wakes at MENTIONS and ALL; in one turned off only a mention does. Closing or solving a forum post is sent quiet and wakes no one; other headlines, such as a library's new version, wake as any reply.

An older server answers `SetWake` with an error; the app then counts that server as giving no wakes until its next connection, and doesn't retry. "No connection to this process" is per process: with several processes (`MOOSE_PROCESSES`), a device connected to another one may be woken too; its push notification and the app's own carry the same tag, so the device shows one.

A device that vanished without closing its connection counts as connected for up to 120 s. So what would have woken a connected device waits in memory, and the server sends a WebSocket ping behind the message, which every client answers without the app's help; the next one at most every 2 s, and none while no message arrives. The device is woken when a ping stays unanswered for 15 s. The answer alone shows only that something still runs there. The app says at sign-in (`Auth.says_got`) that it speaks after a message: it asks for the head a second later, once for all that came in that second, seen or hidden, over a connection to a server where this device has a wake set. Only that counts as having the message. So if the connection breaks off before, the device is woken, unless it is back within 15 s and its app says something; and if it is closed as idle, at once, as the app sleeps. Of one that doesn't say so nobody knows whether the message was read, so once it answered it isn't woken. A connection closed in good order with no ping unanswered wakes nobody if the app doesn't say so, or if the oldest message it hasn't spoken for came within the last 3 s: a tab may be closed before its app spoke. After that the app slept, and a proxy that stops closed the connection for it. The answer to a ping keeps no connection open. The level and the right to read are looked at again as the wake goes, and the 30 s between two wakes hold. At most 100,000 devices' conversations wait; the log says when there are more. A device that has a conversation open through its home isn't judged: the hub sees only that the home keeps the relay open, for up to 120 s after the device vanished, and wakes the device for messages after that, as before.

A device's wake is coalesced per space to one each 30 s (a mention after an "all" wake still goes). Wakes go out from a queue of at most 10,000, 16 requests at once, batched per home; past the queue's size wakes are dropped and counted in a log line. A wake row unused and unrenewed for 30 days is deleted; a device renews it on every connection. The app asks once for each place: when it signs in there, or, where the log doesn't list the device yet, as soon as it does (a conversation begun or joined while the app runs, a device linked later). It asks again when the level changes, and, at a server a conversation or community has just moved to, for about two minutes while that server refuses it because the move hasn't landed.

### Stored data

- `push_vapid` (one row: the home's VAPID private key, made on first start, as `server_key`).
- `push_subscriptions (session BYTEA PRIMARY KEY REFERENCES account_sessions(token_hash) ON DELETE CASCADE, endpoint TEXT, p256dh BYTEA, auth BYTEA, updated_at TIMESTAMPTZ)`. Only the session's own requests write it; the wake path reads it by session.
- `push_tokens (id BYTEA PRIMARY KEY, hash BYTEA NOT NULL, session BYTEA NOT NULL REFERENCES account_sessions(token_hash) ON DELETE CASCADE, created_at TIMESTAMPTZ)`, indexed on `session` for the 2,000 cap. Read by id on each wake.
- `push_wakes (space BIGINT, device BYTEA, home TEXT NOT NULL, token BYTEA NOT NULL, level SMALLINT NOT NULL, updated_at TIMESTAMPTZ NOT NULL, places BYTEA NOT NULL, PRIMARY KEY (space, device))`, read per space when a message is stored. Growth: one row per device per space it opened with notifications on.

Removing a device or ending its session (sign-out, key change, removal) deletes its subscription and tokens by the cascade; servers holding its tokens learn they are gone on the next wake and delete their rows.

### Dependencies

- Push services: one HTTPS POST per push, 5 s timeout, no redirects, public addresses only (the resolver in `notify/public_only.rs`), no retry. When a push service is down, the device gets no push and catches up when opened.
- Member homes: one HTTPS POST per batch, 5 s timeout, no redirects, public addresses only (or `MOOSE_PEER_ORIGINS` in tests), no retry.
- Crates: `p256` 0.13 (ECDH, ECDSA), `hkdf` 0.12, `aes-gcm` 0.10, already in `Cargo.lock` (p256 and aes-gcm through OpenMLS's RustCrypto backend and hpke-rs, hkdf through opaque-ke and moose-core), now named by the server: no new crate enters the build. A Web Push crate (`web-push`) was weighed and lost: it brings its own HTTP client and `ece` with OpenSSL, crates the tree doesn't have, for about 150 lines of encryption RFC 8291's own example checks.

## Risks and threat model

Failures:

- A push service slow or down: wakes queue to 10,000 then drop with a log line; sending is never blocked: before replying the server only reads the space's wake rows and queues the wakes, and they are sent from the queue, off the request path.
- A home down: the community's batch fails after 5 s, logged; no retry.
- A restart mid-queue: queued wakes are lost; the device catches up when next opened. Accepted: a wake is a hint.
- A conversation that moves or fails over (record 0005): wake rows stay at the old hub; the device registers at the new hub on its next connection, so until the app is next opened that conversation wakes no one. Accepted: moves are limited to one a week, except failovers that most members report or that follow every other member's home being out of reach.

Threats (STRIDE at each new crossing):

- Device → home (subscription): spoofing needs the account session; an endpoint aimed at the home's own network (SSRF) is refused by https-only, the public-address resolver and no redirects; the push service's answer is read only for its status.
- Server → home (`/v1/push/wake`): a token is a 32-byte random capability, kept hashed; a leaked token lets its holder wake one device at most once each 30 s; the per-network limit bounds a flood; unknown tokens cost one indexed read. The answer reveals only whether each token is known.
- Home → push service: payload encrypted to the device (RFC 8291) and padded to one size; the push service learns timing and the home's address, as any push does.
- Sender → server (wake hints): a forged mention of a non-reader is ignored; `@everyone` or a role without the permission is ignored; hints are not stored or logged. The server ignores a mention in a message with neither a known sender nor a token for it. Such a message, from an older or changed app, still wakes devices at level ALL, and an open app still shows the mention it reads. Spam is bounded by Send Messages' existing rate limits, by 30 mention tokens an hour for each member (5 for a new one), and the per-device coalescing.
- What each party learns: the community server learns that a message woke a device it already delivers to, and that device's home (already in its address), level, and the channels and threads it chose (design 0022); each server where a device has a wake set learns that the app runs and got a message, within about a second and not whether it is on screen or was read (a server where none is set, and so nothing to wake, isn't told); the home learns when its account's devices are woken and from which network address, not which server by name, channel or sender (the token id maps to a server only on the device); the push service learns timing.
- Sealed sender and hidden membership (record 0006, in another branch): once senders are hidden, the server can neither leave the sender's own devices out (their own message wakes them; the app shows nothing for it) nor check Mention @everyone and role permissions against the sender (those wakes need the sealed-sender token's rights instead), and `push_wakes` rows are a lasting record of which devices are in which space, which hidden membership aims to remove (they would need to key on the member key and expire with it). The rebase onto that branch settles each.
- Other apps → the Android app (UnifiedPush intents): the receiver acts only on intents that carry the token the app gave its distributor at registration, and, from Android 14 on, not one that Android says another app sent (a distributor may not let itself be named; then the token alone counts). Others are ignored and logged without what they carry. A forged message still fails RFC 8291 decryption.
- `SetWake`'s home: this server. Each wake is a POST of tokens to `/v1/push/wake`, at most once per device and space each 30 s, to public addresses only, which the receiver answers as unknown tokens.

Personal data: the push endpoint (identifies the device to its push service) and the wake rows. Purpose: delivering wakes the person turned on. Kept until notifications are turned off, the session ends, or the push service says the subscription is gone; rows at other servers until the home says the token is gone or 30 days unrenewed. Not in logs (log lines name the session hash prefix only). Backups hold them as long as backups are kept.

## Test strategy

- RFC 8291's own example (Appendix A) as a unit test of the encryption: catches any wrong key derivation, nonce or padding byte. VAPID's JWT checked by verifying it with the public key.
- Server integration tests (crates/server/tests, real PostgreSQL, a stand-in push service on a local port that decrypts what it receives): a direct message to an offline device pushes once; a burst pushes once; a mention wakes in MENTIONS and a plain message doesn't; `@everyone` without the permission wakes no one; a connected device isn't woken; an unknown token is reported gone and the row deleted; a 410 deletes the subscription; an endpoint at a private address is refused.
- Client engine unit test: the wake hints parsed from a text's tokens.
- Browser suite (Playwright): mentions offered, inserted, highlighted; unread and mention badges after an offline period, and cleared on opening; a notification shown for a mention while the page is hidden (the Notification API recorded by the test), none for the channel being looked at.
- A relayed conversation: an integration test where the device's `SetWake` reaches the hub through its home, and a message there wakes it.
- Not tested in the suite: a real browser push service (Chromium headless reaches no push service from CI); the service worker's push handler is exercised by dispatching a push event in the browser test, not by a real push. The Android app's receiver has unit tests; a real distributor is tried by hand.
- Must pass before shipping: the full Rust and browser suites; and, after deploying, a real push from the deployed server to a real Chrome (FCM's Web Push) and to an ntfy UnifiedPush endpoint, recorded in the release notes; where no real browser or distributor can be reached, the notes say push is untried on real services; a push that is tried and fails is a defect fixed before the release is announced.

## Rollout and way back

Ships in the next release. Nothing is on until a person turns notifications on in Settings. Way back: release the previous image; the new tables are unused by it (migrations only add). Pushes stop at once; subscriptions stay in the browser until the person turns them off.

## Steps

S1. feat(server): content-free Web Push from the home — delivers R4, R5, R6 (home half) — proven by the RFC 8291 vector unit test and server integration tests with a stand-in push service — after none — ~700 lines — way back: revert; tables unused
S2. feat: wake devices for messages and mentions — delivers R1 (server half), R4, R5 — proven by server integration tests (DM, burst, mention, @everyone permission, mentionable role, connected device, gone token, relayed conversation) and the engine's hint-parsing unit test — after S1 — ~600 lines — way back: revert; old clients never send SetWake
S3. feat(web): mentions and unread badges — delivers R1, R2 — proven by the browser suite — after S2 (the engine's hints) — ~600 lines — way back: revert — worth shipping alone
S4. feat(web, desktop): notifications and push — delivers R3, R4, R7 — proven by the browser suite with the Notification API recorded and a dispatched push event, and the desktop suite granting `notifications` to the app's own pages only (desktop/src/permissions.js) — after S3 — ~520 lines — way back: revert; subscriptions lapse when the session ends
S5. docs: self-hosting and the design's push row — delivers R6 (docs) — proven by reading — after S4 — ~40 lines — way back: revert
S6. (built in 0.11) feat(android): notifications and UnifiedPush in the app — delivers R3, R4, R7 on the Android app — proven by the CI build and its unit tests (apps.yml runs `testDebugUnitTest`), including RFC 8291's example decrypted by the app's own code and a test that an endpoint intent with a wrong token changes nothing; a device test is left to the owner — after S4 — ~500 lines — way back: revert; the app asks for nothing until notifications are turned on. No library: the app speaks UnifiedPush's documented Android intents itself (register, new endpoint, message, unregistered) and decrypts with the platform's own ECDH, HMAC and AES-GCM. The web layer hands the native side, through a bridge like the files bridge, the subscription to make and each token id with its server's name (kept in the app's private preferences), and the app shows notifications natively, both for pushes and, while it runs, for the web layer's own.

## Open questions

1. The FCM fallback for Android phones without a UnifiedPush distributor needs a Firebase project the publisher (Nick) creates and a gateway he runs; settled at S6 with him. Recommended: ship UnifiedPush first, as most privacy-minded users run ntfy; add the gateway only if users ask. 0.11 ships UnifiedPush alone.
