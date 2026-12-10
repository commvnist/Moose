# ComVOIP architecture, services and user experience

- **Status:** in review
- **Owner:** Nick (project owner)
- **Approvers:** Nick
- **Changes:** 2026-12-09 first draft; same day, signed permission log, server-derived identity URLs, removal enforcement and channel size after review. 2026-12-09 revision 2: weak points closed instead of accepted, open questions settled by the owner's delegation, one-step setup added (see "Changes in revision 2"). Same day, during S2: disputed owners lose their powers, rotated-away keys never rejoin, disputed keys rejoin only by a newer invite, gossip chain handling moved to S5, server clock check added to S3. Same day, during S4: contract 4 rewritten to the endpoints as built (passkey and password start and finish, me, sign-out, vault listing; claim as an admission field), `account_sessions`, `account_admissions` and `ceremonies` added to stored data, and S4's PRF check across browsers moved to S7, where the first browser client exists. Same day, during S5: S5 split into S5a (encryption core) and S5b (gossip handling); the server is no MLS external sender; message sealing with epoch keys and the measured group size recorded under "Encryption follows the log". Same day, during S5b: the server accepts a relayed or old entry only with an accompanying vouch of exactly that entry by a member before and after it (a stored attestation names a head, not each entry, so it no longer vouches), and never an entry more than 5 minutes ahead of its clock; log entries are capped at 16 KiB so a sealed message always carries the head entry; the client's catch-up, re-submission and trust warnings moved to S7. Same day, during S6: contract 6 rewritten as built (channel groups; `GetCommits`, `GetWelcome`, `GroupBehind`; `GROUP_BEHIND` replaces the second use of `STALE_EPOCH`), stored data `group_commits` and `keyring_answers` replace `group_events` and `keyring_requests`, gateway frames raised to 16 MiB with commits capped at 15 MiB, commits ordered only when their framing names the group and epoch and their sender may send, last-resort key packages, keyring claims that lapse after 5 minutes, an S7 group replacement after a commit every device refuses, and fan-out across processes through Valkey moved to its own step S6c. Same day, during S6b: the install checks that the domain reaches this machine before starting anything, `comvoipd claim-link` and `comvoipd healthcheck` added, the server stops cleanly on SIGTERM, and CI added. Same day, during S7: S7 split into the client engine (S7a), its defences and repair (S7b) and the web slice (S7c), done before S6c since one process serves a self-hosted community; `SubmitEntry` carries the device's key packages, so a joiner is addable as soon as members hear of the join. Same day, during S7c: the server serves the web app at every path the API leaves free (hashed assets cached for good, with gzip copies; a content security policy that admits only the server's own scripts and WebAssembly), `POST /v1/invite` shows an invite's community before sign-up, invite and setup links carry their secret after `#`, which never reaches the server and which the app removes once used, and the browser saves the engine's state, encrypted under a non-extractable key, before sending anything the server will keep. Same day, during S7b: `EntriesRequest` names the device asked, and only that device answers; entries a sender supplies join a member's log only once the server takes them back with the member's vouch, so the log never departs from the server's, and a server that refuses them while supplying nothing in their place stops that member sending until it reconnects; a sender has 10 seconds to answer before its message is marked "sent with an invalid community state", and one that didn't answer isn't waited on again on that connection; an entry a sender supplies that is dated over 5 minutes past the later of the carrying message's server time and the device's clock is never relayed (the message is marked); a server error that says nothing of the entries is retried 3 times (1, 3 and 9 seconds), sending held meanwhile, and then counts as a refusal; a refusal followed by the server holding another entry at that place marks the message rather than counting as hiding. Same day, during S7b: `GetAttestations` gives members the latest attestation of each current moderator, so a client judges a moderator's absence on connecting and no other members can crowd moderators out; an attestation's head is fetched from the server rather than asked of its signer; the client attests on connecting and hourly, shows trust once the server has answered both the stored attestations and its own new one (so a returning moderator is not warned of their own absence), or 10 seconds have passed (a text sent meanwhile is queued and checked when sealed), and pauses sending in channels @everyone can't view after 7 days without a moderator's attestation. Same day, during S7b: a channel's group is replaced after a commit every device refuses; group ids name the channel and the group's start epoch, channel epochs count on across groups, and messages name only the channel (see "Encryption follows the log"); the server keeps each group's start epoch. 2026-12-10, before S8: S8 goes before S6c, since S6c adds a Valkey client the owner has yet to approve and one process serves a community meanwhile; S8 split into S8a (managing a community: channels and categories, roles and permissions, channel permission overwrites, members, moderation, invites and the audit log) and S8b (the server rail and saved list, adding a server, the invite flow for an existing account). Changing a channel's permission overwrites takes Manage Roles, as the log's rules already required. During S8a: presence is built in the gateway (`GetPresence` for members, `Presence` events when an identity's first connection opens or its last one closes); S6c carries it across processes. A moderator's `DeleteMessage` names the server's message id (8 bytes, big-endian), and the server deletes that stored message in the same transaction as the entry. The audit log is built when asked for, from entries already verified, and names former members from the identity documents their entries carried. During S8b: apps served by other servers preview invites (`POST /v1/invite` and identity documents answer any origin, with a preflight for the invite), and the app's content security policy lets it connect to any server, over TLS only when the app came over TLS, since it connects directly to each server it joins. The join link is `https://{home}/join?server={host}#{code}`, so the code still never reaches a server. The vault item `servers` holds `[{server, addedAt, removedAt?}]`; devices merge it per server by the latest adding and the latest removal, and keep removals as tombstones. A server joins the list once its join lands; nothing is kept of a join that is refused or can't reach the server, which says so on the spot rather than retrying. The "Open in ComVOIP" handler (`web+comvoip:`) moved to the polish pass; a second device's use of the list is proven in S11, the first step where an account signs in on another device.
- **Records:** builds on [0001 technology stack](../adr/0001-technology-stack.md); decides through [0002 portable identity](../adr/0002-portable-identity-across-servers.md) and [0003 encrypted channels with shared history](../adr/0003-encrypted-channels-with-shared-history.md), both proposed: Nick chose each option on 2026-12-09, and the record text awaits his yes.

## Problem

ComVOIP exists so that people can run their own chat and voice servers without the server operator being able to read or hear them, and so that using it is as easy as the hosted apps people already know. The stack is chosen (record 0001). This document fixes what the system is made of, what each part does, the data it stores, and what users see.

Signal that it works once shipped: a person with no account opens an invite link and is chatting in under a minute with one decision (their display name); a self-hoster brings up a server with one command; a user homed on one server chats and talks in a community on a second, and messages and calls a friend homed on a third, with none of the three servers holding plaintext. Reading now: not possible.

Terms. A **server** is one self-hosted ComVOIP deployment at one domain. A **community** is what the app calls a "server": channels, categories, roles and members; version 1 has one community per server. A user's **home server** keeps their inbox and encrypted account backup and serves their copy of the web app (record 0002).

Non-goals for version 1: iOS (record 0001); server-to-server federation (record 0002); several communities on one server; server-side message search (search runs on the client); bots, public directories, custom emoji, threads; bridges to other networks.

## Requirements and acceptance criteria

Sources: **Req** is Nick's request of 2026-12-09; **Ease** is his follow-up the same day ("a big thing for user adoption is easy and seamless usage. The easiest setup, as close to 1 step as possible with minimal thinking"); **ADR n** is a decision record; **Delegated** is a recommendation adopted under his instruction "any open questions go with your recommendation".

