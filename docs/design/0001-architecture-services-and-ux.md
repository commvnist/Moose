# ComVOIP architecture, services and user experience

- **Status:** in review
- **Owner:** Nick (project owner)
- **Approvers:** Nick
- **Changes:** 2026-12-09, first draft; same day, signed permission log, server-derived identity URLs, removal enforcement and channel size after review.
- **Records:** builds on [0001 technology stack](../adr/0001-technology-stack.md); decides through [0002 portable identity](../adr/0002-portable-identity-across-servers.md) and [0003 encrypted channels with shared history](../adr/0003-encrypted-channels-with-shared-history.md), both proposed (Nick chose each option on 2026-12-09; the record text awaits his yes).

## Problem

ComVOIP exists so that people can run their own chat and voice servers without the server operator being able to read or hear them. Today nothing exists; the stack is chosen (record 0001). This document fixes what the system is made of, what each part does, the data it stores, and what users see, so that building can start in small, reviewable steps.

Signal that it is working once shipped: a user homed on one server can join a community on a second server, chat and talk in its channels, and message and call a friend homed on a third, with none of the three servers holding plaintext. Reading now: not possible.

Terms. A **server** is one self-hosted ComVOIP deployment at one domain. A **community** is what the app calls a "server": channels, categories, roles and members; version 1 has one community per server. A user's **home server** keeps their inbox and encrypted account backup (record 0002).

Non-goals for version 1:

- iOS (record 0001).
- Server-to-server federation (record 0002).
- Several communities on one server.
- Server-side message search (the server cannot read messages; search runs on the client).
- Bots and integrations, public community directories, custom emoji and stickers, threads, message reactions beyond a plain set. Each can follow as its own plan.
- Bridges to other networks.

## Requirements and acceptance criteria

Sources: **Req** is Nick's request of 2026-12-09; **ADR n** is a decision record; **Proposed** waits on Nick's yes.

| Id | Requirement | Source |
|---|---|---|
| R1 | A user has one identity that can join any number of independent ComVOIP servers. | Req ("join self hosted servers"), ADR 2 |
| R2 | The list of servers a user has joined is saved and appears on every device they sign in on. | Req ("save their lists of servers") |
| R3 | Two users can become friends whether or not they share a server, and then text and call each other with end-to-end encryption. | Req ("p2p friends and call/text with e2e encryption") |
| R4 | A community has text channels, voice channels and categories that group them. | Req |
| R5 | A community has roles; each member holds one or more roles. | Req |
| R6 | A permission model decides, per member and per channel, what they can see and do. | Req |
| R7 | A community shows a member list, grouped by role, with who is online. | Req |
| R8 | Every message and call in DMs, group DMs and community channels is end-to-end encrypted. | ADR 1 driver 1, ADR 3 |
| R9 | Members allowed to read history see a channel's past on joining and on each new device. | ADR 3 |
| R10 | Losing a device or a server does not lose the account, when the user has their password or recovery key. | ADR 2 |
| R11 | Group DMs of up to 10 people with text and calls. | Proposed |
| R12 | Invites: links that join a community, with optional expiry and use limit. | Proposed |
| R13 | Moderation: kick, ban, timeout, delete others' messages, and a per-community audit log of those actions. | Proposed |
| R14 | Attachments (images, files up to 100 MB by default, configurable) in any conversation, encrypted end to end. | ADR 1 item 11; size proposed |

Key examples (start, action, result). The edge most likely to go wrong is marked ⚠.

- **R1.** Alice, homed on `a.example`, opens an invite to `b.example`. She taps Join; she is a member of B's community with no sign-up form. ⚠ `b.example` is offline: the join fails with "b.example cannot be reached. Try again later." and nothing is saved.
- **R2.** Alice joins B on her laptop. She signs in on her phone; B is in her server list. ⚠ She leaves B on the phone while the laptop is offline; when the laptop comes back, B disappears there too (the vault is a set with tombstones, not last-write-wins on the whole list).
- **R3.** Alice sends a friend request to `bob@c.example`. Bob accepts. Alice opens the DM, sends "hi", starts a voice call; Bob hears her. ⚠ Bob's home server is down when Alice sends the request: Alice sees "Not delivered yet, will retry", and the client retries.
- **R4.** An admin creates category "Games" and drags text channel "#chess" and voice channel "Chess voice" into it. Members see both under "Games".
- **R5/R6.** Role "Mods" has Manage Messages. Carol holds Mods; Dave does not. Carol can delete Dave's message; Dave cannot delete Carol's. ⚠ Channel "#staff" denies View Channel to @everyone and allows it to Mods: Dave does not see "#staff", and his devices are not in its encryption group, and a server that proposes adding Dave's devices without a signed change from someone allowed to make it is ignored by every staff client.
- **R7.** Eve opens the member list; online members appear under their highest shown role, offline members below in "Offline". ⚠ A member who cannot view the current channel is not listed in that channel's member list.
- **R8.** A dump of every server database and LiveKit's memory during a call contains no plaintext message and no media key.
- **R9.** Frank joins with "Read Message History"; he sees "#general" from its start, once another member device is online. ⚠ Without the permission he sees messages from his join onward only.
- **R10.** Alice loses her phone and laptop. On a new laptop she signs in to `a.example` with her password; her identity, friends and server list return. She revokes the lost devices from Settings › Devices; they are removed from every conversation.
- **R12.** An invite set to expire in 24 hours fails after that with "This invite has expired. Ask for a new one."
- **R13.** A banned member's devices are removed from every channel group; rejoining by invite fails with "You are banned from this server."

