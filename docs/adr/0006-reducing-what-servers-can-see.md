---
status: accepted
date: 2026-12-15
decision-makers: Nick (project owner; approved the four changes on 2026-12-15, chose on 2026-12-15 to hide member lists in the same change, and delegated open questions to the recommended answer on 2026-12-09)
---

# Reducing what servers can see

## Context and Problem Statement

Message content, call media and attachments are end-to-end encrypted, but every server still learns a great deal around them. Before this record, a community's server:

- stored which device sent each message (`messages.sender_device`), because sending happens on a signed-in connection;
- held every member's identity document, with their address (`name@home`) and display name, and their devices' labels ("Firefox on Linux"), in its signed log and its `identities` table;
- stored the names of the community, its channels, categories and roles, channel topics, nicknames and ban reasons in plain text in the signed log, which it replays;
- saw the exact size of every message and file;
- kept each member's last network address (`member_presence.prefix`, an exact IPv4 address or IPv6 /64) for 30 days, to extend bans to it, and logged client addresses at debug level;
- kept the sender of every inbox item, deleted or not, for 30 days after it arrived.

The owner approved four reductions: sealed sender, hidden membership and names, size padding, and minimal logs by default, and chose to hide member lists in this same change. This record settles what each one means in ComVOIP's design, where the server replays a signed log to enforce who may read and send, and what each one cannot hide.

## Decision Drivers

- The server must keep enforcing the log: it still refuses a message from someone not entitled to send, orders commits, and keeps a removed member's devices away from new keys (R8).
- Spam and abuse control must survive: every limit the server applies to a signed-in member today applies to sealed sending too, paid in tokens.
- Wire format and stored data stay additive (record 0004): an app from before this change keeps working against a new server, and a new app against an old one; a writer whose output older apps cannot read waits a release (P5).
- Ease of use: nothing new to set up for users or self-hosters; the reductions are on by default.
- Reuse well-supported components that do not weaken security (owner's rule).

## Considered Options

1. **Member keys per community, sealed sending with anonymous tokens, names sealed under a per-community key, padding in the apps, and minimal records on the server** (chosen).
2. **Names only:** seal names and senders, and leave each member's identity document in the log.
3. **Server-blind communities:** move permission enforcement entirely to the clients (the server only stores and forwards), so the server needs no member list at all.

## Decision Outcome

Chosen option: **1**, because it removes the most identifying data the server holds today (who its members are, who wrote which message, what every channel and role is called, exact sizes, network addresses) while the server keeps enforcing the log.

- Option 2 leaves every member's address and display name with each community's server. The owner chose to hide them now.
- Option 3 lets any device that ever held a key flood a channel, and leaves the server unable to refuse a removed member's traffic, which R8 relies on. It is refused.

### 1. Member keys (hidden membership)

A member joins a community not as their identity but as a **member key** made for that community alone. The server sees member keys and their devices, never the identity behind them; the other members see who is behind each key.

- **Making it.** The member key is random, made by the device that joins a community away from the account's home, and kept in the vault item `members` (which every device of the identity opens) under the community's root hash, which stays the same if the community moves to another server. It is used only once the vault holds it, so every device of the account takes part under the same key; an account whose device can't reach the vault joins with its identity, as before this change. Founders, and members joining their own home's community, keep their identities: a home sees the account anyway, and a founder's root is known only after the founding. Every device derives from the member key's seed, with HKDF-SHA-256, a member device key for each of the identity's devices, from the device's public key. A later join, another device or a rejoin after a ban reuses the kept key, so a ban on it holds for as long as the vault keeps it; a person who drops it and rejoins comes back under a new member key, as someone with a new account does today, and needs an invite to.
- **Member recovery key.** Random too, made with the member key and never derived, so holding the identity key gives no power over it. Its seed is sealed to the identity's recovery key (the X25519 half, with the core's sealed box, as the vault key is sealed today) and kept, with its public half, beside the member key in the vault; only the recovery key opens the seed.
- **The member document.** An identity document signed by the member key: its address `m-{first 10 bytes of the member key, base32}@member.invalid` (the reserved `.invalid` domain, which nothing resolves); no display name; the member recovery key; certificates for the member device keys with no label and `issued_at` 0; and the identity document's version. Servers and older apps take it as any identity document, since every check they make (signatures, devices, versions, the pinned recovery key) holds for it.
- **Who is behind it.** A member's texts carry a sealed profile (sealed as names are, below) inside the message's sealed body, which only the channel's readers open: the member's own identity document and a binding, signed by the identity key, naming the member key (random for each community, so a binding copied elsewhere names a key no one else holds). It rides the member's first text in each channel at each group epoch, so members added since, who can't open older messages, learn it too; the log gains no entry kind or field, so servers and apps from before this change replay it unchanged. A member's app opens it, checks both signatures, keeps the newest per member key, and shows the identity's display name and address for that member key; the friend and message actions use it. Until a member's text brings one, the app shows the member as "Member" and the first characters of their key.
- **Signing in.** Each community's engine runs with the member keys as its keys, on a connection of its own signed in with them, so sign-in, entries, key packages, MLS credentials, attestations and calls in the community use member keys throughout. Conversations hosted on the same server keep their own connection, signed in with the identity, as today (design 0001's one connection per server becomes two where the user holds a member key there).
- **Paths keyed by identity.** Three server paths ask whether an identity is a member of the community. Moving home to the community's server admits a member key's holder by the identity's move proof with the member key's profile and the member key's signature on the same proof beside it, which shows the link to that server, as becoming its home does anyway; the member key stays in use there, and the home keeps a connection signed in with the identity for its conversations. Hosting a conversation for community members (record 0005, off by default) and issuing call tickets for community members (`tickets`) count only identities: a member who joined with a member key is served by them as a user with no account there is. When the identity document changes (a device added or removed, a new display name), each community's member document is derived again, with the same version, and the engine submits it as it submits a newer document today.
- **Key changes.** When the identity key changes by the recovery key (record 0002), each community's member key is replaced by a new random one, keeping its member recovery key. The device making the change opens each member recovery seed with the recovery key and submits `RotateIdentity` with a statement from the old member key to the new one, signed by that member recovery key. A thief holding the old devices, and with them the old member keys, can sign no such statement, as today.
- **Where it applies.** Members who join or found a community from this change on. Members who joined before keep their identities, since moving them to a member key would show the server which key is whose. Conversations (direct and group, at most 10 people) keep identities: each is hosted on one participant's own home (design 0001's DM-host rule), invites name the invitee's identity, and the failover rules of record 0005 find members' homes by their addresses.
- **What it cannot hide.** A server that is a member's home, or that hosts a conversation the member is in, sees the identity's connection beside the member key's from the same address; it can link the two by network address and timing, and a home's database by the times the account and the join were written. A new user who joins by a community's invite makes that server their home (design 0001's onboarding), so for them member keys hide nothing from it; they hide members who join with an account from elsewhere, from community servers that are neither their home nor a host of their conversations, and from a copy of those servers' databases. The number of devices and the document's version are visible, as small numbers many members share.