| Id | Requirement | Source |
|---|---|---|
| R1 | A user has one identity that can join any number of independent ComVOIP servers. | Req, ADR 2 |
| R2 | The list of servers a user has joined is saved and appears on every device they sign in on. | Req |
| R3 | Two users can become friends whether or not they share a server, and then text and call each other end-to-end encrypted. | Req |
| R4 | A community has text channels, voice channels and categories that group them. | Req |
| R5 | A community has roles; each member holds one or more. | Req |
| R6 | A permission model decides, per member and per channel, what they can see and do. | Req |
| R7 | A community shows a member list, grouped by role, with who is online. | Req |
| R8 | Every message and call in DMs, group DMs and community channels is end-to-end encrypted, and no server alone can make itself a reader. | ADR 1, ADR 3, Nick's card choice |
| R9 | Members allowed to read history see a channel's past on joining and on each new device. | ADR 3 |
| R10 | Losing a device or a server does not lose the account. | ADR 2 |
| R11 | Group DMs of up to 10 people with text and calls. | Delegated |
| R12 | Invite links, with optional expiry and use limit. | Delegated |
| R13 | Moderation: kick, ban, timeout, delete others' messages, audit log. | Delegated |
| R14 | Encrypted attachments up to 100 MB by default, configurable. | ADR 1 item 11; size delegated |
| R15 | A new user goes from an invite link to chatting with one decision: their display name. Everything else (keys, home server, backup) is automatic. | Ease |
| R16 | A self-hoster brings up a working server with one command given a domain name, with TLS, calls and the first owner account handled automatically. | Ease |

Key examples (start, action, result). ⚠ marks the edge most likely to go wrong.

- **R1.** Alice, homed on `a.example`, opens an invite to `b.example` and taps "Open in ComVOIP"; her own app shows the community and "Join". She taps it and is a member, with no sign-up. On a browser where her app never ran, she types `alice@a.example` on the invite page instead and lands in her own app with "Join". ⚠ `b.example` is offline: "b.example can't be reached right now. We'll keep trying." and nothing is saved.
- **R2.** Alice joins B on her laptop, then signs in on her phone; B is in her list. ⚠ She leaves B on the phone while the laptop is offline; when it comes back, B disappears there too (the list merges per server with tombstones).
- **R3.** Alice adds `bob@c.example`; Bob accepts; Alice sends "hi" and starts a call; Bob hears her. ⚠ Bob's home is down: Alice sees "Waiting to deliver" and the app retries.
- **R4.** An admin creates category "Games" and drags "#chess" and voice channel "Chess voice" into it; members see both under "Games".
- **R5/R6.** Mods hold Manage Messages; Carol is a Mod, Dave is not. Carol can delete Dave's message; Dave can't delete hers. ⚠ "#staff" denies View Channel to @everyone and allows Mods: Dave doesn't see it, and a server that proposes adding his devices without a signed change is ignored by every staff client.
- **R7.** Online members appear under their highest hoisted role, offline below. ⚠ A member who cannot view the current channel isn't listed there.
- **R8.** A dump of every server database and of LiveKit's memory during a call holds no plaintext and no key; the server creating a role for itself and proposing its device gets no keyring.
- **R9.** Frank joins with Read Message History and sees "#general" from its start once another member device is online. ⚠ Without the permission he sees only messages after joining.
- **R10.** Alice loses every device; on a new laptop she uses her passkey (synced by her platform) or her password and gets her identity, friends and server list back, then revokes the lost devices.
- **R12.** An invite set to expire in 24 hours fails after that with "This invite has expired. Ask for a new one."
- **R13.** A banned member's devices leave every channel group; rejoining with the same identity fails with "You're banned from this server."
- **R15.** Erin has never used ComVOIP. She opens `https://b.example/invite#AbC123`, types "Erin", approves the passkey prompt, and is in "#general". `b.example` becomes her home server. ⚠ Her browser has no passkey support: she is asked for a password instead, still on the same screen.
- **R16.** On a fresh VPS with Docker and DNS for `chat.example.org`, the self-hoster runs `curl -fsSL https://raw.githubusercontent.com/commvnist/ComVOIP/main/deploy/install.sh | sudo sh -s chat.example.org`. It prints `https://chat.example.org/claim#<token>`; opening it makes them the owner. ⚠ DNS not pointing at the host yet: the script says so and stops before starting anything.

Quality targets:

| Quality | Target | Source |
|---|---|---|
| Message latency | 95% of messages reach every online member device in ≤ 300 ms, 1,000 connected devices, one host | ADR 1 (confirmed) |
| Call capacity | 20-person video call on one 4-vCPU LiveKit node, no participant's outbound loss above 2% | ADR 1 (confirmed) |
| Scale-out | Second app-server process and second LiveKit node by configuration only | ADR 1 (confirmed) |
| Community size | 1,000 members (about 3,000 devices, so up to 3,000 devices in one channel group), 200 channels, 50 roles | Delegated |
| Join time | Join and see "#general" in ≤ 3 s on 4G, excluding history | Delegated |
| Onboarding | Invite link to first message in ≤ 60 s for a new user (R15) | Ease |
| Availability | App and LiveKit restart within 30 s of a crash (Compose restart policy) | Delegated |
| Accessibility | WCAG 2.2 AA for the web app | Delegated |
| Retention | Ciphertext kept until deleted by sender, moderator or a per-community setting; undelivered handshake messages dropped after 30 days | Delegated |

## Options and decision

1. **Identity across servers** (record 0002, proposed; option chosen by Nick): portable identity key with a home server, over server-to-server federation, one account per server and pure peer-to-peer.
2. **Channel encryption and history** (record 0003, proposed; option and signed permission changes chosen by Nick): MLS epoch keys shared by members, with all community state in a signed log, over plain MLS, unencrypted channels, a server-held key, and server-held roles.
3. **Service layout: one Rust binary, split into modules.** Modules can be split into processes later without changing any outward contract, so this is cheap to reverse. One container suits one-person self-hosting (ADR 1 driver 2); processes are stateless apart from WebSockets, so scale-out adds identical processes behind Caddy.
4. **Web login: passkey with the PRF extension by default, OPAQUE password as fallback** (changes record 0002 item 3, recorded there). Drivers: one-step onboarding (R15), recovery without a written recovery key (R10), and the server never learning a secret. A passkey's PRF output unwraps the account vault, platforms sync passkeys across a person's devices, and creating one is one system prompt. Passwords stay for browsers without PRF and for the packaged apps (record 0001 item 9).

## Design

### Context

```mermaid
flowchart LR
  subgraph Device["User device (browser; later Electron, Android)"]
    UI["React app"] --> Core["Rust core in a Web Worker<br/>identity, log replay, MLS, vault crypto"]
  end
  subgraph S1["Home server a.example"]
    C1["Caddy"] --> A1["comvoipd"] --> P1[("PostgreSQL")]
    A1 --> V1[("Valkey")]
    C1 --> L1["LiveKit"]
  end
  subgraph S2["Community server b.example"]
    C2["Caddy"] --> A2["comvoipd"] --> P2[("PostgreSQL")]
    A2 --> V2[("Valkey")]
    C2 --> L2["LiveKit"]
  end
  Core -- "WebSocket + HTTPS (CORS)" --> C1
  Core -- "WebSocket + HTTPS (CORS)" --> C2
  UI -- "WebRTC (encrypted frames)" --> L2
  A2 -. "GET identity document (public)" .-> C1
```