Quality targets:

| Quality | Target | Source |
|---|---|---|
| Message latency | 95% of messages reach every online member device in ≤ 300 ms, 1,000 connected devices, one host | ADR 1 (confirmed) |
| Call capacity | 20-person video call on one 4-vCPU LiveKit node, no participant's outbound loss above 2% | ADR 1 (confirmed) |
| Scale-out | Second app-server process and second LiveKit node by configuration only | ADR 1 (confirmed) |
| Community size | 1,000 members (about 3,000 devices, so up to 3,000 devices in one channel's encryption group), 200 channels, 50 roles, per community | Proposed |
| Join time | Joining a community and seeing "#general" in ≤ 3 s on a 4G connection, excluding history fetch | Proposed |
| Availability | One-host deployment: no target beyond the host's own uptime; app and LiveKit restart within 30 s of a crash (Compose restart policy) | Proposed |
| Accessibility | WCAG 2.2 AA for the web app: keyboard use of every control, screen-reader labels, 4.5:1 text contrast | Proposed |
| Retention | Ciphertext kept until deleted by sender, a moderator, or a per-community retention setting; queued deliveries dropped after 30 days | Proposed |

## Options and decision

Three choices here are expensive to reverse and have records:

1. **Identity across servers** (record 0002, option chosen by Nick). Drivers: cross-server friends (R3), saved list (R2), no impersonation by servers (R8), no central service, survive server loss (R10). Options: portable identity key with a home server (chosen); server-to-server federation; one account per server; pure peer-to-peer. The chosen option is the only one meeting all drivers without a server-to-server protocol.
2. **Channel encryption and history** (record 0003; Nick chose shared history and admin-signed permission changes on 2026-12-09). Drivers: server reads nothing (R8), history for permitted new members (R9), removal cuts access. Options: MLS epoch keys shared by members (chosen); plain MLS; no channel E2EE; a server-held key.
3. **Service layout: one Rust binary, split into modules, rather than separate microservices.** Recorded here, not in its own record, because modules can be split into processes later without changing any outward contract. Drivers: one-person self-hosting (ADR 1 driver 2), scale-out by adding processes. One binary is one container to run; every process is stateless apart from its WebSockets (ADR 1 item 5), so scale-out adds identical processes behind Caddy. Separate services would add network hops, deployment units and versions to keep in step, for no present need.

## Design

### Context

```mermaid
flowchart LR
  subgraph Device["User device (web, Electron, Android)"]
    UI["React app"] --> Core["Rust core in a Web Worker<br/>identity, MLS, OPAQUE, storage"]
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
  Core -- "WebSocket + HTTPS" --> C1
  Core -- "WebSocket + HTTPS" --> C2
  UI -- "WebRTC (encrypted frames)" --> L2
  A2 -. "GET identity document (public)" .-> C1
```

Every server runs the same software. A server is a home server for its own accounts and a host for its community and for the DMs its users start. Clients connect to each server directly; servers only read each other's public identity documents.

### Services inside `comvoipd`

One Rust binary (tokio, axum, sqlx), with these modules. Each owns its tables; others call it through a Rust interface, never its tables.

| Module | Job | Owns |
|---|---|---|
| `gateway` | One WebSocket per device: authentication handshake, subscriptions, delivery of events, presence heartbeats, rate limits. Fans out across processes through Valkey. | Sessions (in memory and Valkey) |
| `identity` | Device-key login challenge; identity documents (serve, verify, cache remote ones); device certificates and revocation. | `identities`, `devices` |
| `account` | Home-server only: OPAQUE registration and login; the encrypted account vault; recovery-key login. | `home_accounts`, `vault_items` |
| `directory` | Key packages (upload, claim one at a time); inbox (friend requests, invitations, welcome messages). | `key_packages`, `inbox_items` |
| `community` | Community settings, categories, channels, roles, permissions, members, invites, bans, audit log. Orders and stores the signed permission log. Evaluates permissions for every other module. | `governance_log`, `community`, `categories`, `channels`, `roles`, `member_roles`, `overwrites`, `members`, `invites`, `bans`, `audit_log` |
| `delivery` | MLS delivery service: one commit order per group, queued handshake messages, stored ciphertext messages, keyring requests. Sends server-side proposals (add, remove) as the group's external sender. | `groups`, `group_events`, `messages`, `keyring_requests` |
| `conversations` | DMs and group DMs hosted here: members, invitations to guests from other servers. | `conversations`, `conversation_members` |
| `calls` | Voice state (who is in which voice channel or DM call), LiveKit access tokens, the call's MLS group. | `voice_states` |
| `media` | Encrypted attachment upload and download, size limits, storage on disk or S3. | `blobs` |
| `push` | Content-free wake-ups through FCM or UnifiedPush, per device. | `push_targets` |

Alongside: LiveKit (call media), PostgreSQL 18, Valkey 9 (fan-out and LiveKit multi-node), Caddy (TLS and routing).

### Contracts

All client contracts are Protocol Buffers messages, versioned by package (`comvoip.v1`); a field is added, never renumbered or reused. A breaking change gets `comvoip.v2` served beside `v1` until clients move. Every request has a `request_id`; a repeat with the same id within 24 hours returns the first result (idempotent). Every error carries a code from a fixed list, a message the app can show, and a reference to the server's log line.

Errors a person meets say what to do next, for example: `NOT_PERMITTED` "You don't have permission to do that. Ask a server admin.", `RATE_LIMITED` "Slow down. Try again in 8 seconds.", `SERVER_UNREACHABLE` "b.example cannot be reached. Try again later.", `BANNED` "You are banned from this server.", `INVITE_EXPIRED` "This invite has expired. Ask for a new one."

1. **Identity document** (public HTTPS, any server or client):
   `GET https://a.example/.well-known/comvoip/id/{name}` → `IdentityDocument { identity_key, home: "alice@a.example", devices: [DeviceCertificate], revoked: [device_key], version, signature }`. Errors: 404 unknown name. Cacheable 5 minutes; a client always accepts a higher `version` signed by the same identity key, never a lower one.
2. **Device login** (any server): client opens `wss://b.example/v1/gateway`, receives `Challenge { nonce, server_name }`, replies `Auth { device_certificate, identity_document, signature(nonce ‖ server_name) }`. Server checks the chain and the revocation list in the presented document; to show the home address as verified it may fetch the document itself, only from `https://{home domain}/.well-known/comvoip/id/{name}` derived from the certified address, refusing non-public IP addresses, following no redirects and reading at most 64 KiB. It creates or resumes the membership, returns `Ready { session, member, community_snapshot }`. Errors: `BAD_SIGNATURE`, `DEVICE_REVOKED`, `BANNED`, `REGISTRATION_CLOSED` (server admits invites only).
3. **Home account** (home server, HTTPS): OPAQUE registration and login (`/v1/account/opaque/*`, RFC 9807 messages), returning a session; `GET/PUT /v1/account/vault/{item}` with optimistic version numbers (a `PUT` with a stale version returns `CONFLICT` and the current item, and the client merges). Login attempts limited per account and per IP.
4. **Community** (gateway messages): `CreateChannel`, `EditChannel`, `MoveChannel`, `CreateRole`, `EditRole`, `SetMemberRoles`, `SetOverwrite`, `CreateInvite`, `Kick`, `Ban`, `Timeout`, … each checked against permissions; each change is broadcast as an event to members allowed to see it and written to the audit log.
5. **Messaging** (gateway): `SendMessage { channel_or_conversation, epoch, ciphertext, attachment_refs }` → `MessageAccepted { id, server_time }`; `History { before, limit ≤ 100 }`; `Commit { group, epoch, mls_message }` accepted only if `epoch` equals the stored epoch, else `STALE_EPOCH` with the current one (the client processes pending commits and retries). Message size limit 64 KiB ciphertext.
6. **Calls** (gateway): `JoinVoice { channel }` → `VoiceToken { livekit_url, token (expires 10 min, room-bound), call_group }`; keys come from the call's MLS group, never from the server.
7. **Friends** (home server of the recipient, HTTPS + gateway): `POST /v1/inbox/{name}` with a `FriendRequest` signed by the sender's identity key; rate limited per sender identity and per IP, and refusable by the recipient's privacy setting (everyone, friends of friends, nobody).

### Stored data

All tables live in the server's PostgreSQL. Who may change each record is enforced in one place: the owning module, which calls `community::permissions` for every write.

| Table | Key | Main fields | Invariants and writer | Read index | Growth at target load | Removal |
|---|---|---|---|---|---|---|
| `identities` | identity_key | current document, version, home address | version only increases (`identity`) | key | one per member or guest | when no membership, DM or account refers to it |
| `devices` | device_key | identity_key, certificate, revoked_at | certificate chains to identity (`identity`) | identity_key | ~3 per identity | revocation kept 1 year, then removed |
| `home_accounts` | name | identity_key, OPAQUE record, recovery verifier | home only (`account`) | name | one per home user | account deletion |
| `vault_items` | (name, item) | ciphertext, version | version increments by one (`account`) | PK | few KB per user | account deletion |
| `key_packages` | id | device_key, package, claimed_at | each claimed once (`directory`) | device_key, unclaimed | ~100 per device | on claim |
| `inbox_items` | id | recipient name, kind, signed payload | sender signature checked on write (`directory`) | recipient, created | small | on read, or after 30 days |
| `community` | singleton | name, icon, owner identity, join policy (derived from `governance_log`), retention | exactly one row; owner always holds all permissions | — | 1 | never |
| `categories` | id | name, position | positions unique (`community`) | position | ≤ 50 | on delete; channels move to no category |
| `channels` | id | kind (text, voice), name, category_id, position, topic, synced_with_category | (`community`) | category, position | ≤ 200 | on delete, with its messages |
| `roles` | id | name, colour, position, permissions bitset, hoisted, mentionable | `@everyone` always exists at position 0 (`community`) | position | ≤ 50 | on delete; removed from members |
| `member_roles` | (identity_key, role_id) | — | (`community`) | role_id | ≤ 1,000 × roles | with member or role |
| `overwrites` | (target channel or category, role or member) | allow bitset, deny bitset | allow ∧ deny = 0 (`community`) | target | ≤ 200 × 10 | with target |
| `members` | identity_key | nickname, joined_at, timeout_until | (`community`) | joined_at | ≤ 1,000 | on leave, kick, ban |
| `invites` | code | creator, expires_at, max_uses, uses | uses ≤ max_uses, enforced in one UPDATE (`community`) | — | small | on expiry |
| `bans` | identity_key | reason, by, at | (`community`) | — | small | on unban |
| `governance_log` | sequence | previous hash, author identity, change, signature | each entry signed by an identity the log entitles to make that change, hash-linked to the previous, rooted in the owner's founding entry; checked by `community` on write and by every client on replay | sequence | ~10/day | never (it defines who may read; compacted into a signed snapshot by the owner later if needed) |
| `audit_log` | id | actor, action, target, details | append-only (`community`) | created | ~10/day | after 90 days (proposed) |
| `groups` | group_id | owner (channel, conversation or call), epoch, group_info | epoch increases by one per accepted commit, compare-and-set (`delivery`) | owner | ≤ 200 + DMs | with owner |
| `group_events` | (group_id, epoch) | commit, welcome per recipient | one commit per epoch (`delivery`) | PK | ~1 per membership change | after every member device acknowledged, or 30 days |
| `messages` | id (time-ordered) | target, sender device, epoch, ciphertext, edited_at, deleted | (`delivery`) | (target, id) | 1,000 members × ~100 msgs/day ≈ 100k rows/day, partitioned by month | sender delete, moderator delete, retention setting |
| `keyring_requests` | (group_id, device_key) | served_by, served_at | served once (`delivery`) | unserved | small | when served |
| `conversations`, `conversation_members` | id; (id, identity_key) | kind (dm, group), created_by | DM has 2 members, group DM ≤ 10 (`conversations`) | identity_key | small | when every member has left |
| `voice_states` | (identity_key, device_key) | channel or conversation, muted, deafened, video | one call per device (`calls`) | channel | ≤ 1,000 | on leave or session end |
| `blobs` | id | owner, size, storage path, target | size ≤ configured limit (`media`) | target | depends on use | with message, or unreferenced after 24 h |
| `push_targets` | device_key | provider, token | (`push`) | — | one per device | on logout or revoke |

### Permission model

Permissions are a 64-bit set. Version 1 defines:

| Group | Permissions |
|---|---|
| General | Administrator; Manage Server; Manage Roles; Manage Channels; View Audit Log; Create Invite; Change Nickname; Manage Nicknames; Kick Members; Ban Members; Timeout Members |
| Text | View Channel; Send Messages; Read Message History; Attach Files; Embed Links; Mention @everyone; Manage Messages |
| Voice | Connect; Speak; Video; Share Screen; Mute Members; Deafen Members; Move Members; Priority Speaker |

Evaluation for member *m* in channel *c* (one function, `community::permissions`, used by every module and mirrored in the client core for display only):

1. The community owner has everything. A member with Administrator in any role has everything.
2. *Base* = permissions of `@everyone` ∪ every role *m* holds.
3. Take *c*'s overwrites; if *c* is synced with its category, take the category's instead.
4. Apply the `@everyone` overwrite: remove its deny, add its allow.
5. Apply the union of all of *m*'s role overwrites: remove the union of denies, add the union of allows.
6. Apply *m*'s own member overwrite: remove deny, add allow.
7. Without View Channel, every other channel permission is removed. A member under timeout loses Send Messages, Connect and Speak.

Hierarchy: a member may edit, assign or remove only roles positioned below their own highest role, and may kick, ban or time out only members whose highest role is below theirs. No one may grant a permission they lack.

Permission changes are signed (record 0003). Every change that decides who can read (role edits, role assignments, overwrites, channel creation, the join policy, invites, joins (by invite, or signed by the joiner under an open join policy), kicks, bans) is made by a client, signed by its user's identity key over the change and the previous entry's hash, and appended by the server to `governance_log`, a hash-linked log rooted in the owner's founding entry. Channel groups carry the log head they were last committed under (an MLS GroupContext extension), and each entry that changes who can view a channel is followed by a commit in that channel's group; clients refuse work in a channel whose group head predates the newest entry, in their own replay, that changes who can view it, and remove, before sending, any device their own replay no longer entitles. Invite links carry the founding entry's hash, which the vault stores per server. The server checks each entry with `community::permissions` before appending; every client replays the log with the same function (shared Rust core) and trusts only what it derives. Changes that decide nothing about reading (nicknames, channel topics, positions) are plain server writes.

Encryption follows permissions: a channel's MLS group holds the devices of members whose permissions, as the log derives them, include View Channel. When the log changes who can view a channel, `delivery` proposes the matching adds and removes as the group's external sender; a client commits an add, accepts an external join, or sends a keyring only when its own replay of the log agrees. Clients commit pending removals before they send; the server refuses `SendMessage` at an epoch with uncommitted removals and refuses `History` to removed devices. Every member client shows membership changes as system lines ("Dave's laptop was added"). DM and group-DM groups name no external sender, so only their members can change who is in them.

### Client architecture

```
React UI  ──>  app state (per server: snapshot + event stream)
   │                    │
   └──── calls ──> Rust core (Web Worker, WASM)
                         identity + device certs
                         MLS groups (OpenMLS), keyrings
                         OPAQUE client, vault crypto
                         per-server connection manager
                         encrypted local store (IndexedDB)
```

- The connection manager keeps a WebSocket to the home server always (while the app is open), to the server being viewed, and to servers with a voice call in progress or unread activity in the last 10 minutes; others reconnect on view. Android registers a push target with every server it belongs to.
- Local storage holds decrypted messages for search and offline reading, encrypted at rest (record 0001 item 4).

### User experience

Layout (desktop and web), four columns:

```
┌────┬──────────────────┬──────────────────────────────────┬──────────────┐
│Home│ Server name    ▾ │ # general            🔍  👥  📌  │ Members      │
│────│──────────────────│──────────────────────────────────│ ADMINS — 1   │
│ S1 │ ▾ TEXT           │ Alice  10:02                     │  ● Alice     │
│ S2 │   # general      │ hi all                           │ MODS — 2     │
│ S3 │   # chess        │ Bob    10:03                     │  ● Carol     │
│ ＋ │ ▾ VOICE          │ hey                              │ ONLINE — 12  │
│    │   🔊 Lounge      │                                  │  ● Dave      │
│    │      ● Carol 🎙  │                                  │ OFFLINE — 40 │
│    │──────────────────│──────────────────────────────────│              │
│    │ Alice  🎙 🎧 ⚙   │ [ Message #general         ＋ 😀] │              │
└────┴──────────────────┴──────────────────────────────────┴──────────────┘
```

- **Server rail** (left): Home on top (friends and DMs), then the saved server list as icons with unread and mention badges, drag to reorder, folders later; "＋" adds a server. The order and list come from the account vault (R2).
- **Home**: tabs Online, All, Pending, Add Friend; a DM list with group DMs; a DM view with call and video buttons.
- **Channel sidebar**: categories collapse; text channels show unread state; voice channels list who is in them, with speaking rings; the bottom panel shows the user, mute, deafen and settings. In a call, a panel shows the call, with camera, screen share and disconnect.
- **Chat pane**: messages grouped by sender, replies, edits, deletes, attachments, mentions; a lock icon in the header opens the channel's encryption details (who holds keys, recent device joins).
- **Member list** (toggle): grouped by hoisted roles, then Online, then Offline (R7); clicking a member opens their profile with roles, shared servers, mutual friends, and "Message" and "Add friend".
- **Phone layout** (Android): the rail and channel list become a drawer that slides from the left, the member list one from the right, the chat full width; a call is a full-screen view with a pinned mini-bar when minimised.

Key flows:

1. **First run.** Choose "Create account" or "Sign in". Create: pick a home server (enter a domain or use one you run), a name and a password; the app creates the identity key, registers with OPAQUE, uploads the vault, then shows the recovery key with "I saved it" required before continuing (R10).
2. **Add a server.** "＋" › paste an invite link (`https://b.example/invite/AbC123#root=<founding-entry hash>`) or a domain. The app shows the server's name, icon, member count and domain, and "Join". The founding-entry hash from the link is checked against the log the server serves and saved with the server in the vault; a join by bare domain shows the owner's safety number marked "not verified". On join: the server appears in the rail, the vault is updated, "#general" or the first viewable channel opens.
3. **Add a friend.** Home › Add Friend › `bob@c.example`. Bob sees a pending request with Alice's address and safety-number fingerprint. After accepting, a DM opens; a banner offers "Verify Bob" (compare numbers or scan QR), after which a verified badge shows.
4. **Call.** In a DM, the phone icon rings the other person's devices (push on Android). In a server, clicking a voice channel joins it immediately; a second click opens the call view. Joining or leaving a call rotates its keys (record 0001 item 2).
5. **Server settings** (with the right permissions): Overview, Roles (ordered list, drag to reorder, permission toggles grouped as above with plain explanations, "View server as role" preview), Channels and categories (drag and drop, per-channel Permissions tab showing overwrites as allow / neutral / deny toggles), Members (search, roles, kick, ban, timeout), Invites, Bans, Audit Log.
6. **User settings**: Profile (per-server nickname and avatar), Devices (list, revoke, add a device by QR from an existing one), Privacy (who can send friend requests), Voice and video, Notifications, Appearance, Accessibility.
7. **New device.** Sign in with password on the home server, or scan a QR from an existing device; history arrives from other devices (record 0003).

Design rules: every control reachable by keyboard; every action that encrypts or changes who can read is visible as a system line; security wording is plain ("Only people in this channel can read these messages. The server can't.").

### Dependencies

| Call | Timeout | Retries | What users get when it fails |
|---|---|---|---|
| PostgreSQL | 2 s per query | none inside a request; the client retries idempotent requests | "Something went wrong on b.example. Try again." with a reference |
| Valkey (fan-out) | 500 ms | reconnect with backoff | messages still stored; other processes' users get them on next sync (≤ 30 s); single-process deployments unaffected |
| LiveKit | 5 s for token and room calls | 1 | "Voice is unavailable on this server right now." Text keeps working |
| Remote identity document fetch | 5 s | 2 with backoff, cached 5 min | join shows "Couldn't verify alice@a.example" and continues with the signed document the client presented |
| FCM / UnifiedPush | 5 s | 3 with backoff | Android device misses a wake-up; it syncs when opened |
| Another server (from the client) | 10 s connect | backoff to 5 min | that server's icon shows "offline"; other servers unaffected |

Serving signal: share of gateway messages acknowledged within 300 ms (target 95%), and LiveKit's per-participant packet loss (target ≤ 2%), both exported to Prometheus.

## Risks and threat model

### Failures without an attacker

| Failure | Trigger | What users get | Contained by | Signal |
|---|---|---|---|---|
| Concurrent commits | two devices commit the same epoch | one is refused with `STALE_EPOCH`, retries after processing the other | compare-and-set on `groups.epoch` | stale-epoch rate |
| Process restart mid-send | crash after DB write, before fan-out | recipients get the message on reconnect sync | messages stored before fan-out; clients sync from last seen id | reconnect sync counts |
| Valkey down | crash | cross-process delivery delayed to the next sync | stored-first delivery | fan-out error rate |
| No member online to share history | small channel, new joiner | "History will load when another member is online" | keyring request waits; served on next member connect | unserved keyring requests age |
| Big role change | role granted to 1,000 members | many adds queued; channel shows members appearing over seconds | adds batched into one proposal set per channel per second | group commit backlog |
| Home server lost | operator stops it | user signs in nowhere until moving home; existing conversations keep working | recovery key + vault export; move-home flow | — |

### Threats (STRIDE at each boundary)

Boundaries: client ↔ its home server; client ↔ another server; server ↔ remote identity document; client ↔ LiveKit; member ↔ member inside a group; member ↔ community through the signed permission log.

- **Spoofing.** A server inventing a user: refused, because every device certificate must chain to an identity key and clients check signatures. A server adding its own device to a channel: refused by clients, because adds and keyrings follow only the signed permission log, which the server cannot forge; a server that forges log entries cannot add a reader; one that withholds them from some members keeps a removed device reading those members' messages until the views meet, which clients detect and show ("This server may be hiding changes"). Senders remove devices their own replay no longer entitles, so a withheld removal proposal alone keeps no one. A server serving a fake community to a joiner: refused, because the invite link's founding-entry hash, saved in the vault, must match the log's root. A member entitled to grant access can still let anyone in; every join shows as a system line. A client pointing the server at an internal address through identity-document fetching: prevented by deriving the URL from the certified home address and refusing non-public addresses and redirects. Phishing an invite to a look-alike domain: the join screen shows the domain in full.
- **Tampering.** Ciphertext altered by a server: AEAD and signatures fail; the client shows "A message could not be verified". Reordered commits: MLS rejects them.
- **Repudiation.** Moderation actions are in the audit log with the actor's identity; message sender signatures prove authorship to group members (deniability is not a goal).
- **Information disclosure.** Content: never on servers. Metadata: each server sees membership, timing, sizes and IP addresses of clients that connect to it, including guests in DMs it hosts; accepted and shown in the privacy policy page each server publishes. The web client is served by the server it protects against (record 0001); packaged apps are the trust anchor.
- **Denial of service.** Friend-request spam: per-identity and per-IP limits, privacy setting, and new identities limited further for their first day. Join floods: invite-only join policy and per-IP limits. Large commits: group size limit (3,000 member devices per channel in version 1, refused beyond that with "This channel is full").
- **Elevation of privilege.** Every write checks `community::permissions` in one place; role hierarchy prevents self-promotion; a property test over random roles and overwrites checks that no member can grant a permission they lack.

### Personal data

| Data | Purpose | Who reads it | Kept | Erasure |
|---|---|---|---|---|
| Home address name, identity key | addressing and verification | anyone (public document) | until account deletion | account deletion removes the document; caches expire in 5 min |
| Password | login | nobody (OPAQUE: never sent) | — | — |
| IP addresses | rate limiting, abuse | the server operator | in memory and logs 7 days (proposed) | log rotation |
| Membership, roles, nicknames | community function | community members per permissions | while a member | leaving removes the member row; audit log entries kept 90 days |
| Message ciphertext and timing | delivery and history | members (content); operator (metadata) | per retention | delete removes the row; backups rotate in 30 days (operator's documented schedule) |
| Push tokens | wake-ups | the server | while the device is registered | logout or revoke |

Erasure reaches backups only when they rotate; the self-hosting guide must say so.

### Delivery risks

- MLS group sizes near 3,000 devices in WebAssembly may be too slow (record 0003's assumption); the spike measures it before step S8.
- Per-server connections may drain Android batteries (record 0002's assumption); measured when the Android shell is built.
- Both are named as assumptions in their records; failing either reopens that record.

## Test strategy

| Risk or target | Lowest level that catches it | Environment |
|---|---|---|
| Permission evaluation and hierarchy | unit and property tests on `community::permissions` | none |
| Certificate chain, revocation, document versions | unit tests in the core | none |
| Commit ordering, stale epochs | integration tests against PostgreSQL | Compose test stack |
| Encryption follows permissions | integration: change role, check proposals and that a removed device cannot decrypt; a server-proposed add with no signed log entry is not committed and gets no keyring; a withheld kick removal is still applied by the next sender; a log with another root is refused at join | Compose + two headless clients |
| Cross-server friend, DM, call | end-to-end, three servers, Playwright browsers | three Compose stacks on one host |
| History sharing (R9) | integration with two clients | Compose |
| 300 ms p95 at 1,000 devices | load test with simulated devices | one 4-vCPU host |
| 20-person call | load test with LiveKit's load tester and encrypted frames | one 4-vCPU LiveKit node |
| Accessibility | axe checks in Playwright, plus a manual screen-reader pass per release | browser |
| MLS conformance | IETF MLS interop test vectors | none |

Left untested in version 1: Android battery over a day (measured by hand when the Android shell ships); behaviour of hostile servers beyond the listed spoofing cases (covered by review, then a later security audit). Before shipping: all of the above pass, and an external review of the identity and channel-key design.

## Rollout and way back

Order: web app first (record 0001), behind no flags since nothing is public; desktop and Android after the web app reaches step S14. Each release is a container image tag; self-hosters update by pulling. Database migrations only add before they remove (expand, then contract in a later release), so the previous image keeps working on the new schema. Point of no return: the first public release, after which identity documents, MLS credentials and the message format exist on other people's servers and change only through versioned, staged migrations.

## Steps

Each step is one reviewed pull request; the stack spike (record 0001 Confirmation) comes first and is not repeated here.

- S1. Create the Rust workspace, shared core crate and Protocol Buffers schema with identity keys and device certificates — delivers R1 (part) — proven by core unit tests for signing, chaining and revocation — after spike — ~600 lines — way back: revert, nothing stored
- S2. Add `comvoipd` skeleton with device-key gateway login, PostgreSQL migrations and Compose file — delivers R1 (part) — proven by integration test logging in a device — after S1 — ~700 lines — way back: revert; no users yet
- S3. Add home accounts: OPAQUE login, encrypted vault, recovery key — delivers R10, R2 (storage) — proven by integration tests incl. stale-version merge — after S2 — ~700 lines — way back: revert before first release
- S4. Add the web app shell: first run, sign in, server rail from the vault, add server by domain — delivers R2, R1 — proven by Playwright on two servers — after S3 — ~800 lines — way back: revert
- S5. Add community roles, the signed permission log, permissions engine and member list — delivers R5, R6, R7 — proven by property tests (including log replay matching server evaluation) and Playwright — after S2 — ~1,000 lines — way back: revert
- S6. Add categories, text and voice channel management and server settings UI — delivers R4 — proven by integration and Playwright — after S5 — ~800 lines — way back: revert
- S7. Add invites, kick, ban, timeout and audit log — delivers R12, R13 — proven by integration tests — after S5 — ~600 lines — way back: revert
- S8. Add MLS delivery service and channel groups that follow permissions — delivers R8 (channels) — proven by integration test that a removed device cannot decrypt — after S5, spike — ~900 lines — way back: revert before first release
- S9. Add encrypted text messaging in channels, end to end — delivers R4, R8 — proven by end-to-end test and DB-dump check — after S6, S8 — ~900 lines — way back: revert — worth shipping alone (one self-hosted community with encrypted text)
- S10. Add history keyrings for new members and new devices — delivers R9 — proven by integration tests from record 0003 — after S9 — ~500 lines — way back: revert; old messages stay readable to devices holding keys
- S11. Add friends: identity documents across servers, requests, inbox, verification — delivers R3 (part) — proven by three-server end-to-end test — after S4, S8 — ~800 lines — way back: revert
- S12. Add DMs and group DMs hosted across servers — delivers R3, R11 — proven by three-server end-to-end test — after S11, S10 — ~800 lines — way back: revert
- S13. Add voice channels with MLS call keys over LiveKit — delivers R4 (voice), R8 (calls) — proven by end-to-end call test and 20-person load test — after S8, S6 — ~900 lines — way back: revert
- S14. Add DM and group DM calls with ringing — delivers R3 (calls) — proven by end-to-end call test — after S12, S13 — ~500 lines — way back: revert
- S15. Add encrypted attachments — delivers R14 — proven by integration tests incl. size limit — after S9 — ~500 lines — way back: revert
- S16. Add devices page, device revocation and moving home — delivers R10 — proven by end-to-end tests from record 0002 — after S12 — ~600 lines — way back: revert
- S17. Add load tests for the confirmed targets — delivers quality targets — proven by recorded runs — after S13 — ~400 lines — way back: none needed, tests only

Desktop (Electron) and Android (Capacitor, push) follow as their own plans after S17.

## Open questions

1. Requirements R11–R14 and the proposed quality targets (sizes, retention, accessibility): accept as written? Recommended yes; each number can change cheaply before S5. Owner: Nick.
2. One community per server in version 1: acceptable? Recommended yes; running a second community means running a second server, and the schema does not prevent adding communities later. Owner: Nick.
3. Does a 3,000-device MLS group stay fast in WebAssembly? Settled by the stack spike, extended to measure commit time at 3,000 leaves.
4. Withheld log entries: accept that a server hiding a kick from some members keeps the kicked device reading them until the fork is detected, or bound it by having admins' clients sign the current log head every N hours and clients refuse to send without a fresh signed head (costs sending when no admin has been online for N hours)? Recommended: accept and detect for version 1, add the signed heartbeat as a later hardening step. Owner: Nick.
5. Bans are keyed by identity key, which anyone can mint, so a banned person can return with a new identity unless joining is invite-only. Accept for version 1? Recommended yes, with per-IP limits; stronger ban evasion controls need their own plan. Owner: Nick.
