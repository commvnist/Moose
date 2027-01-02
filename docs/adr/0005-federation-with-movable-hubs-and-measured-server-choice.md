---
status: superseded
date: 2026-12-12
decision-makers: Nick (project owner; chose option 2 on 2026-12-12)
---

# Federation with movable hubs, replicas on members' servers, and measured server choice

> **Replaced by [record 0024](0024-a-server-stands-alone.md) since 0.19.0.** A server stands alone: it keeps no copies of other servers' conversations, none moves or is taken over, there are no networks of servers, nothing is measured, and a call runs on the server its conversation is on. What follows is how it was.

## Context and Problem Statement

Record 0002 gave every user a portable identity and a home server, and ruled out any server-to-server protocol (its item 7): a client connects to every server it uses, and each conversation or community lives on exactly one server. Record 0004 made a conversation a small community ("space") hosted on the starting participant's home server.

The owner asked on 2026-12-12: if Alice deletes her server, does Bob still have the messages; could two people talk through a community server they both joined; what if the host has bad latency and the conversation should move to the other person's server; and could servers combine into a network for redundancy. He then asked for federation to be part of Moose, with servers chosen "based on performance and throughput and load".

As built today, the answer to the first question is no. Each device keeps the epoch keys of the groups it is in (crates/client/src/engine/restore.rs, `Engine::snapshot`) but no message text, and the ciphertext exists only on the host. When the host stays out of reach for 7 days the app shows the conversation as gone and offers to start a new, empty one (web/src/worker.ts, `GONE_AFTER_MS`, `restartGroup`). Only a server holding the participant's home account may found a conversation (crates/server/src/community/spaces.rs), so a shared community server cannot host it. A call always uses the host's LiveKit, however far it is from the callers.

The choice decides the server-to-server trust model and where each space's data lives, which every stored space, every client and every self-hoster's deployment will depend on, so it is expensive to reverse.

## Decision Drivers