Every server runs the same software. It is the home server of its own accounts, the host of its community, and the host of DMs its users start. Clients connect to each server directly; servers only read each other's public identity documents.

**Where the app's code comes from.** Each server serves the web app at its own origin, but a user's keys live only in their home server's origin (browser storage is per origin). Visiting another server's page in a browser runs that server's code with none of the visitor's keys; it can only offer "Open in ComVOIP", which hands the invite to the visitor's own app through a registered `web+comvoip:` link handler, or "Join as a new user here" (R15). A hostile community server therefore cannot change the code that holds a visitor's keys. Users who don't trust their own home server's code use the packaged apps.

### Services inside `comvoipd`

One Rust binary (tokio, axum, sqlx). Each module owns its tables; others call it through a Rust interface.

| Module | Job | Owns |
|---|---|---|
| `gateway` | One WebSocket per device: authentication, subscriptions, event delivery, presence, rate limits. Fans out across processes through Valkey. | sessions (memory, Valkey) |
| `identity` | Device-key login; identity documents (serve, accept updates from their owner, verify, cache remote ones); revocation. | `identities`, `devices` |
| `account` | Home accounts: passkey (WebAuthn with PRF) and OPAQUE registration and login; the encrypted vault; claim token for the first owner. | `home_accounts`, `passkeys`, `vault_items` |
| `directory` | Inbox (friend requests, conversation invitations, welcomes). | `inbox_items` |
| `community` | The signed community log: checks each entry with the shared core, appends it, keeps the replayed state in memory; attestations; ban prefixes; audit view. | `governance_log`, `attestations`, `ban_prefixes`, `member_presence` |
| `delivery` | MLS delivery: one commit order per group, key packages, stored ciphertext, keyring request claims, `GroupBehind` hints. | `groups`, `group_commits`, `messages`, `key_packages`, `keyring_answers` |
| `conversations` | DMs and group DMs hosted here. | `conversations`, `conversation_members` |
| `calls` | Voice state, LiveKit tokens, the call's MLS group. | `voice_states` |
| `media` | Encrypted attachment blobs. | `blobs` |
| `push` | Content-free wake-ups (FCM, UnifiedPush), used from the Android release. | `push_targets` |

Alongside: LiveKit, PostgreSQL 18, Valkey 9, Caddy.

### The signed community log

All community state is a log of entries, each signed by the identity key of the member who made it over its content and the previous entry's hash, rooted in the owner's founding entry. Entry kinds: Found, SetCommunity (name, icon, join policy, retention), CreateCategory/EditCategory/DeleteCategory, CreateChannel/EditChannel/DeleteChannel/MoveChannel, CreateRole/EditRole/DeleteRole/MoveRole, SetMemberRoles, SetOverwrite, CreateInvite (with the hash of its secret code, expiry, use limit), RevokeInvite, Join (by invite, revealing the code; or signed by the joiner alone while the join policy is open), Leave, Kick, Ban, Unban, Timeout, SetNickname, DeleteMessage (moderator), RotateIdentity.

- The server and every client replay the log with the same Rust function (`core::community`), which applies each entry only if its signer was entitled to make it at that point. The server refuses entries that don't replay; clients trust only state they derived themselves. Nothing that decides who can read, or what the community looks like, is a plain server write.
- Invite links carry the founding entry's hash (`#root=`); the vault stores it per server; clients refuse a log with another root.
- **Head gossip.** Clients gossip only entries the server has accepted: every encrypted message's signed plaintext carries the sender's latest accepted log entry (sequence, hash, whole signed entry). A receiver that already holds that entry does nothing. Otherwise it fetches the entries in between from the server and asks the sender, inside the group's encrypted messages, for whatever the server does not supply; it accepts the head only once the chain replays from its own log, and re-submits entries the server lacked (which also heals a server restored from an old backup). The server accepts an entry not signed by the submitter, or timed more than 5 minutes before its clock, only when it extends the head and an accompanying vouch (an attestation of exactly that entry's sequence and hash, signed for its own purpose so it never passes as a head attestation) by a member both before and after it vouches for it, so neither a relay nor a joiner can backdate a join, while an author who alone still holds an entry can restore it; an entry timed more than 5 minutes ahead of the server's clock is never accepted, since every later entry would be refused until its time. A client that re-submits signs such a vouch for each entry. Members ask one another for missing entries inside the group (`EntriesRequest`, `EntriesDelivery`), at most 40 KiB of entries per answer, and a log entry is at most 16 KiB, so an answer always seals beside the gossiped head entry. When the server supplies a different signed entry at the same sequence whose chain also replays, the receiver follows the server's entry and marks the gossiped entry's author as equivocating: two signatures by one author over the same predecessor prove it. It stops sending in the community, with "This server may be hiding changes", only when the server supplies nothing at that sequence and refuses a chain that replays; it marks a sender's message "sent with an invalid community state" only when the sender cannot supply a chain that replays. A made-up or conflicting entry therefore stops no one, and a withheld entry is recovered from any up-to-date sender.
- **Attestations.** Each member client signs, at most hourly while online, an attestation of the head it holds. Attestations are not log entries: the server keeps only the latest per signer (`attestations`), so they never grow the log. A client treats an attestation's head like a gossiped head (its entries fetched from the server, which keeps and forwards only attestations of heads it holds, then replayed); an attestation counts toward the clocks below only once its head replays in the receiver's log. A client shows "This server hasn't shown recent activity from a moderator" when it has seen no attestation from a member holding Kick, Ban or Manage Roles for 24 hours, and pauses sending in channels @everyone cannot view after 7 days without one. A server hiding a kick from some members must hide every message and attestation of every up-to-date member, and can do so for at most 7 days in restricted channels before those channels pause.
- **Identity rotation.** A RotateIdentity entry carries a rotation statement signed by the identity's recovery key (record 0002). Replay moves every role, ownership and membership from the old key to the new one and refuses entries signed by the old key from that point. Any member's client submits the statement to each community it shares with the rotated user. Rotation also re-keys the account: a new vault key sealed to the recovery key only, every other wrapping, passkey and password record deleted, and every home-account session ended, so nothing the thief opened holds the new identity key; the user then adds a new passkey or password. The recovery private key is never in the vault or anything a sign-in opens (record 0002 item 1). Conflicting rotation statements signed by the same recovery key mark the identity disputed; replay then deterministically removes the identity's roles and membership in every community; any of its keys may rejoin only by an invite created after the dispute, so someone vouches for it again; and contacts re-verify only for DMs (record 0002 item 10). A disputed owner keeps the owner's place, so the community still has one, but holds no owner powers. A key rotated away from in a community's log never joins that community again; a community learns of rotations only from its own log.
- Growth: ~10 entries a day at the target size; a community of 1,000 members replays a year's log (~4,000 entries) in well under the join-time target (measured by the core's benchmark).

### Contracts

All client contracts are Protocol Buffers messages in package `comvoip.v1`; fields are added, never renumbered or reused; a breaking change gets `comvoip.v2` served beside `v1`. Requests carry a `request_id`; a repeat within 24 hours returns the first result. Errors carry a code, a message the app can show, and a log reference. Errors people meet say what to do next: `NOT_PERMITTED` "You don't have permission to do that. Ask a server admin.", `RATE_LIMITED` "Slow down. Try again in 8 seconds.", `SERVER_UNREACHABLE` "b.example can't be reached right now. We'll keep trying.", `BANNED` "You're banned from this server.", `INVITE_EXPIRED` "This invite has expired. Ask for a new one."

