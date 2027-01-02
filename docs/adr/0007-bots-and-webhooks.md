---
status: accepted
date: 2026-12-15
decision-makers: Nick (project owner)
---

# Bots and webhooks as end-to-end encrypted members

## Status and changes

- 2026-12-15: drafted; status proposed until the plan's review and the branch review pass. The owner asked for the build ("Want me to start building this after the current work?" answered "If you can do it in parallel with other agents. Then do so", 2026-12-15).
- 2026-12-16: accepted; both reviews passed, the build merged to main (pull request #21) and ships in 0.3.0 with `MOOSE_BOTS` off by default.
- 2026-12-24: still off by default in 0.11. The step in item 9 that turns it on hasn't been taken: it is the owner's decision. Bots and webhooks don't follow a community that moves to another server, also when it moves there by itself (docs/other-servers.md).
- 2027-01-01: webhooks are removed. They were the one feature where the server saw text. Scripts and monitoring tools post with `moose-bot post` instead, so items 4 of the outcomes and 5 and 6 of the decision, and what else is said of webhooks here, no longer hold. Old `CreateWebhook`, `RotateWebhook` and `DeleteWebhook` log entries still replay, as nothing, and servers take no new one.

## Context and Problem Statement

Communities want automation: a bot that answers commands, a CI system or monitoring tool that posts into a channel, and a way to send channel events to another service. Every channel is end-to-end encrypted with MLS (record 0003), and permission changes are entries in a signed, hash-linked log that every client replays, so the server alone cannot add a reader (record 0002, design 0001 "The signed community log"). The usual design for bots (the server reads channels and calls the bot over HTTP) would break both: the server would need plaintext.

The plan the owner accepted (project chat, 2026-12-15) states the outcomes:

1. Bots are real members with their own identity and device keys, joining MLS groups like a person, reading only channels they are added to, shown with a "Bot" badge.
2. Bots run where their owner chooses, using an SDK shipped with Moose (Rust core plus TypeScript). The server never holds a bot's keys.
3. Admins grant scoped permissions: adding a bot is a signed log entry listing exactly which channels it may read or post in, and every member's app shows which bots can read a channel.
4. Incoming webhooks are post-only, one channel each, with a secret URL. Posts are encrypted by a bot device the admin names, or by any online member's app. They are labelled as webhook messages and a webhook reads nothing.
5. Outgoing events go through a bot that decrypts on its own machine.
6. Per-bot rate limits, rotatable secrets, instant revocation from every group, an audit entry for every bot action, and slash commands sent as encrypted messages only the bot reads.

The choice fixes new log entry kinds, a new member kind every client must evaluate the same way, a stored queue holding webhook plaintext, and a public HTTP endpoint. Stored logs and every client will depend on the entry formats, so the choice is expensive to reverse.

## Decision Drivers

1. **Servers still see ciphertext only** for channel content, and cannot add a reader (records 0002, 0003).
2. **Least privilege:** a bot reads and posts only where a signed grant says, and gains no admin power.
3. **Visible:** every member can see which bots read a channel; every bot change is a signed, attributable entry.
4. **Easy:** an admin adds a bot by pasting one code and ticking channels; a webhook is one URL.
5. **Reuse** what the protocol already has (members, permissions, readers, MLS groups) rather than a second access system (owner's reuse rule, 2026-12-09).

## Considered Options

1. **Bots as log members with per-channel grants (chosen).** A new `AddBot` entry, signed by an admin, makes the bot's identity a member whose permissions are only its grants. Readers, groups and server checks follow from the existing permission evaluation.
2. **Bots as ordinary members managed with roles and overwrites.** No new entry kinds: the bot joins with an invite, and admins deny it @everyone's channels by overwrites.
3. **Server-side bots.** The server holds a bot key and decrypts for bots it hosts.
4. **Webhooks encrypted by the server.** The server joins channel groups as a device to encrypt webhook posts.

## Decision Outcome

Option 1 for bots; webhooks are log objects whose posts a bot or a member's app encrypts (not option 4).

1. **A bot is a member with a `bot` record.** `AddBot` carries a *bot card* the bot signed with its identity key: its identity document, a display name, the X25519 key commands are sealed to, and its command list. The entry's author must hold Manage Server, and every permission granted in a channel the author must hold in that channel. The bot gets no roles, and role, @everyone and member overwrites do not apply to it: in each channel it holds exactly its grant, limited to View Channel, Send Messages, Read Message History, Attach Files and Embed Links. Its community permissions are none.
2. **Readers follow automatically.** The MLS readers of a channel, the shared-group assignment and the server's send checks all evaluate `channel_permissions`, so a bot's devices join exactly the groups of granted channels and leave them when a grant or the bot is removed. The reader computation assumes a member's permissions are the same in every channel no overwrite touches, in two places: the `OpenPermissions` cache of whole recomputes and the per-member update when one member joins or changes. Bots are computed per channel in both. The members' list of who reads a channel counts a bot without View there; `everyone_may_view`, which decides the trust pause, stays about people, since a hidden removal in a channel a bot can't read leaks nothing to it. `EditBot` replaces the grants (and may replace the card); `RemoveBot` removes it. A removed bot's identity may not `Join` as a person; only a new `AddBot` brings it back.
3. **A bot authors only its own housekeeping:** `Leave` and `UpdateIdentity` of its own document. The log has no deletion of one's own messages (`DeleteMessage` needs Manage Messages, which a bot never holds). Every other entry from a bot is refused.
4. **Bots are community-only.** Conversations (direct and group) refuse `AddBot` and webhooks.
5. **Webhooks are log objects.** `CreateWebhook` names a channel, a name, the SHA-256 of a 32-byte secret token, and optionally a bot that encrypts its posts; `RotateWebhook` replaces the token hash; `DeleteWebhook` ends it. Author of `CreateWebhook` and `RotateWebhook`: Manage Channels and Send Messages in that channel; of `DeleteWebhook`: Manage Channels, as for deleting the channel. The URL is `https://<server>/v1/hooks/<webhook>/<token>`; the server checks the token against the hash in its replay of the log.
6. **Posts are queued in plaintext until encrypted.** The sender gives plaintext; the server keeps it at most 24 hours, deletes it in the same transaction that stores the encrypted message, and hands each post to one relayer at a time (a 60-second claim). The relayer is the named bot, else any member's app that may send in the channel. The message carries a `webhook` marker; apps label it with the webhook's name and show who relayed it.
7. **Commands are sealed to the bot.** A `/name args` typed where a bot that lists `name` can read is sent as an MLS message whose text holds only a `Command` sealed to the bot's command key, binding the channel and the sender inside the box. Other members see that a command was used for that bot, not which or its arguments.
8. **Outgoing events are the bot's.** The SDK delivers decrypted messages to the bot's code; its runner can forward each to a URL the owner sets, signed with HMAC-SHA256, from the owner's machine.
9. **Staged behind a switch.** Servers refuse `AddBot`, `EditBot`, `CreateWebhook` and `RotateWebhook` and the hook endpoint unless the operator sets `MOOSE_BOTS=true` (default `false` in the first release), so apps that cannot replay them are not stopped by a community adding a bot. `RemoveBot` and `DeleteWebhook` stay accepted, so bots and webhooks added while it was on can always be removed. A later release turns it on by default.
10. **Limits:** the server rate-limits each bot's sends and each webhook's posts, and caps each webhook's queue. The audit view lists every bot and webhook entry with its author and time, from the signed log.

### Consequences

- Good: no second access system; revocation is one entry and reuses the removal path that already re-keys groups.
- Good: the server never decrypts a channel; webhook plaintext exists on the server only between receipt and encryption, at most 24 hours.
- Bad: a webhook post is plaintext at the server until relayed; a channel that must never touch the server in plaintext should not use a webhook. The admin page says so.
- Bad: a relayer could send other text under a webhook's label; apps show the relayer beside the label, and only the named bot or a member who could send in the channel anyway can relay.
- Bad: a bot sees everything in its granted channels, as a member would. Admins should treat adding one like adding a person.

### Confirmation

Core tests on the log rules (grants, escalation, bot-authored entries, revocation, readers); server tests on the webhook endpoint, queue and limits; an end-to-end test where a bot run by the SDK answers a command and relays a webhook post; a browser test where an admin adds a bot by its card.

## Pros and Cons of the Options

### Bots as log members with per-channel grants (chosen)

- Good, drivers 1, 2, 3, 5: grants are signed, replayed by every client, and feed the existing reader computation.
- Bad: new entry kinds every client must understand (first release with bots; older apps refuse the entry and stop at it, as with any new kind).

### Bots as ordinary members with roles and overwrites

- Good: no format change.
- Bad, driver 2: least privilege depends on admins adding a deny overwrite to every channel, including channels created later, which @everyone can view by default. One missed overwrite leaks a channel. Bad, driver 3: nothing marks the member as a bot.

### Server-side bots

- Bad, driver 1: the server holds a key that reads channels.

### Webhooks encrypted by the server

- Bad, driver 1: the server would be a reader of every channel with a webhook.
