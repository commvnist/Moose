# Federation and measured server choice

- Status: draft, 2026-12-12
- Owner: Nick
- Approvers: Nick
- Decision record: docs/adr/0005-federation-with-movable-hubs-and-measured-server-choice.md (proposed)
- Changes: 2026-12-12 first draft. 2026-12-13 open question 5 settled, and S1 as built. 2026-12-13, during S2: the device's `history` keeps each message as it opened (text and its files' keys) rather than its ciphertext and epoch, sealed under the same storage key as the engine's saved state, which already holds every epoch key, and bound to the key it is stored under; it is keyed by the space's host and id, its log's root, the channel and the message id, so a server reset to another community never shows the old one's; a device shows the newest 50 kept messages of each channel (as many as the engine's first page of history) and pages back through the rest 200 at a time; a direct conversation whose server is gone a week is shown as gone too (read-only, without the group's restart); a conversation another one replaced (a restarted group, a direct conversation started again after a move) stays listed, read-only, on every device until removed; removing the device, a key change made on another device, leaving a community, and removing a replaced conversation or a gone group from the list (on any of the account's devices) delete the copies; the app flag is `VITE_COMVOIP_LOCAL_HISTORY` (on unless built with `0`, which erases what was kept). 2026-12-13, during S3: only conversations move (communities need their own design, open question 6); the completeness check by id list and the weekly move limit are built. 2026-12-13, during S4: replicas are kept only of conversations; `ReplicaSet` carries only `homes` (on or off) until server networks (S8); a replica pulls from the hub alone, its first copy included, since a replica passing on its copy could alter it (a digest of each message and file in the hub's list of ids would let another replica serve it); clients read from their own home's replica while the hub can't be reached. 2026-12-13, during S7: placement moves conversations only (no `PlacementPolicy` entry); the load card carries the process's spare CPU alone; a server hosts conversations for its community's members only with `COMVOIP_HOST_FOR_MEMBERS`, by a member's signed `CopyGrant`; calls still choose by the starting caller's own probes (R5 unchanged). 2026-12-13, during S5: the relay is two peer requests, one per request and one streaming the conversation's events, not a tunnel; the home relays reads to the hub too, and files and calls still go to the hub directly; a relayed request is refused unless the log names the relaying server as its member's home; S5 as built. 2026-12-13, during S8: networks serve conversations only ("a space's admins" reads as a conversation's members, since communities keep no replicas, open question 6); a network's id is its keeper's server key and its invite names the keeper's domain rather than a list URL; network peers pull the list of conversations to copy from the hub; calls on network peers' call services are not built.

## Problem

Each conversation and community lives on one server, and its message history exists only there: devices keep the keys but not the messages. When that server is deleted, every member loses the history, and after 7 days the app offers only an empty restart. When the server is far from its members or overloaded, text and calls are slow, and nothing moves them. Self-hosters cannot pool servers for redundancy. This hurts every user of a space whose host is small, far away, or run by someone who may stop.

Signals, with readings now:

- History kept after the host is gone: 0% of messages (no copy exists elsewhere).
- Gateway acknowledgements within 300 ms (record 0001's serving signal): measured per server; across servers, unknown.
- Call packet loss for callers far from the host: unknown (design 0001 plans exporting LiveKit's per-participant loss; it is not configured in deploy/ yet).

Non-goals:

- Multi-master writes, or any merge of concurrent writes beyond the existing fork rules.
- Moving a live call between servers, or one call spanning several LiveKit servers.
- A central directory of servers, or any service ComVOIP's authors run.
- Anonymity from the servers a user chooses to use (metadata stays visible to the servers serving a space, as record 0001 accepts).
- Speaking MIMI's wire format while it is a draft.

## Requirements and acceptance criteria

The behaviours in R1 to R6 come from the owner's messages of 2026-12-12; their figures (20 minutes, 30% and 40 ms, one invite, within a minute) are proposed by this plan. R7 to R9 are proposed by this plan.

- **R1. Bob keeps what he saw.** A device shows every message it has received with no server reachable.
  - Bob reads a DM, goes offline, and Alice's server is deleted: Bob's app still shows the whole conversation, marked "read-only: its server is gone".
  - Edge: a message edited or deleted after Bob's device last synced shows as Bob last saw it, not as gone.
- **R2. A space outlives its hub.** With a replica, a space's full history and membership survive its hub's deletion, and members can send again within 20 minutes.
  - Alice's server, hub of the Alice–Bob DM, is stopped for good: within 20 minutes Bob's home becomes hub, Bob sends, and Alice, once moved to a new home, reads the whole history.
  - Edge: Alice's server was only cut off and returns. The messages it accepted meanwhile reach Bob exactly once.
- **R3. A space can move.** A member entitled to it moves a space's hub to another candidate server in one action, keeping history, membership and calls.
  - Bob taps "Move this conversation to bob.example": the next message goes through bob.example, and history before the move loads from it.
- **R4. Placement chooses by performance.** The app moves a space's hub to the best-scoring candidate by members' measured round trips and servers' load cards, with the margins in record 0005 item 5.
  - Members all near server B, hub on A 150 ms away: after 24 hours of B scoring better by over 30% and 40 ms, the hub moves to B, and not again that week.
  - Edge: B's load card says it is full. B is skipped, whatever its round trips.
- **R5. Calls run near the callers.** A call uses the LiveKit server, among those its space may use, that minimises the worst caller's round trip.
  - Two callers near B in a space hubbed on A: the call's media goes through B.
  - Edge: no candidate has LiveKit configured. The call says "Voice isn't available on this server right now. Text keeps working.", as today.
- **R6. Servers form networks.** A self-hoster joins a network by pasting one invite; a space's admins turn on "keep copies on my network" with one switch.
  - Two servers list each other. A community on one turns the switch on, and the other holds a replica within a minute.
- **R7 (proposed). One connection per device for replicated spaces.** A device whose home replicates a space sends and receives that space's traffic through its home.
- **R8 (proposed). No server learns more than ciphertext and the metadata named in record 0005.** Replicas and peers cannot forge, alter or add.
  - A replica changes one byte of a stored message: the reader's app shows "A message could not be verified".
- **R9 (proposed). A space can refuse copies on homes.** An admin can turn off replicas on members' homes, and the app then says that history depends on the hub alone.

Quality targets:

- Replication lag: under 5 seconds at 100,000 messages a day per space (record 0005 assumption 1).
- Relay through a home adds under 30 ms at the 95th percentile to send acknowledgement, between servers 20 ms apart.
- A hub move of a 1,000-member space with a year of history (about 36 million messages, about 20 GB ciphertext at 0.5 KB each) completes in under 2 hours between servers with 50 Mbit/s spare; the space stays usable on the old hub until the switch.
- Hub egress for a new replica: at most one copy of recent history (the last 30 days); older history comes from other replicas or on demand.
- Peer request limits: a server accepts at most 50 requests a second from one peer by default, and serves no space to a peer the log does not name.

## Options and decision

The drivers, the four options and the evidence are in record 0005. In brief:

| Driver | 1. Client-only, sturdier | 2. Hub and replicas | 3. Multi-master | 4. Operator clusters |
|---|---|---|---|---|
| Survives a server's loss | partly: only what devices held | yes | yes | no: same operator |
| Fast where people are | calls yes, text on move only | yes | yes | within one operator |
| Security unchanged | yes | yes, more metadata spread | no: state resolution flaws | yes |
| Easy | yes | yes | yes | no: operators run databases together |
| Small, scales | smallest | one new protocol | largest | no new protocol |
| Rough size | ~3,000 lines | ~10,000 lines | well beyond option 2 | configuration |

Recommended (awaiting the owner's choice): option 2, in stages. S1 and S2 are option 1's parts and worth shipping alone; stopping there is a sturdier option 1. S3 starts the server-to-server protocol and is the point of no return.

## Design

### Context

```mermaid
flowchart LR
  subgraph A["alice.example (Alice's home)"]
    HA["comvoipd: replica"]
  end
  subgraph B["bob.example (Bob's home, hub of the DM)"]
    HB["comvoipd: hub"] --> LB["LiveKit"]
  end
  subgraph C["community.example (both are members)"]
    HC["comvoipd: candidate"] --> LC["LiveKit"]
  end
  AliceDev["Alice's devices"] -- "one WebSocket" --> HA
  BobDev["Bob's devices"] -- "one WebSocket" --> HB
  HA -- "signed pull + relay" --> HB
  AliceDev -. "RTT probe, load card" .-> HC
  AliceDev -- "call media (chosen per call)" --> LB
```

A space's hub does what a host does today. Replicas pull from the hub or from each other and relay their users. Every server can be a hub for some spaces and a replica for others.

### Contracts

All new messages join `comvoip.v1` as added fields and messages; nothing is renumbered.

1. **Server card** `GET /.well-known/comvoip/server` → `ServerCard { domain, server_key, version, networks: [network_id], accepts: {hosting, replicas, calls}, signature }`. Public, cacheable 1 hour. The key changes only by a card signed by the old key (rotation), or by the operator's reset, which peers show as a warning.
2. **Load card** `GET /.well-known/comvoip/load` → `LoadCard { cpu_spare_pct, connections, connections_max, egress_spare_mbps, livekit: {rooms, participants, participants_max}, at, signature }`. Updated each minute, cacheable 60 s. A card older than 5 minutes counts as "full".
3. **Probe** `GET /v1/probe` → 204, no body, no logging of the caller beyond rate limits. Clients time 5 probes over a warm connection and keep the median.
4. **Signed peer request.** Header `ComVOIP-Peer: domain, time, signature(method ‖ path ‖ sha256(body) ‖ time)`. Refused with `PEER_UNKNOWN` (no card), `PEER_CLOCK` (over 5 minutes off), `PEER_NOT_NAMED` (the log names the peer in no role for this space), `RATE_LIMITED`.
5. **Replication** (peer to hub, or to another replica the log names; the hub also serves the list of message ids per range so a replica checks completeness): `GET /v1/peer/spaces/{space}/log?after={seq}`, `.../events?after={cursor}`, `.../messages?after={id}&limit≤1000`, `.../blobs/{id}`. Responses are the stored signed or encrypted bytes, unchanged. Idempotent; a repeat returns the same bytes.
6. **Relay** (replica to hub): `POST /v1/peer/spaces/{space}/submit` carrying the device's request (`SendMessage`, `Commit`, log entry, `JoinVoice`, history read, acknowledgement) signed by the device key over the hub's domain, the space, the request, the time and a nonce; the hub refuses a time more than 5 minutes off and a nonce it has seen in that window. The hub checks that signature and the device as if it had connected directly, and refuses `RELAY_UNSIGNED` without it; the reply goes back the same way. `send_id` makes repeats store once.
7. **New log entries** (record 0003's log, signed by members): `HubMove { space, to_domain, reason: placement|failover|manual, base_seq, reachability: [signed report] }` (followed only if the signer is entitled both at `base_seq` and at the client's own latest accepted entry; void if either branch of a split denied its signer the move permission; a failover without reports from most members counts against the weekly limit), `ReplicaSet { add: [domain], remove: [domain], homes: on|off }`, `PlacementPolicy { auto: on|off }` (communities only; conversations are always auto).
8. **Inside the MLS group** (application messages, invisible to servers): `Measurements { at, rtt_ms: {domain: ms}, activity_weight }`, each member device at most hourly while active.
9. **Call ticket** (hub to device, device to the chosen call server): `JoinVoice { channel, via: domain }` at the hub → `CallTicket { space, call_group, identity, device, via, expires (2 min), signature by hub server key }`; the device presents it at `via`'s `POST /v1/calls/ticket` → `VoiceToken` as today. `via` issues a token only to a request signed by the ticket's device key (checked against the identity's device certificate) over the ticket, the time and a nonce, and only when the ticket's identity is one of its own home accounts or members, or (from S4 and S8) when the ticket's signer is the hub that `via`'s replay of the space's log names, or shares a network with `via`. Refused with `TICKET_EXPIRED`, `TICKET_FORGED`, `TICKET_NOT_SERVED`, `CALLS_FULL` (the app then tries the next candidate). Media keys still come only from the call's MLS group.
10. **Network invite**: `comvoip-network:{network_id}#{list_url}`; the list is a signed `Network { id, servers: [domain], version }`, and a server is in the network only while its own card names `network_id` and the list names it.

Errors a person meets: "This conversation moved to bob.example." (informational), "This conversation moved less than a week ago. It can move again in 3 days.", "Its server is gone. You can read it, and it will move to another server when someone in it is online." , "Copies of this server's history are kept on: …" (admin screen).

### Stored data

| Table | Key | Main fields | Writer and invariant | Growth | Removal |
|---|---|---|---|---|---|
| `peers` | domain | server_key, card version, last_seen | `peer`: key changes only by a signed rotation | one per server met | 90 days unseen |
| `space_roles` | (space, domain) | role (hub, replica, member_home), from log seq | derived only from log replay (`community`) | few per space | with the space |
| `replication_cursors` | (space, stream) | last seq or id pulled | increases only (`peer`) | 4 per replicated space | with the space |
| device: `history` (IndexedDB `comvoip-history`) | (space, log root, channel, message id) | the message as it opened (text, sender, times, files' keys), sealed with AES-GCM under the device's storage key; the server's time, in the clear, for dropping the oldest | device only, encrypted at rest | ~0.5 KB per message | on leaving the space, removing it from the list once replaced or gone, removing the device, or the device's storage limit (oldest first by server time, default 2 GB) |

Replicated spaces reuse the existing tables (`governance_log`, `groups`, `group_events`, `messages`, `blobs`) with the space's id, which record 0004 already put in their keys.

### Dependencies

| Call | Timeout | Retries | What users get when it fails |
|---|---|---|---|
| Peer replication pull | 10 s | backoff to 5 min | history on the replica lags; reads fall through to the hub |
| Relay to hub | 5 s | the device's own retry | "Sending…" until the hub answers; after 15 minutes of failure the failover rule runs |
| Load card / probe | 3 s | none (next round) | candidate skipped this round |

Serving signals: replication lag per space (target: 95% under 5 s), relay added latency (95% under 30 ms), hub moves per space per week (alert above 1 outside failover).

## Risks and threat model

### Failures without an attacker

| Failure | Trigger | What users get | Contained by | Signal |
|---|---|---|---|---|
| Hub partitioned, not dead | network split | brief "resending" on the losing side; forked groups replaced | log branch with the move wins; send ids; group replacement | fork count |
| Placement flapping | round trips near the margin | none | 24-hour margin, one move a week | moves per week |
| Large move | big community moves to a non-replica | old hub serves until copy completes, then switch | copy before `HubMove`; move refused while a copy is under way | copy progress |
| Replica falls behind | slow peer | older history slower to load | reads fall through to the hub | replication lag |
| All candidates full | load cards full | hub stays put; call uses hub's LiveKit | placement keeps the current hub | candidates skipped |
| Device storage full | long history | oldest local messages dropped from the device only | server copies remain | — |

### Threats (STRIDE at the new boundaries)

New boundaries: server ↔ peer server; client ↔ candidate server (probe, load card); member ↔ member for placement (measurements, hub moves).

- **Spoofing.** A server claiming to be another: refused, requests are signed with the key in its card, fetched from its own domain under record 0002's fetch rules. A server making itself hub: refused, clients follow only `HubMove` entries signed by an entitled member. A peer reading a space it has no role in: `PEER_NOT_NAMED`.
- **Tampering.** A replica altering stored data: every message is AEAD under an epoch key and signed by its sender; commits are MLS-authenticated; log entries are signed and hash-linked. Clients reject each.
- **Repudiation.** Hub moves and replica changes are signed log entries with an author, so admins see who moved what.
- **Information disclosure.** Replicas and member homes see the space's signed log in full (name, channels, roles, nicknames, membership) and message timing and sizes. Load cards are public by design and carry only aggregates. Measurements travel inside the MLS group, so no server learns which servers a member can reach. A failover's reachability reports, which are in the log, show replicas which members could not reach the hub at that time. A server advertising false spare capacity to attract hosting gains only metadata, and only for spaces whose members already use it: candidates are limited to member homes, the space's replicas and its networks.
- **Denial of service.** A peer flooding requests: per-peer rate limits, and work only for spaces naming it. A member forcing moves: one move a week; a failover is exempt only with signed reachability reports from most members. A removed member backdating a move: refused, since the signer must be entitled at the follower's latest entry; after a split, a member whose access either branch narrowed keeps the narrower access until that entry is re-signed onto the winning branch. A server running calls on a stranger's LiveKit: refused with `TICKET_NOT_SERVED`, and a ticket is honoured only with its device's own signature. A home relaying requests its user never made: refused, every relayed request carries the device's own signature. A hostile hub withholding: a member moves the hub away, which today is impossible.
- **Elevation of privilege.** The permission to move a hub or set replicas is a new permission bit, checked by the server and by every client's log replay, like every other permission.

### Personal data

| Data | Purpose | Who reads it | Kept | Erasure |
|---|---|---|---|---|
| Space membership and timing at replicas | redundancy | each replica's operator | while the replica holds the space | `ReplicaSet remove` deletes there; peers must honour it, which the protocol can't force, so the admin screen says so |
| Probe source IP | rate limit | candidate server's operator | memory only | — |
| Measurements | placement | space members only (encrypted) | 7 days on devices | expiry |
| Local history | R1 | the device's user | until leaving the space, removing it from the list once replaced or gone, removing the device, or the storage limit | leaving, removing it from the list, removing the device, or clearing app data |

### Delivery risks

- The 20 GB move figure is an estimate from the design's load, not a measurement; S4's test measures a scaled-down copy.
- Server-to-server code is a new attack surface: S4 and S5 each get a threat-focused review before merging.

## Test strategy

- Fork and failover (R2's edge): a three-server integration test with a cuttable link, as the move-home tests already do with `cuttable`, including a kick on the losing side, a kicked member's backdated move, a permission revoked on the losing side, and a demoted admin's move; S6.
- Tampering by a replica (R8): server integration test with a replica double that alters bytes; client unit tests already reject bad signatures, so only the path through a replica is new; S5.
- `PEER_NOT_NAMED` and signature checks: server unit tests on the peer module; S4.
- Placement margins (R4): pure function tests over simulated round trips and load cards in the Rust core, with a clock; S7.
- Per-call server choice (R5): browser test with two servers; S1.
- Local history (R1): browser test that stops the host and reloads; S2.
- Left untested: real-world latency prediction (assumption 3), checked from production signals after S7.
- Must pass before release: all of the above, plus the existing suites.

## Rollout and way back

Each stage ships behind its own server setting and app flag, default off until its tests pass, then on. S1 and S2 change no stored server data and roll back by turning the flag off. From S3, hub moves and replica entries enter signed logs: rolling back means clients ignore them and freeze each space on its current hub, a forward change. The point of no return is the first release in which S3 is on by default.

## Steps

S1. feat: choose each call's LiveKit server by callers' round trips; the hub signs a short-lived call ticket (space, call, identity) that the chosen server checks against the hub's server card before issuing a LiveKit token — delivers R5 and the server card — proven by a two-server browser test, a forged-ticket test, a stranger's-ticket test, and a test where a server presents a ticket it signed for one of `via`'s users without that device's signature — after none — ~800 lines — way back: flag off; calls return to the hub's LiveKit
S2. feat(web): keep received messages on the device, encrypted at rest — delivers R1 — proven by a browser test that deletes the host and reloads — after none — ~700 lines — way back: flag off; local copies deleted — worth shipping alone
S3. feat: move a space to another server by a signed hub-move entry, history copied server to server — delivers R3 and the server-key, peer-request and replication-pull parts of R8 — proven by a two-server integration test and a forged-move test — after S2 — ~2,500 lines — way back: none once released; see Rollout
S4. feat(server): replicas on members' homes, pulled continuously from the hub or the nearest replica — delivers R2 (without failover), R9 — proven by integration tests for lag, `PEER_NOT_NAMED`, and history served after the hub stops — after S3 — ~2,000 lines — way back: `ReplicaSet homes: off`
S5. feat: relay a device's space traffic through its home — delivers R7, R8 — proven by integration tests for relay and replica tampering — after S4 — ~1,500 lines — way back: clients connect to the hub directly again
S6. feat: fail over to a replica when the hub is out of reach — delivers R2 — proven by the three-server partition test — after S5 — ~1,200 lines — way back: failover setting off; manual moves remain
S7. feat: place hubs by measured round trips and load cards — delivers R4, conversations on shared servers — proven by core placement tests and a two-server test — after S3 — ~1,500 lines — way back: `PlacementPolicy auto: off`
S8. feat: server networks and "keep copies on my network" — delivers R6 — proven by a two-server integration test — after S4 — ~1,000 lines — way back: leave the network; replicas removed by `ReplicaSet`

S1 as built (2026-12-13):

- Only conversations choose; a community's calls stay on its server's LiveKit. The device that starts a call times 5 probes to the conversation's host and to each member's home that serves every member (their home, or a community there they all belong to, as the device's copy of its log says), and picks a home only when its median is more than 10 ms faster. `Measurements` (contract 8) are not built: each caller's own probes decide.
- The first device to join names the call's server at the hub; later joiners get that server's ticket whatever they ask for. The hub takes only the home of one of the conversation's members, as its log gives their addresses, and names itself for anything else and for every community call; a device leaves a call whose ticket names a server that is neither the hub nor such a home. The naming device may name another while no one is in and no other device has been given the call's ticket, so its app tries the host's LiveKit when the chosen server refuses the ticket. Presenting tickets and probing are rate-limited per client network, and a server whose card couldn't be read isn't asked again for a minute.
- The hub can't read a room on another server's LiveKit, so the roster of a call held elsewhere comes from its devices: each reports itself every minute and is dropped after 150 seconds without a report, or at once when the log no longer admits it. The hub cannot remove anyone from the other server's room; the call's MLS group, which the hub commits as before, still decides who hears it.
- The ticket carries the issuing hub, `via`, space, channel, identity, device, the sources the device may publish, and an expiry of 2 minutes; the presentation adds the time and a 16-byte nonce, kept 10 minutes. `CALLS_FULL` is not built.
- Server keys are kept in the database, generated on first start; a card read at `via` is cached an hour and read again on a signature that fails, if older than 5 minutes. Cards are fetched over HTTPS from public addresses only, with no redirects.
- The server setting is `COMVOIP_FEDERATED_CALLS` (on), and the app flag `VITE_COMVOIP_CALL_CHOICE` (on unless `0`).

S3 as built (2026-12-13):

- Only conversations move. The shared core refuses a `HubMove` in a community, so the "move server" permission is not built: a community's server is also its address, and moving one needs its own design. In a conversation any member may sign a move; the core takes it only from a member, built on the entry just before it (`base_sequence`), naming a domain and a space other than 0, with reason `MANUAL` and no reachability proofs (failover, S6). A server, a removed member, or a member naming an older head can't move a conversation, so no client follows such an entry.
- Candidates are the homes of the conversation's members, as their addresses in its log give them; the new server takes a copy only for a member of the conversation, when one of its members has an account there (an identity document naming the server is only its holder's claim). The copy is that account's: one at a time, counted against its 500 conversations, and bounded. Its log, commits, messages and files together may take at most a tenth of the media cap (`COMVOIP_MEDIA_MAX_GB`), with at most 1,000,000 messages and 100,000 entries, or twice that once the move names the new server, so writes made while the copy waited still land; it must be complete within 6 hours unless its move already names the new server. A copy past these bounds is dropped, and asking again within the hour is told why. Hosting for members who aren't at home there (a server all participants are members of) is not built; it comes with placement (S7). The card's `accepts` is unchanged: the target's answer to `MoveSpace` is what says whether it takes the conversation.
- Peer requests (contract 4) are signed over the receiving server's domain too, so a request signed for one server is refused by another. There is no `peers` table: keys come from cards, as in S1. Each peer is limited to 50 requests a second (burst 100) after a per-network limit; a server answers only about spaces whose log names the asker as a member's home (`PEER_NOT_NAMED` otherwise, and for spaces it doesn't have), and the copy-ready check only to the server the copy comes from.
- Replication pull (contract 5): the log (500 entries a page, with the head and attestations), groups and segments, commits per group by epoch (`?group=&after=`, not an opaque cursor), messages by id with the files they carry (each page the complete list of its id range when read), the list of message ids by range (`.../message-ids?after=`, 10,000 a page), and files whole. Bytes are served as stored. Messages keep their ids on the new server, so the messages table is keyed by space and id (migrations 0018–0019, the index built concurrently first), and the new server's id sequence is moved past the copied ids when the move lands.
- The move: the new server copies under an id of its own (the old id when free) without serving it (`spaces.landed`, migration 0020); its copier holds the work by a 90-second lease, and every process resumes, at start and every 90 seconds, copies whose copier stopped; 4 copies run at once per process. Once complete the member's app signs the move at the old hub, which takes it only when the new server answers that its copy holds every entry before the move, and only 7 days or more after the conversation's last move, as the old hub stored that one (it tells the member when it can move again; a failover, S6, is to be exempt only with signed reachability reports from most members); the old hub then refuses every write (`SPACE_MOVED`) and keeps serving the log, so a device that was away follows the move from it. The copier sees the move in the log within 2 seconds, waits 2 more for writes let past their checks just before, takes the rest, checks the copy against the old hub's list of message ids and fetches any message it lacks (ids come from one sequence, but writes on several processes commit in any order), and serves the space; opening it before then answers `SPACE_MOVING`. A copy no move follows within 10 minutes is given up, but dropped only when no move can name it: the new server notes each answer that the copy is complete (`ready_at`) and withdraws it first; a copy answered for is dropped only if the old hub's log, read again 2 minutes after the last answer, doesn't name it. One it names lands, and one whose log can't be read is kept, tried again hourly, and dropped once a week has passed since its last answer, by when the old hub has deleted what it stored besides the log; until it lands or is dropped, a kept copy is still its account's one copy, so an account can't park copies against the media cap one after another. The old hub deletes what it stored besides the log a week after the move. A conversation can move back to a server it left: that server copies it under a new id beside the copy that moved away, whose entries' hashes it may share (an entry's hash is unique only within its space, migration 0021), and whose files pass to the new copy when the founding entry is the same.
- Not copied: key packages (devices publish new ones at the new hub), call state, ban network prefixes and presence (both derived from the old hub's connections). There is no `space_roles` or `replication_cursors` table: roles come from the replayed log, and the copy's position from what it stored.
- Clients follow only the hub their own replay names: an engine whose log names another hub takes nothing but log entries from the old one and raises `Moved`; the app re-opens the conversation at the new hub under the same key, and keeps where it moved on the device. A device new to the conversation finds it through the server its shared list names, whose log sends it on.
- The server setting is `COMVOIP_HUB_MOVES` (on), and the app flag `VITE_COMVOIP_HUB_MOVES` (on unless `0`), which hides the "Move it…" action; moves made by others are followed either way.

S4 as built (2026-12-13):

- Only conversations keep replicas. The shared core refuses `ReplicaSet` in a community: a community's server is also its address and holds its own members, so copies of one come with the design for moving one (open question 6). In a conversation any member may sign `ReplicaSet` (open question 2's answer); its `add` and `remove` are refused until server networks (S8) give them a meaning, so it turns copies on members' homes on or off (`homes`), on by default (open question 1's answer), which is R9.
- A member's app asks its home to keep one (`KeepReplica` on space 0) for each conversation hosted elsewhere whose log keeps copies on homes, again every 10 minutes. The home copies it as S3 copies for a move (same rules: only for a member, only where a member has an account there, the same bounds), and keeps it in `spaces` with `replica` set and never landed (migration 0022), counted apart from move copies against the account's 500. A new replica takes everything from the hub, as a move's copy does, not from the nearest other replica as record 0005 item 3 says: the hub's list of message ids carries no digest of each message and file, so another member's home could pass on an altered copy that the new replica, and a move landing it, would keep as the hub's.
- Each process follows the replicas whose lease lapsed (as S3 copies, so one process follows each): each second it asks each hub how far its spaces got (`GET /v1/peer/heads?spaces=`, up to 100 a request: log head, newest message id, groups' epochs) and pulls only what moved, from the hub, 16 replicas at once; every hour it pulls everything again, and messages older than 10 seconds are checked against the hub's list of ids, so one committed out of order is fetched. In the lag test (20 messages a second for 10 seconds) the slowest message reached the replica in about a second; the target is 5. Attestations are refreshed only when the log moves. A hub that refuses or doesn't answer is asked again after 2, 4, … seconds, up to 5 minutes, and the replica is kept and served meanwhile.
- A complete replica is served read-only to members (writes are refused `SPACE_MOVED`), also after its hub stops, and answers peers only as S3 does (`PEER_NOT_NAMED` to a server its log doesn't name as a member's home). A hub answers `log?after=n` from a server its log named as a member's home at entry n, and names no longer, with the entries through the one that stopped naming it (a member's leaving, removal, or moving home), so that server's replica replays it and is deleted. It follows a move to another hub; a move to its own server lands it without copying again. It is deleted once its log turns copies off, no member is at home on its server (its log names none there, or none has an account there), or the server stops keeping replicas; its files go with the next hourly media sweep.
- Clients: the engine reads a replica (`read_at`) with the log and groups it already holds, so everything a replica serves is checked as the hub's is (a replica's altered message is never shown); it sends nothing there, a text or a change fails at once, and it asks for history again to fill what the device missed. The app reads a conversation from its home's replica once the hub has been unreachable for 5 seconds, says which server can't be reached and that nothing can be sent, and returns to the hub when it signs in again. The conversation's server region says whether members' homes keep copies and lets any member turn them off; off, it says the history depends on the hub alone. S2's device copy is unchanged.
- Hosting conversations for members not at home on a server came with S7 (below). Failover is S6.
- The server setting is `COMVOIP_REPLICAS` (on); a server with it off refuses `KeepReplica` and deletes its replicas. There is no app flag: the app asks, and reads only what its home keeps.

S5 as built (2026-12-13):

- Only conversations are relayed, and only through a member's own home, for a conversation it keeps a complete replica of (S4): a device reaches its communities' servers as before. Contract 6 is built as two peer requests, each signed by the home as in contract 4 and carrying `PeerRelay { request, identity_document }`: `POST /v1/peer/spaces/{space}/submit` for one request, answered with the hub's reply frame, and `POST .../listen` for the device's `OpenSpace`, answered with a stream of the frames the device's own connection would get (its Ready first, then the conversation's events for that device), each after a 4-byte length, with an empty frame every 20 seconds; the home takes a stream silent for 60 seconds as gone. A WebSocket between servers would make `tokio-tungstenite` a server dependency (today only the tests'), so it isn't built.
- The request is a `HubRequest { hub, space, frame, time, nonce, device_key }`, signed by the device key (purpose `comvoip.v1 hub-request`). The hub refuses more than 500 requests a second from the home's network, a body over the largest commit (`TOO_LARGE`; bodies over 1 MiB also need one of the process's places for assembling commits), the home's own peer signature (contract 4), a request the device didn't sign or signed for another hub or space (`RELAY_UNSIGNED`, new error code 27), a time more than 5 minutes off (`CLOCK`), more than 20 requests a second from the device (burst 60), a conversation it doesn't host or whose log doesn't name the relaying server as that member's home (`PEER_NOT_NAMED`), a device the member's newest identity document doesn't list (`DEVICE_REVOKED`; a newer document carried with the request is taken as on sign-in), and a nonce it has seen (`RELAY_UNSIGNED`; each nonce is kept in `relay_nonces`, migration 0024, until 5 minutes and a second past its request's time). It then answers as on a connection: only requests a member's device makes in an open conversation are relayed (no sign-in, joins, community or account requests), with the same checks and large-reply allowance; bans by network see the home's address. While a stream lasts, the device counts as connected at the hub, for presence and for its events. A process holds one stream per device and conversation, a newer one ending the older, and at most 10,000 for one relaying server (ten connections' worth of the home's 1,000 conversations each; past it `RATE_LIMITED`, and those devices reach the hub directly); the hub ends a stream after 24 hours, as the home does.
- The home relays on a device's own connection (`ToHub` on the replica's space; a large commit comes in parts as on a connection), only for its home accounts, only in conversations whose replica's log names that account a member (`NOT_FOUND` otherwise, as for a replica it doesn't keep), and only that device's own requests, which it can't alter without breaking their signatures. One request per conversation is in flight at a time, in the order the device sent them; frames of the stream that arrive meanwhile wait for its reply, so the device sees the order its own connection would give (a text's reply before its event, which the sending device can't open). Up to 64 requests wait per conversation (then `RATE_LIMITED`), and a connection relays at most 1,000 conversations. The hub has 5 seconds to answer a request or open the stream (more for a large one, at the slowest link the server allows for); otherwise, or when the stream ends, the device gets `RelayEnded` and what was in flight is lost, as on a dropped connection.
- Reads go to the hub too, not to the replica: the replica lags by up to seconds and holds no key packages, calls or presence. Files are uploaded to and downloaded from the hub directly, and calls go to their call server directly, so a device still reaches a hub for those.
- Clients: the engine relays with `relay_through(home, replica)`; every frame the home passes on is checked as if from the hub, so a text or entry the home alters is shown and taken by no one (R8's tampering test for relays; S4's covers replicas). The app relays each conversation whose replica at the home is ready, unless the device keeps a connection to the hub for one of its communities anyway. When the relay ends, or the home has been unreachable for 5 seconds, it reaches the hub directly and doesn't relay that conversation again for 10 minutes; a hub it can't reach then is read from the replica as in S4.
- Not measured: the 30 ms added at the 95th percentile (quality targets); the tests run all servers on one machine.
- The server setting is `COMVOIP_RELAY` (on); a home with `COMVOIP_REPLICAS` off relays nothing. The app flag is `VITE_COMVOIP_RELAY` (on unless `0`). Either off, devices connect to each hub directly, as the way back says; nothing is stored but the nonces.

S7 as built (2026-12-13):

- Only conversations are placed; communities can't move yet (open question 6), so the `PlacementPolicy` entry is not built: a conversation is always placed, and a person can still move one by hand. It comes with the design that lets communities move.
- `Measurements` (contract 8) travel as control messages in the conversation's first text channel, so servers store and relay them sealed like any message. A device shares its round trip (the median of 5 probes, after reading the server card) to the hub and to each candidate at most once an hour while the app is open and the conversation has had a message in the last week; its weight is the hours it measured in the 7 days before. Each device keeps every member device's measurements of the last 7 days in the engine's saved state, at most one per device per hour, at most 32 servers each, and none dated more than 5 minutes ahead of the hub's clock (which would keep it the latest); a device that was away takes them from the history it reads.
- Placement is the core's `placement` module, pure with the time passed in: a server's score is the activity-weighted 75th percentile over the devices' latest measurements at or before a time; a candidate contends once it has scored at least 30% and 40 ms below the hub, over the same devices, at each of the 25 hourly points of the last 24 hours, and the last move (its entry's time) is a week old or more. The hub moves to the contender scoring lowest now whose load card has room; a server a placement move to failed (refused, or not done in time) is passed over the same way until this device next shares its round trips, an hour on. The device that signs is, among those that measured in the last 2 hours ordered by key, the one the hour picks; the move goes through S3's path (copy, then a signed `HubMove`, reason `PLACEMENT`, which the core now takes beside `MANUAL`). Devices that disagree for a moment race at worst to one move: the log takes one entry on a head, and the old hub refuses a second within the week.
- The load card (contract 2) is `GET /.well-known/comvoip/load`: a `LoadCard { domain, at, cpu_spare_pct }` signed with the server key, measured a second after start and then each minute from the process's own CPU time (user and system time in `/proc/self/stat`, summed over its threads) over wall time and available CPUs, cacheable 60 s. A server that can't tell its CPU time, or hasn't measured yet, says none is spare. A card is full below 10% spare, and stale more than 5 minutes from the device's clock either way; a full, stale, unreadable or missing card passes the candidate over. Connections, egress and LiveKit capacity aren't in it: nothing measures them yet (no connection limit is configured), and calls don't refuse as full (`CALLS_FULL` is not built).
- Conversations on shared servers: a server hosts a conversation for members who aren't at home there only with `COMVOIP_HOST_FOR_MEMBERS=true` (off by default, open question 3), and only when every member belongs to its community, both when the copy is asked for and when the hub asks whether it is complete; its card says so (`accepts.members`). The app signs a `CopyGrant { hub, space, to, expires, member }` with its identity key in every `MoveSpace` (for 7 days; a server takes at most 8). The new server reads the conversation at the hub with it (`ComVOIP-Grant` header) and hands it back in `PeerMoveReady`; the hub serves a server that is no member's home, and takes a move to it, only by an unexpired grant naming it, signed by a current member. The copy is the asker's to account for, under S3's bounds: one at a time, within the 500 conversations an identity may hold there, and the same size limits. Placement offers such a server only when this device's copy of its community's log lists every member and its card accepts members; the manual "Move it…" still offers members' homes only. The hub learns which servers members granted copies to; the threat model's limit on candidates now reads: member homes, the space's replicas and networks, and servers all members belong to that a member chose.
- R5 is unchanged: a call's first device still chooses by its own probes (S1). Shared measurements are up to 2 hours old and the callers who will join are unknown when the call starts, so minimising the worst caller's round trip from them is left for a later step.
- The app flag is `VITE_COMVOIP_PLACEMENT` (on unless `0`): off, the app neither shares round trips nor moves a conversation, and follows moves others make. The server needs no setting beyond S3's `COMVOIP_HUB_MOVES` and the new `COMVOIP_HOST_FOR_MEMBERS`.