1. **Survives a server's loss.** A conversation or community, its members, and its history readable to them, outlive the server that hosts it, whether it is deleted, broken or slow (owner's questions, 2026-12-12).
2. **Fast where its people are.** Text, history and calls are served from a server close to their participants and not overloaded, chosen by measured latency, throughput and load (owner's request, 2026-12-12).
3. **Security does not weaken.** Servers see ciphertext only; no server, alone or with others, can add a reader, forge a log entry, or impersonate a user (records 0002 and 0003). A hostile server harms no more than the spaces it already serves.
4. **Easy.** Users never pick servers; the app does. A self-hoster joins a network in one step (owner's rule: ease of use is key).
5. **Scales and stays small.** No consensus among all servers; each new server costs others nothing unless it serves a shared space; the protocol stays small enough to review (record 0001 driver 6).
6. **Reuse when well supported and not weakening security** (owner's rule, 2026-12-09).

## Considered Options

1. **Keep client-only, made sturdier.** No server-to-server protocol. Devices keep an encrypted local copy of history; a space can be moved to another server, which members' devices seed from their copies; each call picks the best participant's server.
2. **Hub and replicas (federation in the MIMI style), with measured placement.** Each space has one *hub* that orders it, as today's host does, plus *replicas* on members' home servers and on servers the space's admins add. Servers sync signed, encrypted data to each other. The hub moves by a signed log entry, chosen by measurement, and fails over to a replica.
3. **Multi-master replication (Matrix style).** Every participating server holds the space and accepts writes; servers merge concurrent changes with a state-resolution algorithm.
4. **Operator clusters only.** No federation between operators; one operator runs several machines as one server (database replication, LiveKit multi-region with shared Valkey).

## Decision Outcome

Chosen by the owner: option 2, **hub and replicas with measured placement**, delivered in stages whose first two are option 1's parts. It is the only option that meets drivers 1 and 2 for a space whose host is gone and whose members' devices are offline or new, while keeping driver 3: everything that crosses between servers is either ciphertext or an entry signed by a member, which servers today already store and forward without being able to forge.

1. **One hub orders each space.** MLS needs one agreed order of commits per group (RFC 9420 §14), and the signed log needs one sequence (record 0003 item 2). Each space therefore keeps exactly one hub, which does what today's host does: it assigns log sequence numbers, compare-and-sets each group's epoch, and gives each message its id. No other server accepts writes for the space.
2. **The hub is named in the signed log.** The founding entry names the first hub. A *hub move* entry, signed by a member entitled to make it, names the next. In a community, that is a member with the "manage server" permission, or the app on such a member's device acting by the community's signed placement policy. In a conversation, any member. Clients accept traffic only from the hub their own replay of the log names, so a server cannot make itself hub. A client follows a hub move only if its signer is entitled both at the entry the move builds on and at the client's own latest accepted entry, so a member removed since cannot sign a move that would undo their removal, and honest clients on either side of a split reach the same hub.
3. **Replicas hold copies, not authority.** A replica is a server holding the space's log, group events, message ciphertext and encrypted attachments, kept in step by pulling from the hub: the bytes are signed and hash-linked; a new replica checks completeness against the hub's list of message ids for each range, which costs the hub ids rather than bytes. A new replica takes its first copy, and every later pull, from the hub, as design 0002's S4 built it: the hub's list of message ids carries no digest of each message and file, so another replica could pass on an altered copy that the new one would keep; pulling from the nearest replica waits for such digests. A space has a replica on the home server of each member (unless that home declines) and on each server the space's admins name in a signed entry. A replica serves history reads and relays its own users' sends and commits to the hub, so a device needs one connection, to its home, for every space its home replicates. A replica can withhold or delay, as any server can today; it cannot forge, because every log entry, commit and message is signed by a member device, and clients check each one.
4. **Server-to-server authentication.** Each server has an Ed25519 server key, published at `https://{domain}/.well-known/moose/server`. Requests between servers are signed with it over method, path, body digest and time. A server answers a peer only about spaces in which the peer is named, by the log, as hub, replica, or the home of a member. A request a replica relays for a device carries the device's own signature over the hub's domain, the space, the request, the time and a nonce; the hub refuses a time more than 5 minutes off and a nonce it has seen in that window, and the hub refuses a relayed request without one, so a home cannot act as its user. Fetching follows record 0002's rules: the URL is derived from a domain in a signed document, public addresses only, no redirects, a size cap.
5. **Placement by measurement.** Clients measure round-trip time to each candidate server (members' homes, the space's replicas, and the servers of networks it uses), and read each candidate's signed *load card* (spare CPU, connections, spare bandwidth, whether it accepts hosting and calls). Measurements are shared only inside the space's MLS group, so servers do not learn who can reach which server. A space's hub is the candidate with the lowest activity-weighted 75th-percentile member round trip among those not overloaded. The app proposes a move only when a candidate has been at least 30% and 40 ms better for 24 hours, and at most once a week, so the hub does not flap. Calls choose separately, at each call's start: the server with LiveKit that minimises the worst caller's round trip. Moving a live call is not done, because a LiveKit room must fit on one node (LiveKit self-hosting docs).
6. **Failover.** If the hub is out of reach from its replicas and from most members who report for 15 minutes, a member device entitled to move the hub signs a move to the best-scoring replica. A failover move counts against the one-move-a-week limit unless it carries signed reports, from most members, that the hub was out of reach, or every other member's home is out of reach too (owner's decision, 2026-12-14). If the old hub was only cut off and comes back, the log branch holding the move wins, and the losing branch's entries are carried onto it by a `LostBranch` entry any member's device signs, which keeps only what narrows a member's access (a kick, ban, leave, role or role-permission change, channel overwrite or timeout). Until that entry is on the winning branch, the new hub holds each member to the narrower access, from the losing branch the old hub answers with when it gives way: a member removed or banned there is served no messages, history or calls, and their writes are refused, and a timeout or permission taken there holds for what members send and for calls; who may read a channel otherwise narrows, and the next commit removes a removed member's devices, once the entry is carried, which the new hub offers every connected device to do. An old hub that can be reached takes a failover only within the weekly limit, unless exempt or no other member reached it (a write, or their home following it) while the signer's report says it was out of reach, and refuses one whose reporter wrote to it after their report says it was out of reach. The branch that starts with a failover wins, unless its signer is not a member at the other branch's head or the other branch moved; between two failovers the lower entry hash wins. Sends the losing branch accepted are resent by their senders' devices, which already keep a send id for each message so the hub stores it once. A group whose epochs forked is replaced, as the app already does when a group breaks.
7. **Networks.** A *network* is a list of servers, each listed server's operator publishing the same signed list. Joining one is one step for a self-hoster: the operator pastes a network invite. A server offers its network peers replica and call capacity. A space's admins can turn on "keep copies on my network", which adds network servers as replicas by a signed entry.
8. **Conversations on shared servers.** A server may host a conversation for participants who are all its members, if its operator allows it. Placement treats such a server as one more candidate, so two people who share a community can talk through it if it is the fastest for both.
9. **Devices keep their history.** Each device keeps an encrypted local copy of the messages it has received (encrypted at rest under its device storage key), so a user still has what they saw while every server is out of reach.

### Consequences

* Good, because a space survives its hub's loss: replicas on members' homes hold its whole history, and a hub move makes one of them the hub. Bob keeps the messages if Alice deletes her server.
* Good, because conversations and calls run on the server closest to their people, and move when that changes.
* Good, because a device connects to its home for every space its home replicates, rather than to every server, which answers record 0002's battery assumption. A device's message traffic reaches the hub only through its home; probes and call media still reach the probed or chosen servers directly, which see the device's address.
* Good, because servers trust each other for nothing but availability: a hostile peer can only withhold or delay what it serves, as a hostile host can today.
* Bad, because metadata spreads. Each replica sees the space's signed log in full (its name, channels, roles, nicknames and membership) and message timing and sizes, as the host alone sees today. A member's home learns which spaces that member is in, which it does not today. Admins see where copies are kept; a space can turn replicas on other homes off, at the cost of driver 1.
* Bad, because the server gains a second protocol to defend: signed server-to-server requests, replication and relay. That is about as much code as the delivery module.
* Bad, because a failover during a partition can make a member see their message sent again once, below newer ones and with the time it was first written, and a forked group be replaced.
* Bad, because a hub move copies the whole history to the new hub if it is not yet a replica, which for a large community is minutes of transfer.
* Reversing it: the hub-move and replica entries enter every space's signed log, and servers with peers depend on the server key. Going back to one host per space means freezing each space on its current hub and ignoring those entries. That is a forward change, possible but disruptive.

### Confirmation

* Two-server and three-server integration tests: a replica serves the full history after the hub is stopped; a move to a replica keeps history and membership; a server that is no replica, member home or hub gets 404 for a space.
* A test has a replica alter a message, a commit and a log entry, and shows clients reject each one.
* A test has a server sign a hub move without an entitled signer, and shows no client follows it; another has a kicked member sign a move built on an entry before the kick, and shows no client follows it.
* A partition test with a kick on the old hub's side shows that, from when the old hub gives way, the winning side's hub serves the kicked member as no member and refuses their writes, and that once a member carries the kick the log removes them; the kicked devices' leaving the channel's encryption group at the next commit follows from the log, as after any kick.
* A test shows a server refuses a call ticket from a hub with which it shares no space, member or network.
* A partition test: cut the hub off, fail over, reconnect the old hub; every message sent on either side reaches every member exactly once, and a forked group is replaced.
* A placement test with simulated round trips shows the hub moves only after the 24-hour margin, and never twice in a week.
* A browser test: a call between members near server B uses B's LiveKit although the space's hub is A.

## Pros and Cons of the Options

### Keep client-only, made sturdier

* Good, because it adds no server-to-server protocol, so driver 5's attack surface stays as record 0002 left it.
* Good, because its parts (local history, per-call server choice) are cheap and are the first stages of option 2. Moving a space without servers talking needs members' devices to upload history to the new server, which restores only what they held.
* Bad, because a space's history survives only as far as members' devices held it. A new member, or a member on a new device, gets what one online device can upload, and a large community's older history is lost when its host goes. This fails driver 1 in the cases that matter most.
* Bad, because a device still connects to every server, and a dead host still breaks sending until a member's device notices and moves it.

### Hub and replicas (chosen)

* Good, because it meets drivers 1 to 4, as above.
* Good, because it keeps one order per space, so MLS and the signed log need no merge rules beyond the existing fork rules.
* Good, because it is the model the IETF MIMI working group is standardising for MLS rooms across providers (draft-ietf-mimi-protocol-07, November 2026: "Each MIMI protocol room is hosted at a single provider"), so Moose's model can later speak it.
* Bad, because of the metadata spread and the new protocol, as under Consequences.

### Multi-master replication

* Good, because any server can accept writes while others are cut off.
* Bad, because MLS cannot merge concurrent commits: one order per group is required, so writes to groups would still need one server, which is option 2 with extra machinery.
* Bad, because state resolution is hard to get right. Matrix "optimistically applies changes to room state without waiting for all servers to achieve consensus" (matrix.org, Project Hydra, August 2025), and that work found two security flaws in it (CVE-2025-49090, CVE-2025-54315). This fails drivers 3 and 5.
* Bad, because the owner ruled out building on Matrix (record 0001).

### Operator clusters only

* Good, because LiveKit's distributed mode already chooses a node by region and load, given a shared Redis (LiveKit self-hosting docs, "Distributed multi-region").
* Good, because it needs no change to the protocol.
* Bad, because it protects only against losing a machine, not against an operator leaving, which is the owner's first question. It fails driver 1.
* Bad, because a shared database across operators means each can read and change every other's server. It does not combine independent servers.
* It remains open to any operator as deployment, beside option 2.

## More Information

* Supersedes, once accepted: record 0002 item 7 (no server-to-server protocol), replaced by items 3 and 4 above; record 0002 item 6 and record 0004's host rule (a conversation lives on its starter's home), replaced by item 2 and placement; record 0003 item 2's "the server orders and stores the log", which becomes "the hub orders it; replicas store copies". Every other item of those records stands.
* MIMI is adopted as a model, not as a wire format: draft-ietf-mimi-protocol-07 is a working-group draft (2 November 2026), not an RFC, and no maintained Rust implementation was found. If it becomes an RFC, a new record weighs speaking it between servers.
* The plan that delivers this record, in stages each worth shipping, is docs/design/0002-federation-and-server-selection.md.
* Assumptions whose failure reopens this record:
  1. Replication keeps up: a replica of a 1,000-member community lags its hub by under 5 seconds at the design's load (about 100,000 messages a day). If not, replicas fall back to pulling history only on demand, and failover loses what they have not pulled.
  2. Members accept that their home learns which spaces they are in. If not, replicas become opt-in per member, which weakens driver 1 for that member.
  3. Round-trip time measured from clients predicts user-felt speed better than server-side measures. If not, placement weighs server-to-server round trips as well.
