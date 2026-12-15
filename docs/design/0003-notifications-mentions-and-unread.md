# Notifications, mentions and unread badges

- Status: in review
- Owner: Nick
- Approvers: Nick (delegated: build to the recommendation, 2026-12-09)
- Decision record: docs/adr/0007-content-free-push-wakes.md (proposed)
- Changes: 2026-12-15 first draft.

## Problem

ComVOIP tells nobody that anything happened unless its tab is open and looked at. A server in the rail shows one dot for "something arrived while another server was shown"; channels show nothing; a message that arrived while the device was offline lights nothing at all (`web/src/worker.ts`, `c.unread` is set only for live, non-history messages). There is no way to name someone in a message, no notification on any platform, and a phone with the app closed learns of a direct message only when it is next opened. People coming from Discord expect all three: a push on the phone for a direct message or a mention, an @mention that reaches the person named, and unread and mention badges on channels and servers.

Signals, with readings now:

- Share of direct messages and mentions that reach a device with the app closed before it is opened again: 0% (no push exists).
- Messages that arrived while a device was offline and are marked unread when it reconnects: 0%.

Non-goals:

- Message text or sender in a push. A push carries no content; the device opens and decrypts what arrived (record 0001 item 13).
- Read state shared between an account's devices. Read markers stay on each device; syncing them through the vault is a later step.
- Push for the Android app (Capacitor). It needs a UnifiedPush receiver in the native app, a device to test it on and, for an FCM fallback, a Firebase project the publisher owns: step S6, after this plan's other steps. Android phones get push now through the web app in Chrome, which supports Web Push.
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
- **R5 Push learns little.** The push service sees neither content nor sender, and payloads have a fixed size; a community server learns no more than which of its own devices a message wakes; the home learns which of its account's devices are woken and when, but not which servers (by name) or channels. Source: the request's "privacy-preserving" (coordinator's note, 2026-12-15) and record 0001's drivers.
- **R6 Self-hostable without Google.** The server sends standard Web Push (RFC 8030, 8291, 8292), which works with any push service a browser or UnifiedPush distributor uses; nothing needs an account with Google or anyone else. Source: the request's "self-hostable without depending on Google where possible".
- **R7 Controls.** Notifications are off until the person turns them on (the browser asks permission then); a server's level is "All messages", "Only mentions" (default) or "Nothing"; conversations always notify unless notifications are off; "Show message text" can be turned off. Source: Discord's defaults, proposed.

Quality targets:

- A push reaches the push service within 5 s of the message being stored, at the 95th percentile, when the home and community are up (proposed; measured by the integration test's timing, not in production).
- An `@everyone` in a 1,000-member community costs the community server at most one wake request per member home per 100 devices (batched), and the home one push per device per 30 s.
- Accessibility: badges carry text for screen readers ("3 mentions"), checked by the browser suite's axe pass.

## Options and decision

Drivers: R4 to R6, ease for self-hosters, and the project's reuse rule (reuse only what is well supported and does not weaken security).

1. **Web Push from the home, with wakes from other servers by per-server tokens** (chosen). The home keeps each device's Web Push subscription (made with the home's VAPID key, since a browser's subscription belongs to one origin and one key). Every other server holds, for each device that asked, a random token for that device's home and the level the device chose; when a message should wake the device, it posts the token to the home, which sends the push. One mechanism serves browsers and UnifiedPush distributors, needs no third-party account, and keeps the endpoint (which identifies the device to its push service) on one server.
2. **Each server pushes to the device directly.** Fails for browsers: a subscription accepts pushes signed by one VAPID key only, so every server would need the home's key; and every server would learn the device's endpoint, linking the device across servers.
3. **FCM (Firebase) for everything.** Needs the publisher's Firebase project and credentials on every server, or a gateway the publisher runs, through which every self-hosted server's pushes pass; Google sees every device's timing. Kept only as a later fallback for Android phones without a UnifiedPush distributor (S6).
4. **No push; notifications only while the app runs.** Meets R3 alone, fails R4.

Detailed in docs/adr/0007-content-free-push-wakes.md.

Mentions are written in the message text as tokens (`<@{identity hex}>`, `<@&{role id}>`, `@everyone`, `@here`), as Discord does, rather than a new field of the encrypted `Text`: the text is already end-to-end encrypted and every client renders it, the token survives any path a text takes, and a reader decides "mentions me" from what it decrypted. An older app shows the raw token, which is readable enough. The sender also gives its server the identities and roles the message names (`SendMessage.wake`), in the clear, because the server must choose whom to wake; that reveals no more than the wakes themselves would.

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

When the community is on Erin's home itself (a self-hoster's own users), the home wakes the device without the HTTP hop.

### Contracts

**Home: the device's subscription.** Account session (Bearer), for the session's device.

- `GET /v1/push/key` → `{"key": base64url}`: the home's VAPID public key (uncompressed P-256 point), for `PushManager.subscribe`.
- `PUT /v1/push/subscription` `{"endpoint": "https://…", "p256dh": base64url, "auth": base64url}` → 204. Replaces the session's subscription. 400 for an endpoint that isn't `https`, is over 2,048 bytes, or a `p256dh` that isn't a P-256 point, or an `auth` that isn't 16 bytes. Repeating it changes nothing.
- `DELETE /v1/push/subscription` → 204, also when there was none.
- `POST /v1/push/tokens` → `{"id": base64url (8 bytes), "token": base64url (40 bytes: the id then 32 random bytes)}`: a wake token for this session's device, to give one server. At most 2,000 per session (the oldest dropped past it). The home keeps the id and the SHA-256 of the token, never the token.

**Home: wakes from servers.** No session; the token is the capability.

- `POST /v1/push/wake` `{"wakes": [{"token": base64url, "kind": "message" | "mention" | "all"}]}`, at most 100 → `{"gone": [index, …]}`: the indexes of tokens this home doesn't know (never made, or their session ended), which the caller forgets. 400 for a malformed body; 429 past 100 requests a second, 200 at once, per sending network. A known token's device is pushed at most once each 30 s; wakes within that are answered as taken and dropped, except that a mention or direct message after an "all" wake is pushed.
- The push sent: RFC 8291 `aes128gcm` content, one record, 64 bytes of plaintext before padding: `{"t": token id, "k": kind}` padded with spaces, so every push has the same size. `TTL: 86400`, `Urgency: high` for mention and message, `normal` for all. VAPID (RFC 8292) JWT with `aud` the endpoint's origin, `sub` `https://{domain}`, expiry 12 h. A 404 or 410 from the push service deletes the subscription; 429 and 5xx are logged and not retried (the next wake tries again).
- Inbox items (friend requests, conversation invites) wake the recipient's devices at the home directly, kind `message`.

**Gateway: a device's wake at a server.** A new request (`ClientFrame` request 50), on any space (the community, 0, or a conversation hosted or relayed here):

```proto
// Wakes this device, through its home, when a message here should notify
// it while it isn't connected to this server. Replaces the device's
// earlier one in this space; an empty token removes it. NOT_PERMITTED for
// a device that isn't signed in as a member of the space.
message SetWake {
  string home = 1;   // the device's home server, as its address names it
  bytes token = 2;   // ≤ 64 bytes, from the home's POST /v1/push/tokens
  WakeLevel level = 3;
}
enum WakeLevel {
  WAKE_LEVEL_UNSPECIFIED = 0; // as MENTIONS
  WAKE_LEVEL_MENTIONS = 1;    // mentions and @everyone (a conversation: every message)
  WAKE_LEVEL_ALL = 2;         // every message
}
```

`SendMessage` gains `Wake wake = 20` (`repeated bytes identities`, `repeated uint64 roles`, `bool everyone`), the mentions the text names. The server never stores or logs it. It wakes, after storing a non-control message and for each reader device other than the sender's identity's devices that has a wake here and no connection to this process:

- in a conversation: every message;
- in the community: level ALL: every message; MENTIONS: when the device's identity is in `identities`, holds a role in `roles`, or `everyone` is set, the latter two only if the sender has Mention @everyone in the channel (as Discord). Identities and roles that aren't the channel's readers are ignored. `@here` wakes no one (it names who is online).

A device's wake is coalesced per space to one each 30 s (a mention after an "all" wake still goes). Wakes go out from a queue of at most 10,000, 16 requests at once, batched per home; past the queue's size wakes are dropped and counted in a log line. A wake row unused and unrenewed for 30 days is deleted; a device renews it on every connection.

### Stored data

- `push_vapid` (one row: the home's VAPID private key, made on first start, as `server_key`).
- `push_subscriptions (session BYTEA PRIMARY KEY REFERENCES account_sessions(token_hash) ON DELETE CASCADE, endpoint TEXT, p256dh BYTEA, auth BYTEA, updated_at TIMESTAMPTZ)`. Only the session's own requests write it; the wake path reads it by session.
- `push_tokens (id BYTEA PRIMARY KEY, hash BYTEA NOT NULL, session BYTEA NOT NULL REFERENCES account_sessions(token_hash) ON DELETE CASCADE, created_at TIMESTAMPTZ)`, indexed on `session` for the 2,000 cap. Read by id on each wake.
- `push_wakes (space BIGINT, device BYTEA, home TEXT NOT NULL, token BYTEA NOT NULL, level SMALLINT NOT NULL, updated_at TIMESTAMPTZ NOT NULL, PRIMARY KEY (space, device))`, read per space when a message is stored. Growth: one row per device per space it opened with notifications on.

Removing a device or ending its session (sign-out, key change, removal) deletes its subscription and tokens by the cascade; servers holding its tokens learn they are gone on the next wake and delete their rows.

### Dependencies

- Push services: one HTTPS POST per push, 5 s timeout, no redirects, public addresses only (the resolver `servers.rs` uses for cards), no retry. When a push service is down, the device gets no push and catches up when opened.
- Member homes: one HTTPS POST per batch, 5 s timeout, no redirects, public addresses only (or `COMVOIP_PEER_ORIGINS` in tests), no retry.
- Crates: `p256` (ECDH, ECDSA), `hkdf`, `aes-gcm`, already in `Cargo.lock` through the WebAuthn and OPAQUE crates, now named by the server. No new crate.

## Risks and threat model

Failures:

- A push service slow or down: wakes queue to 10,000 then drop with a log line; sending is never blocked (wakes are sent after the reply, off the request path).
- A home down: the community's batch fails after 5 s, logged; no retry.
- A restart mid-queue: queued wakes are lost; the device catches up when next opened. Accepted: a wake is a hint.

Threats (STRIDE at each new crossing):

- Device → home (subscription): spoofing needs the account session; an endpoint aimed at the home's own network (SSRF) is refused by https-only, the public-address resolver and no redirects; the push service's answer is read only for its status.
- Server → home (`/v1/push/wake`): a token is a 32-byte random capability, kept hashed; a leaked token lets its holder wake one device at most once each 30 s; the per-network limit bounds a flood; unknown tokens cost one indexed read. The answer reveals only whether each token is known.
- Home → push service: payload encrypted to the device (RFC 8291) and padded to one size; the push service learns timing and the home's address, as any push does.
- Sender → server (wake hints): a forged mention of a non-reader is ignored; `@everyone` or a role without the permission is ignored; hints are not stored or logged. Spam is bounded by Send Messages' existing rate limits and the per-device coalescing.
- What each party learns: the community server learns that a message woke a device it already delivers to, and that device's home (already in its address) and level; the home learns when its account's devices are woken and from which network address, not which server by name, channel or sender (the token id maps to a server only on the device); the push service learns timing.
- Sealed sender (record 0006, in another branch): once senders are hidden, the server cannot leave the sender's own devices out; their own message then wakes them and the app shows nothing for it. That branch adjusts the wake path when it lands.

Personal data: the push endpoint (identifies the device to its push service) and the wake rows. Purpose: delivering wakes the person turned on. Kept until notifications are turned off, the session ends, or the push service says the subscription is gone; rows at other servers until the home says the token is gone or 30 days unrenewed. Not in logs (log lines name the session hash prefix only). Backups hold them as long as backups are kept.

## Test strategy

- RFC 8291's own example (Appendix A) as a unit test of the encryption: catches any wrong key derivation, nonce or padding byte. VAPID's JWT checked by verifying it with the public key.
- Server integration tests (crates/server/tests, real PostgreSQL, a stand-in push service on a local port that decrypts what it receives): a direct message to an offline device pushes once; a burst pushes once; a mention wakes in MENTIONS and a plain message doesn't; `@everyone` without the permission wakes no one; a connected device isn't woken; an unknown token is reported gone and the row deleted; a 410 deletes the subscription; an endpoint at a private address is refused.
- Client engine unit test: the wake hints parsed from a text's tokens.
- Browser suite (Playwright): mentions offered, inserted, highlighted; unread and mention badges after an offline period, and cleared on opening; a notification shown for a mention while the page is hidden (the Notification API recorded by the test), none for the channel being looked at.
- Not tested: a real browser push service (Chromium headless reaches no push service from CI); the service worker's push handler is exercised by dispatching a push event in the browser test, not by a real push.

## Rollout and way back

Ships in the next release. Nothing is on until a person turns notifications on in Settings. Way back: release the previous image; the new tables are unused by it (migrations only add). Pushes stop at once; subscriptions stay in the browser until the person turns them off.

## Steps

S1. feat(server): content-free Web Push from the home — delivers R4, R5, R6 (home half) — proven by the RFC 8291 vector unit test and server integration tests with a stand-in push service — after none — ~700 lines — way back: revert; tables unused
S2. feat: wake devices for messages and mentions — delivers R1 (server half), R4, R5 — proven by server integration tests (DM, burst, mention, @everyone permission, connected device, gone token) and the engine's hint-parsing unit test — after S1 — ~600 lines — way back: revert; old clients never send SetWake
S3. feat(web): mentions and unread badges — delivers R1, R2 — proven by the browser suite — after S2 (the engine's hints) — ~600 lines — way back: revert — worth shipping alone
S4. feat(web): notifications and push — delivers R3, R4, R7 — proven by the browser suite with the Notification API recorded and a dispatched push event — after S3 — ~500 lines — way back: revert; subscriptions lapse when the session ends
S5. docs: self-hosting and the design's push row — delivers R6 (docs) — proven by reading — after S4 — ~40 lines — way back: revert
S6. (later, own plan revision) feat(android): UnifiedPush receiver and native notifications, FCM fallback through a publisher gateway — R4 on the Android app — needs a device test and a Firebase project owned by the publisher.

## Open questions

1. The FCM fallback for Android phones without a UnifiedPush distributor needs a Firebase project the publisher (Nick) creates and a gateway he runs; settled at S6 with him. Recommended: ship UnifiedPush first, as most privacy-minded users run ntfy; add the gateway only if users ask.
