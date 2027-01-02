# Plan: bots and webhooks

Webhooks, which this plan also describes, were removed on 2027-01-01: scripts
post with `moose-bot post` ([bots.md](../bots.md)). What follows on them is
history.

- Status: approved (2026-12-15; the owner delegated the plan's choices and preapproved the build, merge and release)
- Owner: Nick
- Approvers: Nick
- Decision record: [0007](../adr/0007-bots-and-webhooks.md)
- Changes: 2026-12-15 first version; 2026-12-15 revision after review: reader cache and `everyone_may_view` handled for bots, an operator switch and staged rollout, field numbers moved to the ranges claimed for this work, `webhook_posts` keyed by space. 2026-12-15, during S1: bots sign no `DeleteMessage` (the log has no own-message deletion); a bot lacking View restricts the viewers list rather than `everyone_may_view`, which would have paused people's sending in channels bots can't see. The owner delegated every open choice ("Go with your recommendation", 2026-12-15) and approved merging, releasing and deploying. 2026-12-15, during S2/S3: the two steps land as one commit (the SendMessage field the server takes is the one the engine fills); `DeleteWebhook` needs Manage Channels only, as `DeleteChannel` does; the webhook post and bot send limits are per server process, as the server's other limiters are; a deleted webhook's waiting posts are erased by the hourly sweep, so within an hour.

## Problem

Moose communities have no automation. A team cannot have a bot answer commands, have CI or monitoring post into a channel, or pass channel events to another service, which other chat platforms offer and users miss most after voice and notifications (owner's list, 2026-12-15). The usual server-side design would give the server plaintext, which records 0002 and 0003 rule out. Signal: communities with a bot or webhook, unknown now (none can exist).

Non-goals: bots in voice calls; bots in direct or group conversations; a bot marketplace or hosted bots; rich embeds and buttons (the "richer messages" work may add them; bots then use them as members do); a Discord- or Slack-compatible bot API beyond accepting their simplest incoming webhook body.

## Requirements and acceptance criteria

Sources: the owner's accepted plan (project chat, 2026-12-15), quoted in record 0007 as outcomes 1 to 6.

- **R1 Bot identity (outcome 1, 2).** A bot is an account of one device, whose chain of steps and key are made and kept only on the machine its owner runs it on. *Given* `moose-bot init --name Weather`, *then* a state file holds the keys and `moose-bot card` prints a code; the server never receives a private key.
- **R2 Adding a bot (outcome 3).** An admin with Manage Server pastes the card, ticks channels and permissions, and signs `AddBot`. *Given* the bot is granted View and Send in #ops only, *then* its devices join #ops's group and no other; *and* a moderator without Manage Server is refused; *and* an admin who cannot send in #ops cannot grant Send there (no escalation); *and* a card whose signature fails is refused.
- **R3 Least privilege (outcome 1, 3).** A bot's permissions in a channel are exactly its grant (within View, Send, Read History, Attach, Embed); @everyone, roles and overwrites never widen or narrow them; it holds no community permissions. *Edge:* a channel created after the bot was added, which @everyone can view, is not readable by the bot.
- **R4 Bot-authored entries.** A bot may sign only `Leave` and steps of its own account (`Account`), which can change nothing but its name; the log has no deletion of one's own messages (`DeleteMessage` needs Manage Messages, which a bot never holds). *Given* a bot signs `CreateInvite`, *then* every client and the server refuse it.
- **R5 Revocation (outcome 6).** `RemoveBot` (or a kick or ban) removes the bot from every channel group at once, by the same path as a kick. *Given* a removed bot, *then* it reads nothing sent after, and its identity cannot `Join` through an invite or open policy; `AddBot` can bring it back.
- **R6 Visible (outcome 1, 3).** Every member sees a "Bot" badge on bot members and messages, and each channel lists the bots that can read it. *Given* a bot granted #ops, *then* #ops's header shows it and #general's does not.
- **R7 Audit (outcome 6).** Every `AddBot`, `EditBot`, `RemoveBot`, `CreateWebhook`, `RotateWebhook`, `DeleteWebhook` appears in the community's audit list with author and time; each is a signed log entry.
- **R8 Incoming webhook (outcome 4).** A member with Manage Channels and Send in a channel creates a webhook and sees its URL once. *Given* `POST /v1/hooks/<id>/<token>` with `{"content":"deploy done"}` (or Slack's `{"text":…}`), *then* the server answers 204 and the text appears in the channel, encrypted, labelled with the webhook's name, within seconds while a relayer is online. *Edge:* a wrong token, a deleted webhook, or a rotated-away token gets 404 with no hint which; an empty or over-4,000-character body gets 400.
- **R9 Relaying (outcome 4).** Posts are encrypted by the webhook's named bot, else by any online member app that may send in the channel. *Given* two member apps online, *then* each post appears once. *Given* no relayer online, *then* posts wait up to 24 hours and appear when one connects; older ones are deleted unsent.
- **R10 Webhooks read nothing (outcome 4).** A webhook URL can only add posts: no endpoint returns channel content or post status beyond 204/4xx.
- **R11 Commands (outcome 6).** *Given* a bot listing `/weather` can read #general, *when* a member types `/weather paris` there, *then* the bot receives name `weather`, args `paris`, the channel and the sender; other members' apps show "used a command for Weather" and cannot open it.
- **R12 Outgoing events (outcome 5).** The bot's runner delivers each decrypted message in its channels to its code (Rust callback, TypeScript event) and, when `--forward <url>` is set, POSTs it as JSON with an `X-Moose-Signature: sha256=<hex HMAC>` header, from the owner's machine.
- **R13 Rate limits (outcome 6).** The server refuses a bot's sends beyond 1 a second (burst 10), and a webhook's posts beyond 30 a minute (burst 10) with 429 and `Retry-After`; at most 100 posts wait per webhook (429 past that).
- **R14 Rotation (outcome 6).** `RotateWebhook` gives a new URL; the old token stops working at the next request after the entry lands. A bot's keys rotate by its owner making a new bot and swapping it (`EditBot` can't change identity).
- **R15 SDK (outcome 2).** A Rust crate (`moose-bot`, library and CLI) and a TypeScript package (`@moose/bot`) that runs the CLI and speaks JSON lines; documented with a runnable example.

Quality targets: a webhook post reaches members within 5 s while a relayer is online (test server, measured in the end-to-end test); posting costs the server one insert and one event; the bot runner reconnects within 30 s after a dropped connection (backoff 1 s doubling to 30 s).

## Options and decision

See [record 0007](../adr/0007-bots-and-webhooks.md): bots are members with a signed `bot` record and per-channel grants; webhooks are log objects whose posts a named bot or any eligible member app encrypts. Rejected: bots as ordinary members fenced by overwrites (one missed overwrite leaks a channel), server-side bots and server-encrypted webhooks (the server would read channels).

Smaller choices:
- **Operator switch `MOOSE_BOTS`** (`true`/`false`, default `false` in the first release with bots): while off, the server refuses `AddBot`, `EditBot`, `CreateWebhook` and `RotateWebhook` and `/v1/hooks` answers 404; `RemoveBot` and `DeleteWebhook` stay accepted, so bots and webhooks added while it was on can always be removed. Apps of that release replay the new kinds whatever the switch, so a later release can turn it on by default once apps in use understand them. This follows the project's rule that log formats change by staged migrations after a release (design 0001, Rollout) and its other switches (`MOOSE_HUB_MOVES`, `MOOSE_FAILOVER`); parsed by the same `switch()` and passed through `deploy/compose.yaml` as `MOOSE_BOTS: ${MOOSE_BOTS:-false}`.
- Bot address `<handle>@bot.invalid`: a bot has no home server; `.invalid` can never resolve (RFC 6761), so nothing mistakes it for a person's address.
- Command key: an X25519 key in the bot card of its own, so that it can be changed alone.
- TypeScript SDK as a wrapper over the CLI (JSON lines on stdio) rather than the engine compiled to WebAssembly for Node: one implementation of the protocol and of key storage, which the TypeScript side never touches.

## Design

### Context

```
admin app --AddBot/CreateWebhook (signed)--> server log --replayed by--> every client, server
bot runner (owner's machine) ==WebSocket, as a device==> server  (reads/sends like a member)
external service --POST /v1/hooks/<id>/<token>--> server queue --claimed by--> bot runner or member app
member app --Text{command sealed to bot}--> channel group --> bot runner opens it
bot runner --forward (HMAC-signed JSON)--> owner's URL
```

### Contracts

**Log entries** (`community.proto`, new `CommunityEntry.change` fields 80 to 85):

```proto
message BotCard {              // signed by the bot's device, purpose BOT_CARD
  repeated Signed steps = 5;   // the bot's whole chain of steps
  string name = 2;             // 1–32 characters
  bytes command_key = 3;       // X25519 public, 32 bytes
  repeated BotCommand commands = 4; // ≤ 25
  bytes device = 6;            // the device that signs it, which the account lists
}
message BotCommand { string name = 1; string description = 2; } // name: 1–32 of a-z 0-9 _ -; description ≤ 100
message ChannelGrant { uint64 channel = 1; uint64 permissions = 2; }
message AddBot { Signed card = 1; repeated ChannelGrant grants = 2; }
message EditBot { bytes bot = 1; repeated ChannelGrant grants = 2; Signed card = 3; } // grants: the complete set; card optional, same identity
message RemoveBot { bytes bot = 1; }
message CreateWebhook { uint64 channel = 1; string name = 2; bytes token_hash = 3; bytes relay_bot = 4; } // relay_bot empty: members relay
message RotateWebhook { uint64 webhook = 1; bytes token_hash = 2; }
message DeleteWebhook { uint64 webhook = 1; }
```

Rules (core `community`, enforced identically by server and clients): `AddBot`/`EditBot`/`RemoveBot` need Manage Server and, for each granted bit in a channel, that the author holds it in that channel; grants name existing text channels, each at most once, bits within the bot set (others refused, not masked). At most 50 bots per community; a bot counts toward the member limit. `AddBot` refuses an identity that is a member, banned, or rotated away from (`retired`); a removed bot's identity is kept in `removed_bots`, which refuses its `Join` and which a later `AddBot` clears. A webhook needs Manage Channels plus Send Messages in its channel; its id is its entry's sequence; at most 10 per channel and 100 per community; `relay_bot` must be a bot granted Send there. Deleting a channel deletes its webhooks and grants; removing a bot clears `relay_bot` of its webhooks (members relay). Conversations refuse all six.

**Message content** (`encryption.proto`, `Text` fields 40 and 41, in the range claimed for this work):

```proto
message WebhookMark { uint64 webhook = 1; }
message Command { bytes bot = 1; bytes sealed = 2; } // sealed: CommandBody, sealed box to the card's command_key, label "moose.v1 bot command"
message CommandBody { string name = 1; string args = 2; uint64 channel = 3; bytes sender = 4; }
```

A bot accepts a command only if `CommandBody.channel` and `.sender` equal the outer message's channel and authenticated sender. Apps show a `WebhookMark` message as the webhook's name with a "Webhook" badge and "relayed by <member>" when the mark names a live webhook of that channel and the sender is an allowed relayer. With any other mark it is never shown as its sender's own words, but as a post of a webhook that was removed, "relayed by <member>".

**Gateway** (`gateway.proto`):

```proto
message GetWebhookPosts {}                 // → WebhookPosts: up to 20 waiting posts the caller may relay, each claimed by this device for 60 s
message WebhookPosts { repeated WebhookPost posts = 1; }
message WebhookPost { uint64 id = 1; uint64 webhook = 2; uint64 channel = 3; string content = 4; uint64 received_at = 5; }
// Event: WebhookPostsWaiting {} — sent to the connections of identities that may relay a webhook that just got a post.
// SendMessage gains: uint64 webhook_post = 40; the post this message relays. The server deletes it in the
// message's transaction; a post already gone (relayed by another, expired, webhook deleted) answers ALREADY_DONE
// and stores nothing. Refused NOT_PERMITTED unless the caller may relay that webhook and channel matches.
```

**HTTP**: `POST /v1/hooks/{webhook}/{token}`, body JSON `{"content": string}` or `{"text": string}` (1 to 4,000 characters after trimming), at most 16 KiB. Answers: 204 queued; 400 malformed or empty or too long; 404 unknown webhook or wrong token (constant-time compare of hashes); 413 body too large; 429 with `Retry-After` past the rate or the queue cap. A repeat posts again (no idempotency key; non-goal).

**Bot runner**: `moose-bot init --name <name> [--state <dir>]`, `moose-bot card`, `moose-bot run --server <domain[:port]> [--forward <url>] [--json]`. With `--json`, stdout carries one JSON object per line: `{"type":"ready"}`, `{"type":"message","channel":…,"channelName":…,"id":…,"sender":…,"senderName":…,"text":…,"bot":bool}`, `{"type":"command","channel":…,"sender":…,"senderName":…,"name":…,"args":…}`, `{"type":"error","message":…}`; stdin takes `{"op":"send","channel":…,"text":…}`. The forward body is the message object; the signature key is the `forward_secret` in the state dir (32 random bytes, hex), shown by `moose-bot forward-secret`.

### Stored data

- Log entries: as every entry (append-only, kept for the community's life).
- `webhook_posts` (migration 0130_bots_webhook_posts): `space bigint NOT NULL DEFAULT 0, id bigserial PK, webhook bigint, channel bigint, content text, received_at bigint, claimed_by bytea NULL, claimed_until bigint`, index on `(space, webhook, id)`. Written by the HTTP handler; deleted by the relaying send (same transaction), by deleting or rotating the webhook (rotation keeps posts already accepted), and by an hourly sweep after 24 hours. Growth bounded by 100 per webhook × 100 webhooks. Readable only through `GetWebhookPosts` by eligible relayers.
- Bot state file (`<state>/bot.json`, mode 0600, on the owner's machine): the account's steps, the device's and the command secret keys, the forward secret, and the engine snapshot.

### Dependencies

The runner calls the community server (WebSocket; reconnect with backoff 1 s doubling to 30 s) and, for `--forward`, the owner's URL (10 s timeout, 3 tries at 1/3/9 s, then logged and dropped). It uses `tokio`, `tokio-tungstenite`, `reqwest`, `hmac`, `serde_json`, already in the workspace's lockfile; `tokio-tungstenite` moves from test-only to runtime for this crate (needs the owner's yes: open question 1, delegated). The TypeScript package has no dependencies.

## Risks and threat model

Failures without an attacker:
- No relayer online: posts wait (R9), then expire after 24 h; the webhook settings show the waiting count (the sweep logs how many expired).
- Two relayers race: the claim and the delete-in-transaction give one message per post; a send after the post is gone stores nothing.
- Bot runner restarts mid-send: the engine's send id makes the retry one message; a relayed post uses a send id derived from the post id.

Threats (STRIDE):
- *Spoofing* a bot: `AddBot` requires the bot-signed card; an admin pasting a card from someone else adds that someone's key, which only reads the granted channels (the admin's choice). Spoofing a webhook label: only an allowed relayer's message shows the label, and the relayer is shown.
- *Tampering*: entries are signed and hash-linked; command boxes bind channel and sender.
- *Repudiation*: every bot and webhook change is a signed entry in the audit list.
- *Information disclosure*: webhook plaintext at the server until relayed (accepted; record 0007 consequence; admin page notice). A token in logs: request paths with `/v1/hooks/` are logged without the token; a reverse proxy in front may log full paths, which the self-hosting guide says. The token hash in the log is a SHA-256 of 32 random bytes, not reversible.
- *Denial of service*: per-webhook and per-bot rate limits, queue cap, body cap, the gateway's per-connection limit for `GetWebhookPosts`.
- *Elevation*: grants checked against the author's own channel permissions; bots hold no community permissions and may author only three entry kinds; `relay_bot` must hold Send.

Personal data: webhook content may carry personal data; purpose is delivery; kept until relayed or 24 h; readable by the server operator and the relayer; erased by delivery, or by the hourly sweep within an hour of the webhook's deletion and after 24 h. No backup policy changes (posts are in the main database like messages).

## Test strategy

- Core unit tests (`crates/log/src/community/tests.rs`): readers of two channels with no overwrites, the bot granted only the lower-numbered one: the other's readers hold none of the bot's devices, run both by replaying from the start and by `ReaderTracker::observe` taking the `AddBot` and the `EditBot` that changes the grant; `hides_from_a_bot` true where a bot lacks View while `everyone_may_view` stays true; grant evaluation ignoring roles and overwrites; escalation refused; bad card refused; bot-authored entry kinds; removal and `Join` refused after; channel deletion drops grants and webhooks; webhook limits and `relay_bot` rule; readers include the bot only for granted channels (encryption tests).
- Core: command seal and open round trip with channel/sender binding (unit).
- Server integration (`crates/server/tests/`): webhook endpoint answers (204, 400, 404 for wrong token, after rotation and for every hook while `MOOSE_BOTS` is off, 413, 429); queue claim gives each post to one device; relayed send deletes the post and a second relay gets ALREADY_DONE; a bot's send rate; expiry sweep.
- End to end with the engine (`crates/server/tests/client.rs` style, through `moose-bot`'s runner as a library): a bot added by an admin reads only its channel, answers a command, relays a webhook post; a member engine relays when no bot is named; removal stops reads.
- TypeScript package: a Node test against a stand-in CLI that speaks the JSON-lines protocol.
- Browser (Playwright): an admin adds a bot by card and the badge and channel list show it; creating a webhook shows the URL and a post appears labelled.
- Must pass before shipping: `cargo test --workspace`, `cargo clippy`, web build and the browser suite.

## Rollout and way back

Every merge to `main` publishes the `latest` image, so each step is live for self-hosters on `latest` once merged; the whole branch merges at once, after S6. Stage 1 (this release): apps replay the new kinds; servers refuse them unless the operator sets `MOOSE_BOTS=true`, which the self-hosting guide says to do only once members' desktop and Android apps are on this release (the web app updates with the server). Stage 2 (a later release): the default becomes `true`. The owner's server is deployed with the switch off and turned on there once the desktop and Android apps of this release are published and its members have them. Signals: entries refused for the switch (logged), webhook posts expired unsent (sweep log). Way back: with the switch off nothing new is written, so a revert is safe. Once a community holds a bot or webhook entry, reverting leaves clients unable to replay its log; the way back is a forward fix. Point of no return: the first `AddBot` or `CreateWebhook` accepted by a server with the switch on.

## Steps

S1. feat(core): bots as members with per-channel grants — delivers R2, R3, R4, R5 (log part), R7 (entries); readers computed per channel for bots (both the `OpenPermissions` cache and the per-member update's shortcut skip them); the members' viewers list counts a bot without View there as restricting the channel (`everyone_may_view` stays about people, so the trust pause is unchanged); the server refuses `AddBot` and `EditBot` unless `MOOSE_BOTS=true` (`RemoveBot` stays accepted), and `deploy/compose.yaml` passes it — proven by core unit tests and a server test of the switch — after none — ~750 lines — way back: revert while no server has the switch on
S2. feat(server): webhooks in the log, the hook endpoint, its queue and rate limits — delivers R8, R10, R13, R14 — proven by server integration tests — after S1 — ~800 lines — way back: revert while no server has the switch on
S3. feat(client): command sealing, webhook marks and relaying in the engine and wasm — delivers R9, R11 (engine part) — proven by engine end-to-end tests — after S2 — ~600 lines — way back: revert while no server has the switch on
S4. feat(bot): the moose-bot runner and CLI, and the TypeScript package — delivers R1, R12, R15 — proven by end-to-end test with a real server, Node test — after S3 — ~900 lines — way back: revert; nothing stored server-side
S5. feat(web): manage bots and webhooks, badges, channel bot list, commands and webhook labels — delivers R2 (UI), R6, R7 (view), R8 (UI), R11 (UI) — proven by browser test — after S4 — ~900 lines — way back: revert — worth shipping alone
S6. docs: bots and webhooks guide — delivers R15 (docs) — proven by running the guide's example — after S5 — ~200 lines — way back: revert

## Open questions

1. May `moose-bot` use `tokio-tungstenite` at runtime (today a test-only dependency of `moose-server`, 0.29 in the lockfile)? Recommended: yes; it is the WebSocket client the server's own tests already run against this gateway. Delegated by the owner (2026-12-15); taken.
2. Staging: a switch off by default and a two-release rollout (recommended), or bots on at once, breaking older desktop and Android apps in any community that adds a bot. Delegated; the switch and staging are taken.