1. **Identity document** (public HTTPS): `GET https://a.example/.well-known/comvoip/id/{name}` → `Signed { body: IdentityDocument { identity_key, recovery { sign_key, seal_key }, address, devices[] (each a signed DeviceCertificate), revoked_devices[], version, display_name }, signature }`. Cacheable 5 minutes. Clients pin the recovery key on first sight; they accept a higher `version` only if signed by the current identity key with the same recovery key. `RecoveryChange { identity_key, new_recovery }`, signed by the current recovery key, is the only way the recovery key changes; `RotationStatement { old_identity_key, new_identity_key }`, signed by the recovery key, replaces the identity key. Anything signed by an already-replaced recovery key that it did not already sign disputes the identity.
2. **Device login** (any server): `wss://b.example/v1/gateway` → `Challenge { nonce, server_name }` → `Auth { identity_document, device_certificate, signature(nonce ‖ server_name) }` → `Ready { session, member, head, needs_founding }`. The server verifies the chain and revocation in the presented document. To mark the home address verified it may fetch the document itself, only from `https://{home domain}/.well-known/comvoip/id/{name}` derived from the certified address, refusing non-public IP addresses, following no redirects, reading at most 64 KiB, 5 s timeout. A document's signed body is at most 8 KiB (about 40 devices and 100 revoked keys), so a Join or UpdateIdentity carrying one always fits the 16 KiB entry limit; the app removes old revoked keys when a document nears it. Errors: `BAD_SIGNATURE`, `DEVICE_REVOKED`, `BANNED`. A signed-in non-member gets `member: false` and sends a Join entry. A connection that sends nothing for 120 s is closed; clients ping, or send GetHead every 60 s from a browser.
3. **PublishIdentity** (gateway, any server the user belongs to): `PublishIdentity { identity_document }`; the server stores it if it verifies and is newer, and pushes it to every session that shares a community or conversation with the user. Pushes may arrive out of version order; clients keep the highest version. Rotation statements reach a community as RotateIdentity entries.
4. **Home account** (home server, HTTPS, JSON, binary fields unpadded base64url): `POST /v1/account/passkey/{register,login}/{start,finish}` (WebAuthn; registration asks for a discoverable passkey, so sign-in needs no user name; the client adds the PRF extension), `POST /v1/account/password/{register,login}/{start,finish}` (OPAQUE, RFC 9807), `GET /v1/account/me`, `POST /v1/account/sign-out`, `GET /v1/account/vault` and `PUT /v1/account/vault/{item}` with optimistic versions (409 returns the current item; the client merges and retries), and `POST /v1/invite { invite_code }` → `{ name, member_count }` for the invite page and for apps on other servers, which any origin may call (403 for an invite that doesn't work; the code goes in the body so access logs never hold it). Registration needs an invite to this server's community, which makes at most as many accounts as it has uses, or the setup link's claim token, which makes only the server's first account. The finishing request carries the identity document, which must name `{name}@{this server}`, and the first vault items. Errors are `{code, message, reference}` with the gateway's codes; a wrong password and an unknown name fail alike. Sessions are bearer tokens, valid 30 days from last use. Attempts are limited per network (10 a minute, 20 at once) and password attempts per account name (10 a minute).
5. **Community** (gateway): `SubmitEntry { entry, relay? { attester, attestation }, key_packages? }` (the submitting device's key packages, stored in the same transaction as an own entry that leaves its author a member, so a Join or a new device's UpdateIdentity reaches members with the device already addable; checked as `PublishKeyPackages` is) → `EntryAccepted { sequence }` or `ENTRY_REFUSED { reason }`; `GetEntries { after, limit ≤ 500 }`; `Attest { head, time, signature }`; `GetAttestations` → `Attestations` (members only: the latest attestation of each current moderator); `GetPresence` → `Online { identities }` (members only); events `EntryAppended`, `Attestation`, `Presence { identity, online }`.
6. **Channel delivery** (gateway; built in S6): each channel has one MLS group whose state the server orders but cannot read. `PublishKeyPackages` (members; ≤ 100 kept per device, each ≤ 16 KiB, plus one last-resort package) and `ClaimKeyPackage { device }` (oldest first, taken once; then the last-resort package, kept, so claiming every package never blocks a device from being added; `NOT_FOUND` when none). `SubmitCommit { channel, epoch, commit, welcome?, head_sequence }` → `CommitAccepted { epoch + 1 }`, from a device that may read and send in the channel, whose MLS framing names a group of the channel (the channel id and the group's start epoch, 8 bytes each, big-endian) at `epoch` (else `MALFORMED`): the current group, or a new group starting at the channel's epoch that replaces it (a commit to an earlier group gets `STALE_EPOCH`), accepted only when `epoch` is the group's (`STALE_EPOCH`) and `head_sequence` is no older than the group's and no newer than the log's (`STALE_HEAD`); commit and welcome together ≤ 15 MiB, so a reply carrying them fits the 16 MiB frame clients accept by default. `GetCommits { channel, from_epoch, limit ≤ 100 }` → the commits that start at `from_epoch` or later, without welcomes (pages stop past 4 MiB), the group's epoch and head, and `newest_change`, the newest entry that changed who may read the channel; `GetWelcome { channel, epoch }` for the devices a commit added, so a welcome carrying the whole tree goes only to them. `SendMessage { channel, epoch, envelope ≤ 66 KiB }` → `MessageAccepted { id, server_time }`, refused without Send Messages (`NOT_PERMITTED`), at any epoch but the group's (`STALE_EPOCH`, so each message is ordered before the commit that ends its epoch), and while the group's head is older than `newest_change` (`GROUP_BEHIND`, so no message reaches a device the log removed; the sender reconciles, commits the new head and seals again). `GetHistory { channel, before, limit ≤ 100 }` for readers only. `ClaimKeyringRequest { channel, message_id }` lets one reader answer a keyring request (`ALREADY_DONE` for the rest; a claim older than 5 minutes may be taken over). Keyring requests and answers are sent with `SendMessage { control: true }`, accepted from any reader (so members of a read-only channel get history too), stored and delivered marked `control`, and the only messages a claim may name; clients show no text from a control message. Only a reader whose identity may read history and who holds an older key answers. Events: `GroupBehind { channel, head_sequence }` when an entry changes a channel's readers, `CommitOrdered { channel, epoch, head_sequence, has_welcome }` (no commit bytes, so an event's cost doesn't grow with the commit; readers fetch it) and `Message`. Each event is encoded once and shared by every connection that sends it, and at most 16 replies that may approach the frame limit (commits, welcomes) are built or sent at once, server-wide, only for members and at most 2 of them for any one member (more are refused with `RATE_LIMITED`); a connection that hasn't taken such a reply within 30 seconds plus the time its size needs at 1 Mbit/s is closed, which gives back its share. A page of commits is chosen by the stored sizes before any commit is read. Each member may submit 64 MiB of commits and messages together at once, refilled at 64 MiB an hour (`RATE_LIMITED` past it), charged only for what is stored; over the 30 days commits are kept that bounds one member's commits to about 45 GiB, and messages to the same rate for as long as the community's retention keeps them. A page `limit` of 0 asks for the most, 100. Every event's audience is fixed when it is ordered: a channel's readers at that moment, or the members before and after a log entry, so a removed member hears of their own removal and of nothing after it.
7. **Calls** (gateway): `JoinVoice { channel | conversation }` → `VoiceToken { livekit_url, token (10 min, room-bound), call_group }`.
8. **Friends and DMs** (recipient's home server): `POST /v1/inbox/{name}` with a `FriendRequest` or `ConversationInvite` signed by the sender's identity key; limited per sender identity and per IP; refusable by the recipient's privacy setting.

### Stored data

| Table | Key | Main fields | Invariant and writer | Read index | Growth | Removal |
|---|---|---|---|---|---|---|
| `identities` | identity_key | document, version, recovery_key | version only increases; recovery key changes only by signed statement (`identity`) | key | one per known user | when nothing refers to it |
| `devices` | device_key | identity_key, certificate, revoked_at | chains to identity (`identity`) | identity_key | ~3 per identity | revocations kept 1 year |
| `home_accounts` | name | identity_key, user_handle, OPAQUE record or null | home only; name canonical lowercase (`account`) | name, user_handle | one per home user | account deletion |
| `passkeys` | credential_id | name, public key, sign count | (`account`) | name | ~2 per user | account deletion |
| `vault_items` | (name, item) | ciphertext, version | version increments by one; ≤ 1,000 items of ≤ 256 KiB (`account`) | PK | few KB per user | account deletion |
| `account_sessions` | SHA-256 of token | name, expires_at | 30 days from last use (`account`) | PK, name | ~3 per user | sign-out, expiry, account deletion |
| `account_admissions` | (invite code hash, name) | — | accounts per invite ≤ its uses, under an advisory lock (`account`) | PK | one per account | account deletion |
| `ceremonies` | id | kind, name, state | taken once, 5 minutes (`account`) | PK | in-flight sign-ins | on finish; expired rows as new ones start |
| `key_packages` | id | device_key, package | each claimed once, oldest first; ≤ 100 per device, oldest dropped (`delivery`; each server keeps its members' own) | device_key | ~100 per device | on claim, or hourly once no member lists the device |
| `inbox_items` | id | recipient, kind, signed payload | signature checked on write (`directory`) | recipient | small | on read or after 30 days |
| `governance_log` | sequence | prev hash, author, entry, signature | replays from the founding entry (`community`, via `core::community`) | sequence | ~10/day | never; it defines who may read |
| `attestations` | signer identity | head, time, signature | latest per signer (`community`) | PK | ≤ members | with membership |
| `member_presence` | identity_key | last IP prefix, last seen | (`community`) | PK | ≤ 1,000 | prefix cleared after 30 days |
| `ban_prefixes` | id | prefix, ban entry, expires_at | (`community`) | prefix | small | after 30 days |
| `groups` | channel | epoch, head_sequence, start_epoch | epoch +1 per accepted commit, compare-and-set under one ordering lock; head never moves back; start_epoch moves to the epoch a replacing group starts at (`delivery`) | PK | ≤ 200 | hourly once the channel is deleted, with its commits |
| `group_commits` | (channel, epoch) | commit, welcome, head_sequence, created_at | one commit per epoch (`delivery`) | PK | per membership change | after 30 days (a device offline longer is added again) |
| `messages` | id (ordered) | channel, sender device, epoch, envelope, server_time, control (a keyring request or answer) | accepted only at the group's epoch and once the group follows the log (`delivery`) | (channel, id) | ~100k/day at target size | sender or moderator delete, retention, hourly once the channel is deleted |
| `keyring_answers` | message_id | device_key | one answering device per request message (`delivery`) | PK | small | with the message |
| `conversations`, `conversation_members` | id; (id, identity_key) | kind, created_by | DM 2 members, group DM ≤ 10 (`conversations`) | identity_key | small | when all have left |
| `voice_states` | (identity_key, device_key) | target, muted, deafened, video | one call per device (`calls`) | target | ≤ 1,000 | on leave or disconnect |
| `blobs` | id | uploader, size, path, target | size ≤ limit (`media`) | target | by use | with message, or unreferenced after 24 h |

### Permission model

Permissions are a 64-bit set: General (Administrator, Manage Server, Manage Roles, Manage Channels, View Audit Log, Create Invite, Change Nickname, Manage Nicknames, Kick Members, Ban Members, Timeout Members), Text (View Channel, Send Messages, Read Message History, Attach Files, Embed Links, Mention @everyone, Manage Messages), Voice (Connect, Speak, Video, Share Screen, Mute Members, Deafen Members, Move Members, Priority Speaker).

Evaluation for member *m* in channel *c* (one function in the shared core, used by the server and every client):

1. The owner has everything; a member with Administrator in any role has everything.
2. *Base* = `@everyone` ∪ every role *m* holds.
3. Take *c*'s overwrites, or its category's if *c* is synced with it.
4. Apply the `@everyone` overwrite (remove deny, add allow); then the union of *m*'s role overwrites; then *m*'s member overwrite.
5. Without View Channel, every other channel permission is removed; a timed-out member loses Send Messages, Connect and Speak.

Hierarchy: a member edits, assigns or removes only roles below their highest; kicks, bans or times out only members whose highest role is below theirs; grants no permission they lack.

**Encryption follows the log.** A channel's MLS group holds the devices of members whose derived permissions include View Channel. The group's context (an MLS GroupContext extension) carries the log head it was last committed under. Each entry that changes who can view a channel is followed by a commit in that channel's group carrying the new head; entries that change nothing for a channel leave its group alone. Clients refuse a keyring request or message arriving in a channel whose group head predates the newest entry, in their own replay, that changes who can view it; commits are applied in the server's order, each checked against the replay at the head it names and never at a head older than the group's, so a lagging group catches up through them. The server is not an MLS external sender in any group: it only tells clients, by `GroupBehind`, that an entry changed who may read a channel, and a client commits an add or sends a keyring only when its own replay agrees, and before sending removes every device its replay no longer entitles. A device refuses a welcome or commit whose head it has not replayed, that names a head older than its group's, or that leaves in the group (through an add, an update or a commit's own path) any device its replay at that head does not entitle; a refused commit leaves its group at the previous epoch. The server orders only commits whose MLS framing names the channel's group and the epoch claimed, from devices that may read and send there; a commit that passes those checks yet every device refuses (made by a member's own device, deliberately) would leave the channel unable to carry messages, so a new group replaces it. A group's MLS id is the channel id and the channel epoch the group starts at (8 bytes each, big-endian), and a channel's epochs count on across its groups: a group that starts at channel epoch E is at channel epoch E + n at its MLS epoch n. Messages, keyrings and history name only the channel and the channel epoch, so they carry over from one group to the next. A device that refuses an ordered commit and may send replaces the group: it starts a group at the server's current channel epoch under the log's current head, adds every device its replay entitles, and submits that first commit at that epoch; the server orders it like any commit (the epoch must be the channel's) and records where the new group starts, and answers a later commit to the replaced group with `STALE_EPOCH`. The new group's first epoch holds only its creator and has no epoch key, so nothing is sealed there. A device that finds a commit to a newer group of its channel joins by that commit's welcome, keeping every epoch key it held, and checks the group stands where the server ordered the commit; a device the replacing commit doesn't admit (no welcome for it, or one it refuses) and that may send replaces the group in turn, keeping the keys it held; one that may not keeps its keys until a member adds it. A replacement that loses the race to another commit is dropped and the old group kept, so the device meets the refused commit again and replaces at the new epoch, unless the page of commits it fetched already holds a replacement, which it joins. A device that may not send reports the refusal and waits for one that may. Any member who may send can replace a group at any time; it costs one commit, charged to the member's byte budget like any other.

**Message sealing.** Messages are not MLS application messages. Each epoch yields a 32-byte epoch key from the MLS exporter (label `comvoip.v1 epoch-key`); a message is a `SealedBody` (group, epoch, time, content, gossip entry, nonce) signed by the sending device key, with its device certificate, encrypted with XChaCha20-Poly1305 under the epoch key, the group and epoch bound as associated data. The server stores only the `Envelope` (group, epoch, nonce, ciphertext). Members keep every epoch key they held; a new device entitled to history asks with a one-time X25519 key, and a member whose replay agrees seals the keyring to that key, so other members who see the delivery cannot use it; the receiver takes it only from a device its own replay lets read history, and a keyring never replaces a key the device holds. A keyring carries at most 800 keys, newest first, and the device pages back by asking again below the oldest epoch it received, stopping once a page is empty or reaches epoch 0, so every keyring seals beside the largest gossiped entry. A message arriving live opens only at the group's current epoch and from a device in the group now; older epochs open only as stored history, so a removed device that keeps sealing at its last epoch reaches no one live. The envelope's ciphertext is at most 64 KiB. The trade: no forward secrecy within an epoch (each commit starts one), which history sharing (record 0003) needs anyway. MLS uses OpenMLS's libcrux provider, the one that implements the X-Wing ciphersuite; a device's MLS signature key is its device key and its MLS credential its device certificate. Leaves require the head extension, so no client that ignores heads can join.

**Group size, measured** (WebAssembly in Node on a 2.1 GHz Xeon core; `comvoip_wasm.benchmark`): in a 3,000-device group, over three runs, applying another member's commit takes 189 to 227 ms, opening an arriving message about 1 ms, and committing a removal or an add 1.9 to 2.3 s when the tree is as sparse as after one bulk add (each path secret is encrypted to every leaf under a blank node; commits get cheaper as members' own commits fill the tree). The 3,000-device channel size of record 0003 stands: the measure its assumption names, commit processing, is under the 500 ms bound, and the committer's cost falls on one device's Web Worker, off the interface thread, once per membership change.

### Client architecture

```
React UI ──> app store (per server: derived community state + event stream)
   │
   └── calls ──> Rust core (Web Worker, WASM): identity and certificates, log replay
                 and permissions, MLS groups (OpenMLS), keyrings, message sealing,
                 vault crypto, OPAQUE client; encrypted local store (IndexedDB)
```

The app keeps a WebSocket to the home server, to the server on screen, and to servers with a call or recent activity; others reconnect when viewed. Decrypted messages are kept locally, encrypted at rest under a key the vault holds, for search and offline reading.

### User experience

Principle: one decision at a time, defaults for everything else, and plain words for security ("Only people in this channel can read these messages. The server can't.").

Layout (desktop and web), four columns: server rail (Home, then saved servers with unread and mention badges, "＋"); channel sidebar (categories that collapse, text channels with unread state, voice channels listing who is in them with speaking rings, the user panel with mute, deafen and settings, and a call panel during calls); chat (messages grouped by sender, replies, edits, deletes, attachments, mentions; a lock icon opens the channel's encryption details); member list (hoisted roles, then Online, then Offline). On phones the rail and channels become a left drawer, members a right drawer, a call a full-screen view.

Flows:

1. **New user from an invite (R15).** The invite page shows the community's name, icon and member count, and one field: "What should people call you?" Continue → the browser's passkey prompt → done; the user is in "#general". Behind it: the server becomes their home, the app makes the identity, recovery and device keys, wraps a random vault key with a key derived from the passkey's PRF output, uploads the vault and joins. The username is derived from the display name (made unique automatically, editable later). If the browser lacks passkeys with PRF, the same screen asks for a password instead. Later, a gentle banner offers "Save a recovery key" (dismissable, re-offered daily). The recovery private key is shown only on the device that created it, kept there encrypted at rest and never synced or vaulted, until it is saved or for 7 days, then deleted; without it the identity cannot be rotated if stolen.
2. **Existing user, invite in a browser.** The page offers "Already on ComVOIP? Enter your address": the user types `name@home` (or their home domain) and the page navigates to `https://{home}/join?server={host}#{code}`, where their own app shows the preview and "Join"; the foreign page never asks for a password. Where the home app has registered the `web+comvoip:` handler, an "Open in ComVOIP" button does the same in one tap. Beneath both: "New here? Join as a new user".
3. **Self-hosting (R16).** `install.sh <domain>` checks Docker, that the domain resolves and reaches this machine on port 80 (a temporary responder answers a fresh token, so nothing starts on a wrong record), writes `.env` with generated secrets (and, from S13, LiveKit keys) readable only by its owner, starts the Compose stack, waits for TLS, and prints the claim link. Running it again finishes an install that stopped part way and prints a fresh link while the server isn't set up; `install.sh --update` refreshes the stack, adds any setting a newer version needs, and says so if the download fails while the old version keeps running. Every refusal (Docker, DNS, a taken port 80 or 443, a folder it can't write) says what to fix and starts nothing. Opening it runs flow 1 with the owner's account and creates the community with "#general", "General" voice and an invite.
4. **Add a server.** "＋" › paste an invite link or a domain; preview; "Join". A join by bare domain shows the owner's safety number marked "not verified". When the server allows home accounts, the preview also offers "Make this my home", which moves the user's home there (S11).
5. **Friends.** Home › Add Friend › `bob@c.example` (or tap a member in any shared server › "Add friend"). Bob accepts; a DM opens. A banner offers "Verify Bob" (compare numbers or scan QR).
6. **Calls.** In a DM, the call button rings the other's devices. In a server, clicking a voice channel joins it.
7. **Server settings** (with permission): Overview (name, icon, join policy with a plain warning that open joining lets anyone read channels everyone can view), Roles (drag to order, toggles with explanations, "View as role"), Channels (drag and drop, per-channel permissions as allow / neutral / deny), Members, Invites, Bans, Audit log (rendered from the log).
8. **User settings:** Profile, Devices (list, revoke, link a device by QR), Privacy (who can send friend requests; "Host my DMs on my own home server"), Voice and video, Notifications, Appearance, Accessibility.
9. **New device.** Sign in with the synced passkey or password at the home server, or scan a QR from an existing device; history arrives from other devices.

Design rules: every control reachable by keyboard; every change to who can read shows as a system line; no screen asks more than one question.

### Dependencies

| Call | Timeout | Retries | What users get when it fails |
|---|---|---|---|
| PostgreSQL | 2 s per query | none in a request; clients retry idempotent requests | "Something went wrong on b.example. Try again." with a reference |
| Valkey | 500 ms | reconnect with backoff | stored messages reach other processes' users on next sync (≤ 30 s) |
| LiveKit | 5 s | 1 | "Voice isn't available on this server right now." Text keeps working |
| Remote identity document | 5 s | 2, cached 5 min | "Couldn't verify alice@a.example"; the presented signed document still applies |
| Another server (client side) | 10 s connect | backoff to 5 min | that server's icon shows offline; others unaffected |

Serving signal: share of gateway messages acknowledged within 300 ms (target 95%) and LiveKit per-participant packet loss (target ≤ 2%), exported to Prometheus.

## Risks and threat model

### Failures without an attacker

| Failure | Trigger | What users get | Contained by | Signal |
|---|---|---|---|---|
| Concurrent commits | two devices commit the same epoch | one gets `STALE_EPOCH` and retries | compare-and-set on `groups.epoch` | stale-epoch rate |
| Restart mid-send | crash after write, before fan-out | recipients get it on reconnect sync | store first, then fan out | sync counts |
| Valkey down | crash | cross-process delivery waits for sync | store-first delivery | fan-out errors |
| No member online for history | small channel | older messages appear once a member who holds them is online | the request waits in the channel; a reader allowed to read history who connects within an hour finds it and answers; the device asks again on its next connection | unserved request age |
| Big role change | role granted to 1,000 members | members appear over seconds | proposals batched per channel per second | commit backlog |
| Moderators offline | nobody with Kick, Ban or Manage Roles online for 24 h, then 7 days | a warning after 24 h; sending paused in channels @everyone can't view after 7 days: "Sending is paused here until a moderator is online" | the 7-day bound | newest attestation age |
| Server restored from old backup | operator restore | clients re-submit newer verified entries; a brief "Syncing server state" | entry re-submission | re-submitted entries |
| Home server lost | operator stops it | existing devices keep working: the web app's shell is cached by a service worker, so it opens offline at the old origin and moves home from its local vault copy, handing the vault to the new home's page by `postMessage` after the user registers there; a new device can't sign in until then | service-worker cache, vault copy on each device, move-home flow | — |

### Threats (STRIDE at each boundary)

Boundaries: client ↔ home server; client ↔ another server; server ↔ remote identity document; client ↔ LiveKit; member ↔ member in a group; member ↔ community through the log; browser ↔ another server's web page.

- **Spoofing.** Inventing a user: refused, every device certificate chains to an identity key. A server adding its own reader: refused, adds and keyrings follow only the signed log. A server serving a fake community: refused by the root hash in the invite and vault. A stolen identity key: the owner rotates with the recovery key; the thief cannot change the pinned recovery key; replay refuses the old key after rotation in every community, and rotation re-keys the account. Accepted window: for up to 7 days after onboarding, until the user saves the recovery key, a thief holding the creating device also holds the recovery key; this keeps onboarding to one decision (R15). A hostile server's web page: holds none of a visitor's keys (per-origin storage). Phishing via look-alike domains: the join screen shows the domain in full.
- **Tampering.** Altered ciphertext fails AEAD and signatures ("A message couldn't be verified"); reordered commits fail MLS; altered log entries fail signature and hash checks.
- **Repudiation.** Moderation is in the signed log; message signatures prove authorship to members (deniability is not a goal).
- **Information disclosure.** Content never on servers. Metadata: a server sees membership, timing, sizes and IP addresses of clients that connect to it, guests in DMs it hosts included; users may host their DMs on their own home server. A server hiding log entries: bounded by head gossip and attestations (7 days at most in restricted channels, with visible warnings from 24 hours). Open-join communities: anyone, the operator included, can read channels everyone can view; settings say so.
- **Denial of service.** Friend-request spam: per-identity and per-IP limits, privacy setting. Join floods: invite-only by default, per-IP limits. A forged gossip head: rejected and attributed to its sender. Ban evasion: bans also hold the member's last IP prefix (/64 IPv6, /32 IPv4) for 30 days, so joins from it need an invite created after the ban; settings note that carrier NAT can make this catch other users. Large groups: 3,000 devices per channel, beyond which "This channel is full".
- **Elevation of privilege.** One permission function for server and clients; property tests check that no member can grant a permission they lack or act above their highest role.

### Personal data

| Data | Purpose | Who reads it | Kept | Erasure |
|---|---|---|---|---|
| Name, identity and recovery public keys | addressing, verification | anyone (public document) | until account deletion | deletion removes the document; caches expire in 5 min |
| Password, passkey secret | login | nobody (OPAQUE; WebAuthn keeps private keys on the device) | — | — |
| IP addresses | rate limiting, abuse | the operator | memory and logs 7 days | log rotation |
| Member's last IP prefix | ban enforcement | the operator | 30 days after last seen (`member_presence`) | cleared after 30 days or on leaving |
| Ban IP prefixes | ban enforcement | the operator | 30 days (`ban_prefixes`) | expiry |
| Membership, roles, nicknames | community function | members (signed log) | log lifetime | leaving stops new entries; past entries stay, as they decide who could read |
| Message ciphertext and timing | delivery, history | members (content); operator (metadata) | per retention | delete removes the row; backups rotate in 30 days (documented in the self-hosting guide) |

## Test strategy

| Risk or target | Lowest level that catches it | Environment |
|---|---|---|
| Permission evaluation, hierarchy | unit and property tests in `core::community` | none |
| Log replay: forged, misordered, unentitled and old-key entries refused | unit tests | none |
| Certificate chains, revocation, recovery pinning, rotation | unit tests in the core | none |
| Head gossip: a member-signed entry with a made-up predecessor stops no one; a withheld intermediate entry is recovered from the sender and re-submitted; an entry that conflicts with the server's at the same sequence marks its author and stops no one; an attestation whose head doesn't replay resets no clock | unit tests on the core's gossip handling, then integration | none; server + two clients |
| Recovery key: a vault opened with the password or passkey yields no recovery signing key; conflicting rotations give "disputed" and remove the identity's roles identically on every replay; after rotation, the old password, old passkey and old device open nothing that holds the new identity key | unit tests in the core, integration for re-keying | none; server |
| Invite page with no link handler: an existing user enters their address and joins from their own app (R1) | Playwright | two servers |
| Moving home: with A stopped, a user moves from A to C from an existing device, registers a new passkey at C, and friends on B still reach them (R10) | integration, then Playwright | three servers |
| Commit ordering, stale epochs | integration against PostgreSQL | local PostgreSQL |
| Encryption follows the log: unsigned add ignored; withheld removal applied by next sender; wrong root refused | integration | server + headless clients |
| History keyrings (R9) | integration | server + two clients |
| Cross-server friend, DM, call (R3) | end-to-end, three servers, Playwright | three servers on one host |
| One-step onboarding (R15) | Playwright with a virtual authenticator (PRF) | one server |
| One-command install (R16) | script run in a clean container with a stub DNS check | container |
| 300 ms p95 at 1,000 devices | load test | one 4-vCPU host |
| 20-person call | LiveKit load tester with encrypted frames | one 4-vCPU LiveKit node |
| Log replay and 3,000-leaf commit time | benchmarks in the core | native and WASM |
| Accessibility | axe checks in Playwright | browser |

Left untested in version 1: Android and desktop (later releases); behaviour of hostile servers beyond the listed cases (review, then an external audit before a public release).

## Rollout and way back

Web first (record 0001); desktop and Android follow as their own plans. Each release is a container image tag; self-hosters update with `install.sh --update`. Migrations add before they remove, so the previous image runs on the new schema. Point of no return: the first public release, after which identity documents, log entries, MLS credentials and the message format exist on other people's servers and change only through versioned, staged migrations.

## Steps

Built in this order on one branch, each step committed and reviewed before the next builds on it. Sizes are estimates of added lines, tests included.

- S1. Workspace and core identity: keys, device certificates, identity documents with pinned recovery keys, rotation statements and disputes — delivers R1 (logic), revision item 3 — proven by unit tests — ~900 lines — way back: revert
- S2. Core community log: entries, signatures, hash chain, replay, permissions, hierarchy, invites, joins, equivocation proofs, attestations — delivers R4–R7, R12, R13 (logic), revision item 1 — proven by unit tests and an exhaustive privilege-invariant test — ~1,000 lines — after S1 — way back: revert
- S3. Server foundation: config, migrations, gateway with device login, the documents it verifies, PublishIdentity, community log service (refusing entries timed more than 5 minutes from the server's clock, so a backdated join cannot use an expired invite), attestations, ban prefixes — delivers R1, R4–R7, R12, R13 (server) — proven by integration tests on local PostgreSQL — ~1,000 lines — after S2 — way back: revert
- S4. Home accounts: passkeys with PRF, OPAQUE fallback, vault with wrapped keys, serving home users' identity documents at /.well-known/comvoip/id/{name} (claim token founding is in S3) — delivers R2, R10, R15, R16 (server side) — proven by integration tests (the PRF check across browsers moves to S7, where the first browser client exists) — ~900 lines — after S3 — way back: revert
- S5a. Core encryption: MLS groups following the log, sealed messages with signatures and a gossip field, epoch keyrings, compiled to WASM; 3,000-leaf benchmark — delivers R8, R9 (logic) — proven by unit tests and the benchmark — ~1,000 lines — after S2 — way back: revert
- S5b. Gossip chain handling and attested re-submission of entries the server lacks, with its server side — delivers R8 (hidden changes) — proven by unit tests on the core's gossip handling and gateway integration tests — ~500 lines — after S5a — way back: revert
- S6. Delivery service: key packages, commit ordering, welcomes to the added devices only, stored messages, history, keyring request claims, `GroupBehind` hints, event audiences fixed when ordered — delivers R8, R9 (server) — proven by integration tests with real MLS groups incl. a kicked device and stale epochs and heads — ~1,100 lines — after S3, S5 — way back: revert
- S6c. Event fan-out and presence across processes through Valkey (until then one `comvoipd` process serves a community, which the one-step install runs) — delivers the scale-out half of R-quality targets — proven by a two-process integration test — ~300 lines — after S6 — way back: revert
- S6b. Minimal deployment: the server image (`deploy/Dockerfile`, unprivileged, its own health check), Compose with PostgreSQL and Caddy, and `install.sh` without the LiveKit parts; `comvoipd claim-link` prints a fresh link, so running the install command again shows a new one until the server is set up; CI checks every change, runs the install test, and publishes the image from main — delivers R16 (text only) — proven by `scripts/install-test.sh`, a scripted install on a host with Docker (a test domain in /etc/hosts and Caddy's internal CA) — ~400 lines — after S6 — way back: revert
- S7a. Client engine (`crates/client`, no I/O of its own, so the web app's worker and native tests run the same code): sign in, found the community from the setup link ("#general", "General" voice, an invite), join by invite, a new device submitting the `UpdateIdentity` entry that lists it (only devices the log lists read channels), log replay with each channel's readers at every change, and per text channel one MLS group kept in step with the log (started by whichever device commits first, joined from a welcome, devices added with claimed key packages, a commit whose answer a dropped connection lost found again among the group's commits), sealed text sent and opened live and from history; the server stores a joining or newly listed device's key packages with the entry that makes it a reader, so members told of the entry can add it at once — delivers the first R4, R8 client side — proven by integration tests of several engines against a real server — ~1,200 lines — after S6 — way back: revert
- S7b. The client's defences and repair: keyrings sharing history with new members, head-gossip catch-up with EntriesRequest and EntriesDelivery, re-submission with a vouch per entry, "This server may be hiding changes", "sent with an invalid community state", the moderator-attestation warning and pause, and replacing a channel's group after a commit every device refuses, with the server keeping the channel epoch each group starts at — delivers R8 (hidden changes, history) — proven by integration tests with a misbehaving server double — ~900 lines — after S7a — way back: revert
- S7c. Thin web slice: invite page, new-user onboarding (passkey with PRF, password fallback), one community, text channels and encrypted chat on the engine in a worker, served by `comvoipd` — delivers R15 and the first visible R4, R8 — proven by Playwright with a virtual authenticator — ~1,200 lines — after S4, S6b, S7a — way back: revert — worth shipping alone (one self-hosted community with encrypted text and one-step onboarding)
- S8a. Web app: categories and channel management, roles and permissions, channel permission overwrites, member list with roles, moderation, invites, audit log — delivers R4–R7, R12, R13 — proven by Playwright — ~1,000 lines — after S7 — way back: revert
- S8b. Web app: server rail and saved list, add server, existing-user invite flow — delivers R1, R2 — proven by Playwright — ~600 lines — after S8a — way back: revert
- S9. Friends, inbox, DMs and group DMs across servers, with the DM-host setting — delivers R3, R11 — proven by three-server integration and Playwright tests — ~1,000 lines — after S8 — way back: revert
- S10. Calls: voice channels and DM calls through LiveKit with MLS-derived frame keys — delivers R3, R4 (voice), R8 (calls) — proven by integration and browser tests — ~900 lines — after S9 — way back: revert
- S11. Devices and recovery: device list, revocation across servers, link a device by QR, recovery key banner, service-worker offline shell, "Make this my home", moving home with vault handover and a new passkey at the new home — delivers R10 and revision items 3, 4 — proven by integration and Playwright tests — ~800 lines — after S9 — way back: revert
- S12. Attachments — delivers R14 — proven by integration tests incl. the size limit — ~500 lines — after S7 — way back: revert
- S13. Deployment for calls: LiveKit in Compose, `install.sh` UDP port checks, claim page with a test call — delivers R16 — proven by a scripted install in a clean container — ~600 lines — after S10 — way back: revert
- S14. Load and end-to-end suites for the confirmed targets — ~500 lines — after S13 — way back: tests only

## Open questions

None. The owner delegated every open question to its recommended answer (2026-12-09). Settled: R11–R14 and the quality targets as written; one community per server in version 1; MLS group size measured by the S5 benchmark, and if a 3,000-leaf commit takes over 500 ms in WASM on a mid-range laptop, the channel size limit drops to what meets 500 ms (a proposed record would supersede 0003's size figure); withheld log entries bounded by head gossip and attestations; ban evasion reduced by IP-prefix bans and invite-only defaults.

## Changes in revision 2

Why each part changed, for readers of the first version:

1. Hidden permission changes: bounded by head gossip with whole signed entries (a forged head stops no one) and per-signer attestations outside the log, with a 7-day pause in restricted channels.
2. Web app served by the server it protects against: keys are per origin, so a foreign server's page holds none of a visitor's keys; invites hand off through a `web+comvoip:` handler.
3. Stolen identity key: pinned recovery key and recovery-signed rotation, carried into every community log.
4. Device revocation across servers: `PublishIdentity` pushes the new document to every shared server; the revoking client commits removals.
5. Ban evasion: IP-prefix bans for 30 days; invite-only default.
6. All community state is in the signed log, not only what decides reading, so the server keeps no second, unsigned copy of roles or channels.
7. One-step onboarding and one-command self-hosting (R15, R16): passkey with PRF as the default web login.
8. Privacy setting to host one's DMs on one's own home server; when both friends set it, the initiator's home hosts and the other sees which server that is.