S8 as built (2026-12-13):

- Only conversations keep copies on a network. Communities keep no replicas and can't move yet (open question 6), so "a space's admins" reads as any member of a conversation, as for its other `ReplicaSet` changes; R6's acceptance example reads: a conversation on one server turns the switch on, and the other holds a replica within a minute.
- `ReplicaSet`'s `add` and `remove` are taken in the shared core: domains, canonical as `Host` parses them, each added only while not named and each removed only while named, at most 16 named at once (`MAX_REPLICA_SERVERS`), with `homes` still required; an entry must change something. The state keeps them as `replica_servers`. A hub serves a server named, and that server keeps a copy, only while it shares a network with the hub, so naming a stranger gives it nothing, before or after its removal; a server stays named after the member who named it leaves, until a member removes it.
- A network (contract 10) is kept by one server: its operator lists the others in `COMVOIP_NETWORK_SERVERS`, and its id is that server's own key (base64url), so the list (`Network { id, servers, version }`, `version` the time it was signed) is signed with the server key under its own purpose (`comvoip.v1 network-list`) when the servers listed change, and stored in `network_lists`, so every process and restart serves the same version. `comvoipd network-invite` prints the invite, `comvoip-network:{id}#{keeper domain}`; another operator pastes it into `COMVOIP_NETWORK` (one network per server; keeping and joining are exclusive). A joined server reads the list from the keeper's `/.well-known/comvoip/network` at start and every 10 minutes (each round while it can't), keeps the newest the id's key signed in `network_lists` (migration 0025), so a restart while the keeper is down keeps the network, and serves it there too; an older version naming the same servers changes nothing. Its card names the id. Two servers are peers while the list each holds names both and the other's card names the id (cards cached an hour, as before). The invite names the keeper's domain rather than a list URL so the list is fetched under the existing rules for reading another server (HTTPS, public addresses, no redirects).
- Which server asks: a server keeps copies for "its network" meaning the hub's network. Each server in a network asks each peer every 30 seconds (`GET /v1/peer/replicas`, peer-signed, answered only to a peer, up to 1,000) for the conversations it hosts whose log names the asker; the hub answers from `space_replicas` (migration 0025), rewritten by each `ReplicaSet` entry it stores and emptied by a move away, filled when a copy lands. The asker copies each it doesn't hold from the hub, as a member's home does (S4's bounds), charged to the hub's server key in place of an account (500 per peer), and only while its log names it. A hub serves a server its log names among the servers keeping copies, while the two share a network, as it serves a member's home (contract 4's `PEER_NOT_NAMED` otherwise), and a server it stops naming that still shares its network gets the entries through the one that stopped naming it, so its copy replays the removal and is deleted.
- A copy is kept while either reason holds: for members at home here (S4), or for the network (the log names this server, and the hub is not known to have left the network; a hub whose card can't be read, perhaps down for good, keeps it). It is asked again whenever the log moves and hourly, so leaving a network deletes copies within about 70 minutes. A copy for the network refused for a lasting reason (a log past S4's bounds or not the conversation named, or a conversation grown past them) isn't copied again for a week; one whose log doesn't replay on this server's version, which a newer version may, is copied again after an hour; a member asking is refused for an hour.
- The app asks the hub's `GET /v1/network` (public, any origin, rate-limited per client network) for its peers, at most once a minute, and shows "Keep copies on {hub}'s network" under the conversation's server; it signs `ReplicaSet add` with those not named (up to 16 in all) and "Stop keeping copies on the network" removes every server named. A hostile hub could list an accomplice; it already holds everything the accomplice would get.
- Choices expensive to reverse, each with the strongest alternative: (1) The network's id is the keeper's server key, over a separate network key, because the server key already exists, is published on the keeper's card and needs no new secret to store or back up; it gives up moving the keeper's role to another server without a new id, which a later network key can add as a second id form. (2) The `ReplicaSet` entries name servers by domain in members' signed logs, over a single "network: on" flag the hub expands, because the log then says to every member which servers hold copies, and a server can never put itself in; it gives up following a network's membership changes without a member signing again. (3) Peers pull the list of what to copy from the hub, over the hub pushing a request when it stores the entry, because pulling recovers from restarts and outages by itself and picks up a server that joins later; it costs one small request per pair of peers every 30 seconds.
- Not built: call capacity for network peers (contract 9's network branch: a ticket from a hub that shares a network with `via`); apps reading a network copy while the hub is down (they read only their home's, S4) and network copies as move or failover targets, which come with S6; a peer list on `/v1/network` beyond what the hub's card reads confirm; the card's `accepts` is unchanged.
- The server settings are `COMVOIP_NETWORK_SERVERS` and `COMVOIP_NETWORK` (both unset by default: no network); copies for the network also need `COMVOIP_REPLICAS`. There is no app flag: the switch shows only where the hub has network peers.

Line counts are rough, judged against the current server (about 10,400 lines) and client engine (about 5,600). The whole is about as much code again as the server.

## Open questions

1. Should a member's home hold a replica by default (R9 off), or only when the member opts in? Recommended: on by default, because it is what makes Bob keep the history without asking anyone; communities that care more about metadata turn it off. Owner decides. Settled as recommended (2026-12-13), taken from the owner's go-ahead on option 2 ("Lets go with step 2 implementation ... build it out end to end"), pending his explicit word: on by default, and any member turns copies off for a conversation.
2. Who may move a conversation's hub? Recommended: any member, by the placement rule or manually, since a conversation has no admins and either member may need to rescue it. Owner decides. Settled as recommended (2026-12-13), taken from the owner's go-ahead on option 2 ("Lets go with step 2 implementation ... build it out end to end"), pending his explicit word: any member, manually (S3); by the placement rule with S7.
3. Should a server operator be able to refuse to host conversations for non-home members (item 8 of record 0005)? Recommended: allowed by default only for servers that turn it on, since hosting costs the operator bandwidth. Owner decides.
4. How large is a year of a busy community's history in practice? Settled by S3's test on a scaled copy; the move target above rests on it.
5. How does a call server name the LiveKit room for a ticket another server signed? Today rooms are named `{space}.{channel}` from the server's own numbering (crates/server/src/calls.rs). Recommended: name outside tickets' rooms by the signer's domain, space and call group, never by local numbers, and in the network branch honour only a signer acting as the space's hub, so a peer cannot join a local room. Settled in S1 as recommended: an outside ticket's room is `{signer domain}/{space}/{channel}` (a call's group is its channel's), a name the server's own `{space}.{channel}` rooms can never take, and its sweep and webhook leave such rooms alone.
6. How does a community move, given that its server is also its address? Settled by a design of its own before S7.
