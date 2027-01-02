---
status: accepted
date: 2026-12-09
decision-makers: Nick (project owner; chose this option and signed permission changes on 2026-12-09; record text accepted 2026-12-13 under his standing delegation)
---

# End-to-end encrypted community channels with history for new members

> **Accounts are chains of steps since 0.19.0.** A message counts as somebody's only from a device that the steps of their account list, as the log has them. No certificate goes along with a message. Where this record says certificate or identity key, read that.

> **Key links in the place of keyrings since 0.19.0.** No member is asked for older keys (decision 4): each commit leaves at the server, for each channel, the key before it sealed under the key after it, and a new device goes back along these alone. What is said below of how sure a key is stays; up to six are held for an epoch, and six more that links led to from the epoch right after. The cost: whoever has one present key and the server's tables opens the channel's whole past, a member without "read message history" together with the operator among them, and nobody notices. See design 0001, *Key links*.

## Context and Problem Statement

Communities have text channels whose readers are decided by roles and permissions (owner's request, 2026-12-09). The stack record (0001) encrypts all messages with MLS. Plain MLS lets a member read only messages sent while they were in the group, so someone who joins a channel, or a user who adds a new device, sees an empty channel. Community chat is expected to show its past to new members who are allowed to read it.

The choice decides the format of every stored channel message, so it is expensive to reverse.

## Decision Drivers

1. The server cannot read channel messages (stack record driver 1).
2. A member allowed to read history sees the channel's past on joining, and on each new device.
3. A member who loses access to a channel cannot read messages sent after that.
4. Every message proves which device and identity sent it.
5. Works with roles changing often and channels of up to 1,000 members, about 3,000 devices (proposed; record 0001's confirmed figure is 1,000 connected devices per host, for latency).

## Considered Options

1. **Epoch keys from the channel's MLS group, shared with new members by existing members.**
2. **Plain MLS: no history before joining.**
3. **Channels not end-to-end encrypted** (TLS and encryption at rest; the server can read them).
4. **A separate channel key handed out by the server** to whoever its permissions allow.
5. **Epoch keys shared by members, with roles held only by the server** (no signed log; whoever runs the server can grant itself access).

## Decision Outcome

Chosen: option 1, **epoch keys shared by members**, because it is the only option that meets drivers 1 to 4 together.

1. Each text channel has one MLS group whose members are the devices of every member allowed to view it. The server tells member devices which devices await adding or removal as roles and permissions change, and any online member device whose own replay agrees commits the change. (Amended while building: the server is not named in an `external_senders` extension and devices do not join by external commit, because every add must pass a member's replay anyway, so a server-signed proposal or a self-join added a path to check without adding a capability; a device whose user gains access is added by the next online member.) (Amended 2026-12-12, before S15: channels whose readers are the same devices share one MLS group, so a membership change costs one commit per distinct set of readers rather than one per channel; which channels share a group is worked out from the signed log by the server and every client alike, and a group's channels always have equal reader sets. One device per server process is asked to commit each change at once, the others in ranked turns unless they are sending; welcomes carry no tree, which travels once beside the commit, so creating a group of 3,000 devices takes seconds rather than about a minute. See the design's "Group work at community size".)
2. **Community state is a signed log, so the server alone cannot add a reader.** The community is founded by its owner's identity key. Every change to the community (settings and join policy, categories, channels, roles, role assignments, overwrites, invites, joins, leaves, kicks, bans, timeouts, nicknames, moderator deletions, identity rotations) is signed by the identity key of the member who made it, and forms a hash-linked log rooted in the owner's founding entry. Each client replays that log with the same permission rules the server uses, and commits an add or sends a keyring only for a device whose user the log entitles. The server orders and stores the log but cannot forge an entry. Each entry's signature covers the previous entry's hash. A join without an invite is an entry signed by the joiner, which clients accept only while the log's join policy admits anyone. Each channel group's context (an MLS GroupContext extension) carries the log head it was last committed under, and each log entry that changes who can view a channel is followed by a commit in that channel's group carrying the new head. Clients refuse a keyring request or message arriving in a channel whose group head predates the newest entry, in their own replay, that changes who can view that channel (commits are applied in the server's order, each checked against the replay at the head it names and never at a head older than the group's, so a lagging group catches up); entries that change nothing for a channel leave its group alone. Before sending in a channel, a client commits the removal of every device whose user its own replay no longer entitles to view it, whether or not the server proposed one. The invite link carries the hash of the founding entry, and each member's saved server list stores it, so every client refuses a log with another root. A server that forges entries cannot add a reader. To bound a server that withholds entries from some members: every message's signed plaintext carries the sender's latest server-accepted log entry whole; a receiver that lacks it fetches the entries in between from the server, asks the sender for whatever the server does not supply, accepts the head only once the chain replays from its own log, and re-submits entries the server lacked; where the server holds a different entry at the same sequence that also replays, the receiver follows the server's and marks the gossiped entry's author as equivocating; it stops sending only when the server supplies nothing at that sequence and refuses a chain that replays, and marks a sender only when the sender cannot supply one, so a made-up or conflicting entry stops no one. Every member client also signs an hourly attestation of its head, kept by the server as the latest per signer outside the log; an attestation counts toward the clocks below only once its head replays in the receiver's log. A client warns after 24 hours without an attestation from a member holding Kick, Ban or Manage Roles, and pauses sending in channels @everyone cannot view after 7 days without one (since 0.16 it asks the person instead: record 0017). Hiding a kick then means hiding every message and attestation of every up-to-date member, and lasts at most 7 days in restricted channels. (Amended while building: commits are no longer refused for naming a head older than the newest entry that changes who can view the channel, because a lagging group must apply the commits before the catch-up commit in the server's order; each is still checked at its own head and never below the group's.) (Amended 2026-12-13: a commit that only adds names its head in its authenticated data, which the committer's signature covers, rather than the group context, so it carries no update path; each device keeps its group's head beside the MLS state. See design 0001, *Adds without an update path*.) (Amended 2027-01-02: each entry and attestation is signed by the member's device, which the log has to list as theirs at that place, no longer by their identity key. See design 0001.) (Amended 2026-12-21: a refusal an honest server may make for reasons the log doesn't show stops no one. See design 0001, *Head gossip*.) (Amended 2026-12-21: it takes the owner's attestation, or those of two members holding Kick, Ban or Manage Roles other than the owner and the reader, since the kick a server hides may be that one member's own. See design 0001, *Attestations*.)
3. Each MLS epoch yields a *channel epoch key*: `MLS-Exporter("moose.v1 epoch-key", "", 32)`. A message is signed by the sender's device key and encrypted once with it (XChaCha20-Poly1305, the group and epoch bound as associated data); the server stores and forwards that ciphertext with its epoch number. The MLS group itself carries only commits and key-sharing messages. (Amended 2026-12-12: since a group may serve several channels, each channel's key is `HKDF-Expand(epoch key, "moose.v1 channel-key" || channel id, 32)`, and keyrings carry only the asking channel's keys.)
4. When a device joins a channel and its user holds the "read message history" permission, an existing member device sends it, inside the MLS group, the list of past epoch keys it holds (the *keyring*). New devices of an existing member receive the keyring the same way. The server marks the request served so only one device answers. (Amended 2026-12-19: a keyring's keys are candidates, tried in turn, since any reader can send wrong ones. A device holds a key only once it opens a message the server stored at the epoch the message's envelope names, holds up to four keys per epoch so a wrong key a member vouched for stands beside the right one rather than in its place (at most one unconfirmed key per member who sent it, and a key that a message confirms as it is first held takes an unconfirmed key's place when four are held), counts a key confirmed once it opens such a message signed by someone other than the members who sent it whose signed body commits to that key (`key_commitment`, HKDF-Expand(channel key, "moose.v1 key-commitment", 32), in messages from versions after 0.4.0: without it a member running a modified client could seal another member's signed text again under a wrong key, which would then look confirmed; a message whose commitment names another key than the one that opened it does not open, since the cipher does not bind its key; a message from an earlier version, committing to none, opens and vouches but confirms nothing), and passes on an epoch's confirmed keys, or every key it holds for the epoch while none is confirmed. A key keeps who vouched for it wherever it goes: across a restart, when its channel moves to another group, when a group is replaced, and to the account's new device after a key change. A saved state lists each epoch's first confirmed key, else its first key held, where version 0.4.0 reads keys, so going back to 0.4.0 keeps every key carried over from it. A key kept by a version that did not record who vouched for it is unchecked: the member whose message first opens with it vouches for it, and a message signed by another member whose body commits to the key confirms it. A device whose keys fail to open a message stored at a past epoch it holds no confirmed key for asks again, up to four times a connection, naming the members whose keyrings offered the keys that failed: their devices neither claim nor answer it, so another reader claims and answers it as any request, and a reader that claims a request and sends wrong keys cannot keep the right ones out. The server cannot see whom a request names, so a named member whose modified client claims it first anyway would leave it unanswered by others: a reader whose claim on a request asked again is refused answers it anyway if it ranks among the first two reader devices the request does not name (the requester's left out), by SHA-256 of the request's seal key and the device's key, so each request asked again draws at most two answers besides the claimant's, never one from every reader.)
5. A removal moves the group to a new epoch, and its key is derived from secrets the removed device never receives, so it cannot read later messages. It keeps the keys it already had: what it could read before stays readable to it. A server removal is only a proposal until a member device commits it, so clients commit pending removals before they send, and the server refuses messages at an epoch with uncommitted removals and refuses history to removed devices.
6. Direct conversations and group DMs name no external sender: only their members can add or remove devices, so the hosting server cannot add itself.
7. Direct conversations use the same format, so a user's new device receives the DM history from their other devices.

### Consequences

* Good, because the server holds only ciphertext and cannot decrypt any epoch, and cannot add a reader without a signed change from a member entitled to make it.
* Good, because new members and new devices see history they are entitled to, without the server holding any key.
* Good, because sender signatures make every message attributable to a device certified by an identity key.
* Bad, because every member device keeps every past epoch key, so a device stolen today exposes the whole history it was allowed to read; plain MLS would expose only the current epoch. This is the cost of having history at all.
* Bad, because history arrives only when another permitted member device is online; a brand new channel member may wait.
* Bad, because permission changes need a client to sign them and every client to replay the log, which is more client work than trusting the server's role data. Without that log (option 1 with server-held roles), whoever runs the server could grant itself a role and receive every channel's whole history.
* Bad, because a server that hides every message and attestation of every up-to-date member from some members can keep a kicked device reading those members' messages for up to 7 days in restricted channels, and longer in channels everyone can view; clients warn from 24 hours.
* Bad, because restricted channels pause sending when no member holding Kick, Ban or Manage Roles has been online for 7 days.
* Bad, because a member entitled to grant access, or the owner, can still let in anyone they choose, and in a community whose signed join policy admits anyone, any new identity (the operator's included) becomes a reader of the channels everyone can view; the guarantee is strongest for invite-only communities and restricted channels; clients show every device joining a channel, and verified friends see a warning on any unverified device.
* Reversing it: stored messages are encrypted under epoch keys, so switching format needs every member to re-encrypt or the old history to be dropped.

### Confirmation

* A test removes a member's device from a channel and shows it cannot decrypt the next message.
* A test joins a device with "read message history" and shows it decrypts messages from before its join; one without the permission gets no keyring.
* A test has the server withhold a kick's removal proposal and shows the next sender's client removes the device anyway, so the kicked device cannot decrypt that message.
* A test has the server serve a log with another founding entry and shows the client refuses to join.
* A test has the server propose adding a device with no signed log entry entitling it, and shows no client commits it or sends it a keyring.
* A test sends a message carrying a forged head entry and shows receivers reject it and keep sending; another withholds a verified entry from the server and shows the holding client re-submits it.
* A test feeds a message signed by a device whose certificate does not chain to the claimed identity and shows the client rejects it.

## Pros and Cons of the Options

### Epoch keys shared by members (chosen)

* Good, because it meets drivers 1 to 4, as above.
* Bad, because of the stored-key exposure and wait for history noted under Consequences.

### Plain MLS, no history before joining

* Good, because a stolen device reveals the least.
* Bad, because new members and new devices see empty channels, which fails driver 2.

### Channels not end-to-end encrypted

* Good, because the server can search, moderate and serve history instantly.
* Bad, because a server operator, or anyone who breaches the server, reads every channel, which fails driver 1.

### A key handed out by the server

* Good, because history is instant.
* Bad, because the server holds the key and could read everything, which fails driver 1.

### Epoch keys with server-held roles

* Good, because clients trust the server's role data and need no signed log or replay.
* Bad, because whoever runs the server can give itself a role and receive every channel's whole history, which fails driver 1.

### Group per channel or per reader set (2026-12-12)

Measured at the target size (1,000 members, about 3,000 devices, 200 channels most of which everyone views), one group per channel made each join cost every online device about 200 commits to apply (about 37 s natively) and the joiner about 200 welcomes (about 2 minutes), which fails driver 5 in aggregate though each group alone meets it. Options weighed:

* **One group per set of readers** (chosen): a join costs one commit per distinct reader set it touches; channel keys are derived per channel so keyrings stay per channel. Bad, because the assignment rule is new shared logic the server and clients must agree on, and a channel whose readers diverge from its group's moves at the cost of a commit, or of a new group when no group has its readers (at 3,000 devices about 3 s on one device and a 4.5 MB tree and welcome fetched by each device).
* **Channels followed only where used**: a device keeps only channels in use in step. Bad, because a channel unused for long needs a new group of every reader, busy channels keep joins touching most groups, and an ask-to-be-added relay is added.
* **One elected committer per channel change**: removes wasted racing commits but leaves 200 commits for every device to apply. Kept, as part of the chosen option.
* **Caching subtree hashes in OpenMLS**: roughly halves each commit; a patch to carry against every release, and still 200 commits.
* **A smaller supported size**: accepts the cost instead of removing it.

## More Information

* MLS exporter: RFC 9420 §8.5. External senders and external commits: RFC 9420 §12.1.8.1 and §12.4.3.2; both are supported by OpenMLS (OpenMLS book, read 2026-12-09, https://latest.openmls.tech/book/).
* The IETF MLS working group has no history-sharing standard as of draft-ietf-mls-extensions-11 (November 2026); if one is published, a new record weighs moving to it.
* Assumption whose failure reopens this record: MLS groups of about 3,000 devices with frequent joins stay fast enough in the WebAssembly core. The stack record's spike, extended to 3,000 leaves, measures commit processing time at that size. (2026-12-12: per group it holds, 185 ms per commit natively; across one group per channel it failed, hence groups per reader set above.)