### 2. Hidden names

- **Names key.** Each community and conversation has a 32-byte names key, made by the device that founds it (or, for a community founded before this change, by its owner's device the first time it opens it as an up-to-date member). The key is derived (HKDF-SHA256) from the namer's identity key and an 8-byte random salt, so any device of that identity can derive it again, even after the device that made it is lost before sending a message. The log names the key by `names_key_id`, the salt followed by the first 8 bytes of `SHA-256("comvoip.v1 names-key" ‖ key)`, in `Found` or `SetCommunity`; the server never sees the key.
- **Sealed fields.** New `bytes` fields sit beside these names the log holds: community, conversation, category, channel and role names, channel topics, nicknames and ban reasons; member profiles (above) are sealed the same way inside message bodies; automod rule names and terms stay plain. A sealed value is `check (8) ‖ nonce (24) ‖ XChaCha20-Poly1305(length ‖ text ‖ zero padding)`, where the check is the first 8 bytes of `SHA-256("comvoip.v1 names-key" ‖ key)`, the plaintext padded to a power of two of at least 32 bytes, with the field it fills in the associated data, so a value cannot be moved to another field. A writer puts a placeholder, `…`, in the plain field, which older apps show.
- **Display rules, not log rules.** The replay accepts every entry it accepts today, whatever its sealed fields hold, so old and new replays never disagree about the log. Apps show a sealed value that opens; one that does not open (no key yet, too long, malformed) shows the placeholder; an entry with no sealed value shows its plain text.
- **Getting the key.** Every sealed message's body carries the community's current names key, so another device of a member, or a member who joined by a link without it, gets it from the first message it opens. A conversation invite does not carry it: inbox items are not sealed to their recipient, so the recipient's home would read it; invitees take it from the conversation's first message. For the same reason the invite names the conversation only by the placeholder; the invitee's app takes the name from the log once the key opens it.
- **Writers.** A sealed nickname's plain field takes `…` or `⋯`, whichever differs from the member's current plain nickname, since older replays refuse a nickname equal to the current one as changing nothing. A device that holds no key while the log names one writes no name: the change is refused with "Names here are sealed, and this device hasn't got their key yet", until a message brings the key.
- **A community's own name.** Until invite links carry the key (P5), a community's (space 0's) own name stays plain, since its invite page shows it to people who hold no key; conversations' names are sealed from the start. P5 seals community names too. Invite links carry it as a third part after the code and root (`/invite#{code}.{root}.{key}`, in the fragment, which browsers never send); since apps from before this change refuse a third part, apps read it from this change on and write it only from the release after (P5). `InvitePreview` carries the community's sealed name, which the invite page opens when its link holds the key. An app takes a key only if its id is one the log names. A member who joined without the key sends their sealed profile with their first text once they hold it.
- **What it cannot hide.** The key never changes: every member, every former member and everyone holding a link that carries it keeps it. Names and member profiles are hidden from the server only while none of them gives it the key; in a community anyone can join, the operator can join and read them. Names written before a community had a key stay in its log as plain text, as do identity documents of members who joined before this change.

### 3. Sealed sender (communities)

A message's sender is already hidden inside its ciphertext (the sealed body is signed by the sending device and encrypted to the channel's readers). Only the connection gives the sender away. With sealed sending, a device sends community messages and creates and removes their uploads over an unauthenticated request, paying with anonymous tokens instead of its session. This change's app sends texts without files sealed; texts with files, keyring requests and answers, and pin lists go signed in, and the app takes up the server's sealed uploads and CONTROL tokens in a later change.

- **Tokens.** Each server has one POPRF key (RFC 9497, partially-oblivious mode, ristretto255 with SHA-512, the `voprf` crate already used through `opaque-ke`), kept in the database (`token_key`) beside the server's other keys. A signed-in member asks for tokens with `GetSendTokens { batches[] }` (at most 8), each batch `{ class, channel, blinded[] }` (at most 64 inputs); the answer names the token key, the server's current `rights` and `period`, and each batch's evaluations, empty where the member isn't entitled or its charge is refused. The server evaluates each blinded input with the public input `"comvoip.v1 send-token" ‖ space ‖ class ‖ channel ‖ rights ‖ period`, with one proof per batch, only where the member is entitled now, exactly as a signed-in send is judged:
  - SEND, for one channel: the member may send there (Send Messages, not timed out). A token pays for 4 KiB of message; a message pays one token per 4 KiB it holds.
  - SEND_FILES, for one channel: as SEND, with Attach Files too; a sealed message carrying attachments pays in these.
  - CONTROL, for one channel: the member's devices may read it (keyring requests and answers, entry requests and deliveries), 4 KiB a token.
  - UPLOAD, for the space (channel 0): the member may attach files in some channel; one token pays for each MiB of a sealed upload.
- **Allowances.** Token fetches spend the limiters signed-in members spend today, in memory as now: SEND, SEND_FILES and CONTROL tokens charge 4 KiB each to the 64 MiB-an-hour store allowance that messages and commits share, and UPLOAD tokens charge 1 MiB each to the media allowance (`max(1 GiB, twice the largest file)` an hour). So a member can store no more an hour sealed than signed in. The fixed batches below are free: at most 4 tokens per member, channel and class an hour (2 at the hour, 2 after `rights` changes), whatever `rights` does; tokens beyond them are charged.
- **Redeeming.** `POST /v1/sealed` takes one gateway `ClientFrame` without a session: `SendMessage`, `CreateUpload` or `RemoveUpload` in space 0, carrying its tokens (each its 32-byte input and its output), and answers with a `ServerFrame` holding its `Response`, to the app at any origin; the app posts with no cookie and no referrer. A message pays exactly one token per 4 KiB of envelope begun, an upload one per MiB. The server recomputes each output for the public input the request implies (the message's channel and class, the token's rights and period) and compares it in constant time, then judges the request as a signed-in one: the channel's epoch, `GROUP_BEHIND`, size, retention. It records each input's hash as spent under a unique key in the database in the same transaction that stores the message or upload, so a refused request spends nothing and a second use is refused. Sealed requests are limited per client network (10 a second, 200 at once), since checking tokens costs work before anything is known of the sender.
- **Signed in only.** A pin list, and any text in a channel with slow mode on, is refused sealed with `SEND_SIGNED_IN`: both are judged by who sends (Manage Messages, the sender's last text). The app sends them on its connection, and doesn't fetch tokens for channels with slow mode.
- **Reports.** A report names a message by its id, and the moderator's device checks the report's copy against the server's record. A message stored sealed has no sending device on record, so the listing carries its stored envelope instead, and the moderator's device opens it itself and requires the copy to match it word for word, from the same device at the same epoch; one it can't open is shown as unconfirmed.
- **Sealed uploads.** A sealed `CreateUpload` returns, beside the blob's id and upload token, an attach secret. A sealed `SendMessage` attaches a blob only with that secret, and only a blob created sealed; a sealed `RemoveUpload` removes one with it. Uploads are paid for in full up front, so the tokens bound how much a member can leave unattached; an unfinished upload lapses with its upload token, and a finished one never attached is deleted by the 24-hour sweep, as today.
- **Retries.** A sealed message is stored with an empty sender device. A retry carries the same `send_id`: the server answers a sealed `SendMessage` whose `send_id` it already stored in that space with the stored acceptance before looking at its tokens, so a send whose answer was lost is stored once (the existing unique key, `(space, sender_device, send_id)`, holds it, with the sender empty).
- **Rights and periods.** A token names the hour it was issued in (`period`) and is accepted that hour and the next; spent inputs are deleted after that. It also names `rights`, the sequence of the newest entry that narrows what someone may send or read: Kick, Ban, Leave, Timeout, SetMemberRoles, EditRole, DeleteRole, MoveRole, SetOverwrite, DeleteChannel, DeleteCategory, RotateIdentity, an UpdateIdentity that removes a device, and an EditChannel or EditCategory that moves a channel or changes its sync. A token is refused (`STALE_TOKEN`) once a newer such entry exists, so a kick, ban, timeout or role change stops every token issued before it at once.
- **When apps fetch.** While online, an app fetches a fixed batch (2 SEND tokens) for every channel it may send sealed in at a random moment in the first 5 minutes of each hour (or within 5 minutes of coming online later in the hour) and, once an hour at most, at a random moment in the 5 minutes after an entry that changes `rights`, whether or not it sends, and tops a channel up (4 tokens) when it runs out, the text waiting for the answer. A text the wallet can't pay for (a top-up came back empty, or one longer than the tokens held) goes signed in. A server ahead of the device's replay answers with newer `rights`; the device keeps those tokens rather than fetching again until its replay catches up. The fixed batches come from every online member alike; the top-ups are linkable in time to the sending that used up the batch. However often `rights` changes, at 1,000 online members with 50 channels each the free batches cost the server at most 400,000 evaluations an hour, spread over 5-minute windows.
- **Older servers.** An app whose server refuses `GetSendTokens` as unknown (`MALFORMED`) sends signed in, as before, for the rest of the connection. A sealed request the app couldn't post goes again with the same tokens and send id, 4 seconds later and doubling to a minute, so it is stored once; one refused for its tokens (spent, or not for it) goes signed in, where the server says plainly whether it may be sent; `STALE_TOKEN` empties the wallet and the text goes again with new tokens.
- **Where it applies.** Community channels (space 0), where many members share a channel. Conversations keep sending on the signed-in connection, for the reasons member keys don't apply to them. Requests passed through a home (`ToHub`) are signed by their device and stay so.
- **Token key consistency.** Every message body a device seals carries the token key it was given (`SealedBody.token_key`, once it fetched tokens); a reader given a different key is told once "This server may be tracking who sends". Apps built with `VITE_COMVOIP_SEALED=0` send signed in throughout.
- **What it cannot hide.** The network address and timing of each request: a device that sends sealed messages from the address its signed-in connection uses is linkable by an operator who watches both, which is the normal case. Tor or a VPN hides that (a separate item the owner did not take up yet). Tokens hide a sender only among the members who fetched tokens for the same channel, hour and rights; in a channel where one member is active, that is one member. With member keys, what such linking yields is a member key, which tells a server that is not the member's home no identity.

### 4. Size padding

- **Messages.** The sealed plaintext gains a `padding` field that brings it to the next power of two of at least 512 bytes, at most the 64 KiB message limit less the seal's tag. Older apps ignore the field.
- **Files.** A file is padded with zero bytes to its Padmé length (at most about 12% more, leaking at most log log of its size) before sealing; the message's attachment record gains `padded_size`, and readers cut the file back to `size`. A file without `padded_size` (sent before this change) opens as before. The server allows uploads up to the sealed length of its padded limit, so no file the app allows is refused for its padding; an app whose padded upload is refused as too large by a server from before this change sends it unpadded. Apps from before this change expect exactly `size`'s sealed length, so apps read padded files from this change on and pad them only from the release after (P5).
- **Not padded:** MLS commits and welcomes, whose sizes follow the group's size; log entries (their sealed fields are padded); vault items; inbox items.

### 5. Minimal logs by default

- **Network addresses.** Bans no longer extend to the banned member's network unless the operator sets `COMVOIP_NETWORK_BANS=true`; while it is off, the server records no member's address or last-seen time, checks no join against banned networks, and deletes the prefixes it recorded before (`member_presence` and `ban_prefixes`) when it starts. No log line names a client's address; Caddy writes no access log (it writes none unless configured to), and LiveKit logs errors only.
- **Inbox.** When the recipient deletes an inbox item, the server keeps only its id (to store a retry once, until 30 days after it arrived) and forgets its sender.
- **Sealed messages** are stored with no sender device (above).
- **What stays:** memory-only rate limits and allowances, which reset with the process; message ciphertext and its time, kept for the community's retention as history; database backups, which the operator rotates.

### Consequences

- Good: a community server that is not a member's home, or a copy of its database, no longer learns who its members are: it holds member keys and devices, not addresses, display names or device labels.
- Good: anyone who copies a server's database no longer learns which member key wrote which community message, among the members who held tokens for that channel that hour; an operator watching traffic still can, by network address and timing, unless members use Tor or a VPN.
- Good: the server no longer learns what any channel, role or community is called (while no one gives it the names key), exact file sizes, or members' network addresses.
- Good: a kick, ban, timeout or role change still stops a member's sending at once, now through the token's `rights`, and every limit on a member's storing holds sealed.
- Bad: a user with a member key on a server keeps two connections to it, and loses there the conversation hosting and call tickets offered to community members.
- Bad: each online member fetches tokens for every channel they may send in each hour and after each entry that changes `rights`; a sealed message costs one more round trip (an HTTP request beside the open connection), and one more when its tokens went stale.
- Bad: every message stores at least 512 bytes and up to about twice its size, counted against the 64 MiB-an-hour message allowance and history storage; padded files take up to about 12% more space.
- Bad: older apps show `…` for sealed names and `m-…@member.invalid` for members who joined with member keys.
- Bad: with network bans off by default, a banned member can rejoin a community anyone can join under a new identity unless the operator sets `COMVOIP_NETWORK_BANS=true`; upgrading turns the extension off on servers that had it (design 0001's ban-evasion defence).
- Follow-ups: member keys for members who joined before this change, offered to them knowing the link it reveals; sealing inbox items to the recipient; Tor support and cover traffic (not approved yet).

### Reversing it

- P1: setting `COMVOIP_NETWORK_BANS=true` restores ban extension for new bans; prefixes deleted while it was off, and the senders of deleted inbox items, are gone.
- P2, P5: reverting the writers stops padding; padded messages and files already sent keep opening in apps from this change on.
- P3: sealed names written into a log stay there: reverting the apps shows `…` for them for good, so a revert past P3 keeps the reading half.
- P4: member keys already in logs stay members; reverting the apps makes those members join again under their identities (their roles stay with the member keys), so a revert past P4 keeps deriving member keys for communities joined with them.
- P6: a server image from before this change reads sealed messages (empty sender, unchanged columns) and answers sealed requests 404; apps then send signed in again.

### Confirmation

- Core tests: member keys (member device keys the same on every device, a member document that verifies and names no address or label of the identity), the profile binding (a binding for another key refused), member rotation statements (one signed with keys derived from the identity key alone refused); sealed names round trip, a cleared name left unsealed, padding sizes, a value moved to another field failing; token round trip with proof checks (a server key the app was not given fails); Padmé lengths.
- Server integration tests: a member key signs in and joins with no address the server can resolve; moving home admitted by a member proof with its binding; a sealed message stored with no sender and delivered; a token spent twice, from an older period, from before a kick, for another channel or class, or for another space refused; a refused sealed send spends nothing; a sealed retry stored once; a token fetch refused past the allowance, for a channel the member may not send in, and for a timed-out member; an upload, its removal and its message sent sealed, an attach without the secret refused; no presence row written while network bans are off, and old ones deleted at start.
- Engine tests: members shown by their sealed profiles; the names key carried by messages adopted only when the log names it; a device without the names key refusing a change that writes a name; a second sealed nickname given the other placeholder, so apps from before sealed names keep replaying; a stale token fetched again and the message sent once; signed-in sending when the server doesn't know `GetSendTokens`.
- Browser suite: the existing flows pass with member keys, sealed sending, sealed names and padding on.

## Pros and Cons of the Options

### Member keys, sealed sending, sealed names, padding, minimal records (chosen)

- Good, because each part adds fields and requests beside today's, so older apps and older servers keep working.
- Good, because the server still refuses every send it refuses today, and a member key reuses today's identity code paths.
- Bad, because a member's home server can still link their member key to their account by traffic, and sealed sending hides senders only from someone without the network view.

### Names only

- Good, because no derivation, profile binding or member rotation is needed.
- Bad, because every community server keeps every member's address and display name.

### Server-blind communities

- Good, because the server would need no member list.
- Bad, because a removed member's device could keep flooding channels and the server could not refuse it (R8).

## More Information

Assumptions that would reopen this record: most members not using Tor or a VPN (if they do, the network view stops linking sealed sends); communities of more than a handful of active senders (in tiny ones tokens hide little); members joining communities away from their home, which new users invited to a community do not (if most members are at home on their community's server, member keys hide little from it); apps from before this change still in use (P5 waits for them).

## Steps

Each step is committed and reviewed before the next builds on it. P1 to P3 ship first, in one change; P4 and P6 follow in a second, and P5 in the release after that.

- P1. Minimal logs: `COMVOIP_NETWORK_BANS`, no presence records while off and old ones deleted at start, inbox deletions forget the sender, no address in logs, the self-hosting guide and the design's personal data table and threat lines — proven by server tests — ~200 lines — way back: revert (deleted prefixes and inbox senders stay gone).
- P2. Padding: the sealed body's padding (on), padded files read by apps and allowed by the server, Padmé in the core — proven by core tests and the browser suite — ~250 lines — way back: revert.
- P3. Sealed names: the names key, sealed fields and their display rules, the engine's keys (messages, conversation invites, founding, the owner's first open), links read with a key, `InvitePreview`'s sealed name, the app showing and writing names — proven by core and engine tests and the browser suite — ~900 lines — way back: revert, keeping the reading half once any name was sealed.
- P4. Member keys: member keys and recovery seeds kept in the vault by root, member device key derivation, member documents and profile bindings in the core; move-home admission by member proof; the app running community engines on member keys over their own connection, the vault's member recovery seeds, sealed profiles in Found, Join and UpdateIdentity, members shown by their profiles, member rotation — proven by core, server and engine tests and the browser suite — ~1,200 lines — way back: as "Reversing it" says.
- P6a. Tokens in the core: issuance, proofs, redemption, rights — proven by core tests — ~300 lines.
- P6b. Server: the token key, `GetSendTokens` charging today's allowances, `/v1/sealed` with spent tokens, sealed uploads, removals and attach secrets — proven by server integration tests — ~700 lines.
- P6c. Engine: the token wallet and fetching rule, sealed sends and uploads, stale tokens, the token key check, the fallback for older servers — proven by engine and server tests — ~600 lines.
- P6d. Web app: the sealed transport in the worker, and the suite passing — proven by the browser suite — ~150 lines.
- P5 (the release after). Writers apps from before this change cannot read: names keys in invite links and padded files — ~30 lines — way back: revert.
