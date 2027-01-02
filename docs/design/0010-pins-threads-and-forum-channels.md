# Pinned messages, threads and forum channels

> **Since 0.19.0 no conversation moves or is copied to another server** ([record 0024](../adr/0024-a-server-stands-alone.md)). What follows on that is how it was.

- Status: approved (2026-12-15, by the owner's delegation: "Go with your recommendation", with merge, release and deploy preapproved)
- Owner: Nick
- Approvers: Nick
- Decision record: docs/adr/0010-pins-threads-and-forum-channels.md (accepted)
- Changes: 2027-01-01 a post's title can be changed, pinned posts show first, a forum can be sorted by newest post, posts can be closed, marked solved and tagged, and threads take polls (design 0022); 2026-12-28 a thread is read a page at a time, to its first reply, and replies are counted by the device where it has the thread; 2026-12-28 a forum lists its posts by activity, a page at a time, to its first one; 2026-12-15 first draft; 2026-12-15 renumbered from 0003 (another branch took that number); the hash check is tested on the app's placement rules rather than in the browser, since a kept message can't be altered from a browser test.

## Problem

A community channel is one list of messages. Important messages scroll away, side conversations bury the main one, and a channel meant for separate topics (questions, ideas) has no structure. This hurts every community with more than a few active members.

Signals, with readings now: messages a member can keep pinned per channel (0), threads (none), forum channels (none).

Non-goals (forum tags came later, design 0022): private threads with their own member lists, archiving threads, a separate Pin Messages permission, and conversations (direct and group), which keep one list.

## Requirements and acceptance criteria

- R1 (request: "Pinned messages"). A member with Manage Messages pins and unpins messages of a channel; every reader sees the channel's pinned messages, up to 50.
  - Alice (moderator) pins Bob's message; Bob, on another device, opens the pin list and sees it, with sender and time.
  - A member without Manage Messages sees no pin action; a forged pin list they send is refused by the server and ignored by readers.
  - Edge: a pinned message older than the loaded page still shows in the pin list.
- R2 (request: "threads"). Anyone who may send in a channel starts a thread from a message and replies in it; the message shows how many replies its thread has.
  - Bob replies in a thread under Alice's message; Alice sees "1 reply" under her message and the reply when she opens the thread; the channel itself doesn't show the reply.
  - Edge: a reply that arrives while the thread is closed raises the count without showing in the channel.
- R3 (request: "forum channels"). A member with Manage Channels creates a forum channel; its top level is a list of posts with titles, each opening its thread.
  - Alice creates forum "ideas"; Bob posts "Dark mode" with a body; Alice sees the post in the list and replies in it.
  - Edge: a post without a title (from an app that predates forums) is listed under its text's first line.
  - The post last written in comes first. Every post can be reached, however many replies others have: the list goes on from what the device kept to what its server has.
  - Edge: posts from before a member could read the channel can't be opened; the list says so at its end.
- R4 (request: "all end-to-end encrypted"; ADR 0003). Titles, text and pin lists are sealed; the server cannot show a message under another root or as another pin (ADR 0010 D3).
  - A server double answering a root's id with another envelope of the channel: the reader shows no thread under it.
- R5 (ADR 0010 D5). Apps and servers released before this change keep working beside new ones.
  - A new app on a server without these fields shows threads (moved by readers from the channel listing) and pins (from messages it already loads).

Quality targets: a thread or pin list opens with one request (two when pinned messages fall outside the loaded page); history answers stay within the current 100-message page; the reply count adds one index lookup per listed message.

## Design

### Context

Thread replies, forum posts and pin lists are ordinary sealed messages of the channel's MLS group, so keyrings and history sharing carry them unchanged. The server keeps two clear indexes beside each message (its thread's root id, and whether it is a pin list) to filter history; readers place and trust messages only by what is sealed.

### Contracts

- `encryption.proto` `Text`: `title` (10), a forum post's title, 1 to 100 characters, set only on a forum channel's top-level messages. `thread` (11), the root's server id, 0 for none; `thread_hash` (12), the SHA-256 of the root's envelope bytes as stored, 32 bytes, set exactly when `thread` is.
- `Content.pins` (20): `PinList { repeated PinnedMessage messages = 1; }`, `PinnedMessage { uint64 id = 1; bytes hash = 2; }`, at most 50, newest pin first.
- `community.proto` `CreateChannel.forum` (50): a text channel shown as a forum. Ignored on voice channels; fixed at creation.
- `gateway.proto` `SendMessage`: `thread` (50), the root's id, 0 for the channel itself; `pins` (51), a pin list.
  - `thread` must name a message stored in the same space and channel that is neither control, a pin list nor itself in a thread, else `NOT_FOUND`.
  - `pins` needs Manage Messages in the channel, else `NOT_PERMITTED`.
  - `MALFORMED`: `thread` or `pins` in a conversation (a space whose log says it is one: a community that another server took over has a number other than 0 there), `control` with `thread` or `pins`, `pins` with `thread`, or `pins` with attachments. Thread replies may carry files.
- `StoredMessage`: `thread` (50), `pins` (51), `replies` (52, messages in the thread this message roots, history answers only), `last_reply_at` (53, the newest one's server time), `last_reply` (62, its id).
- `GetHistory`: `thread` (50) lists one thread (0, the default, the channel itself without pin lists, as before); `pins` (51) lists only pin lists, newest first, paged by `before`; `ids` (52, at most 50) returns those messages of the channel whatever their thread, ignoring the other filters; `control` (70, `ControlRows`) leaves out the rows that carry keys and show nothing, or lists those alone, in the channel or a thread, and `Messages.control_apart` (70) says that the answer went by it; `by_activity` (71) lists the messages outside threads by when each was last answered, or sent where it wasn't, `before` being the id to go on from, which `Messages.next` (71) gives (0 after the last). One such request looks through 2,000 messages at most, so a page may hold few posts, or none, and go on. Readers of the channel only, as before; `limit` as before.
- `peers.proto` `PeerMessage`: `thread` (50), `pins` (51), so moves and replicas keep the indexes. A server without them stores replies and pin lists as plain channel messages, which new apps still place by sealed content.

### Client rules

- The engine reports each opened message's sealed `thread` reference and `title`, the SHA-256 of its envelope, and each counting pin list's entries; the app places messages by these.
- A message is shown in the thread its sealed `thread` names, only under a root whose envelope hashes to `thread_hash`; a message listed under a root while its sealed text names another (or none) is not shown there.
- A message listed in the channel whose sealed text names a thread is moved to that thread (a server without the index lists replies in the channel).
- A pin list is any message whose sealed content is a `PinList`, wherever listed. It counts only when its sender holds Manage Messages in the channel by the log as replayed now. The newest counting list is the channel's pins; the app pages pin lists back (up to 5 pages) until one counts, one this device can't open yet is met, or none remain. Pin and Unpin are offered only once the channel's pins are known: a counting list was read, or the pages read hold none that counts and every list opened. A list this device can't open (sealed before its keys, awaiting a keyring) holds them back until it opens.
- A pinned entry shows only when the fetched message's envelope hashes to its `hash`.
- Pin lists are ordered by the server's id (the order the server stored them); the newest is the highest id.
- Messages kept on the device (`moose-history`) also keep their sealed `thread`, `thread_hash` and `title` and the SHA-256 of their envelope, which the engine's message event carries. A kept message is shown where its kept thread places it, and a kept root or pinned message is checked against its kept hash.
- A reply count is that of the replies this device has. The server counts the edits of replies and the reactions to them too, as it can't tell them apart: where it counted more than all of those that are here, the count says "3+ replies", or only that there are some where none is here.
- A forum is listed by posts, not by messages: first those the device kept, a page of 50 at a time, then its server's. The server is asked for the pages the list shows as well, once each time the device connects, as it knows of replies that never came here. At the end of the kept ones up to ten pages of the server's are read for one that brings a post; after that the list says that it found none it can open, and goes on when asked. A page without any post counts towards the ten wherever it is asked for: a long thread takes the server many. Pages that hold only known posts, reactions or edits don't count.
- A thread is read as a channel is: the newest replies first, then a page at a time, from the device and at the end of what that has from the server, to the first one. The window lets go of what lies far from the reader, and going to a reply loads those around it. For each thread and forum the worker keeps one record: the ranges of message numbers of which the server gave everything (a forum's by the newest message in each post), a range from 0 reaching the beginning. The newest range takes in what arrives while the device is connected and is closed when the connection ends. What is asked for next, every line that says that something may be missing, and that a list is whole follow from that record and the rows listed, and from nothing else. The thread's first message is always listed, with a line under it. What the server gives shows at once, whatever is still looked for on the device. Where replies may be missing the list says so at that place: older ones in the line under the first message, those between two others in a row between them, and newer ones, or any while the server has said nothing yet, in a line under the list, which gives way for it at its foot. Each says whether they are on their way, didn't come, with a way to ask again, or wait for the connection; a forum says the same under its posts. The row the reader is at stays where it is as others come, the first message as much as a reply: whoever went to the top stays there while older replies fill in below it. A request ends when the connection does and is made again with the next one, or after half a minute where the connection stands and no answer came.
- Beside the kept messages of a forum, and of a channel in which a thread was opened, stands an index of numbers and times, unsealed as the rest of what finds a message there: which post each reply, edit and reaction hangs on, and when each post was last written in; every other message has an entry too, so that their number can be compared with that of the messages. That happens once at each start, for as much of the channel as is in the index, when the forum or a thread of the channel is first read; the index is made anew where they differ. It holds no text, title or sender. It is made the first time a forum is opened, from the newest message back and a thousand at a time, and changes in the transaction that changes the messages. Posts found so far show while it is made. Where the disk has no room for it, it is made and kept in memory. At the limit of what may be stored indexes go before any message.
- In a forum channel a top-level message's title is its post title; one without a title is listed under its text's first line. A title elsewhere is ignored. A post's author changes the title by editing the post: every edit of a post names its title, changed or not (one that names none leaves the first), and is sent in the post's own thread, marked as a headline, which the server counts as no reply. A list asks for the headlines of the posts it shows once each time the device connects, so it names them rightly without opening any. The posts pinned in a forum show above its list, newest pin first, and not again in it. A forum may be listed by when its posts were sent instead of by activity: the device reads its kept posts by number and asks the server for its plain page of messages outside threads. The choice is kept on the device, for each forum.
- A post is closed or solved by a sealed state message in its thread, marked as a headline. Each says both; the newest from the post's author or somebody with Manage Messages counts. In a closed post apps offer the reply box to moderators alone and fold away what others wrote after it was closed. The server can't tell that a post is closed and doesn't enforce it.
- A forum has up to 20 tags, made with Manage Channels, their names sealed as channel names are; a post has up to 5, named in its sealed text and in each edit of it. The device filters by tag, reading further pages until it has enough posts, and says when older ones weren't looked at.
- Moderation tools apply to threads and forums as to the channel: slow mode counts every text a member sends in the channel, a forum post or a reply in a thread included, and pin lists don't count; automod judges a forum post's title and body each on its own, and a post held by either is shown hidden (its title too) to members who may not show it; a report carries a post's title, and any text, a reply included, can be reported, a pin list not.

### Stored data

Migration `0150_threads` adds `messages.thread BIGINT NOT NULL DEFAULT 0` and `messages.pins BOOLEAN NOT NULL DEFAULT false`; `0151_threads_index` and `0152_pin_lists_index` (each `-- no-transaction`, one statement) build, concurrently, a partial index on `(space, channel, thread, id) WHERE thread <> 0`, which serves the thread filter and the reply count, and a partial index on `(space, channel, id) WHERE pins` for the pin lists. Existing rows read as top-level messages. Retention expiry deletes each message by its own age, except a thread's root, which is kept while its thread has a reply within retention.

Deleting a message (live `DeleteMessage`, and the same entry replayed when a move or replica copies a log) deletes the messages of the thread it roots, in one function both paths call.

## Risks and threat model

Failures without an attacker:

- A root deleted while a reply is in flight: the reply is refused `NOT_FOUND`, and the app says the thread is gone.
- Moves or replicas to a server older than this change: indexes lost there; readers still place everything by sealed content, but threads open from the channel listing only (no server filter) and counts show 0.
- Two moderators editing pins from the same starting list: one change lost (ADR 0010 Consequences).

Threats, at the client-server boundary:

- Spoofing a pin list: refused by the server without Manage Messages; ignored by readers whose replayed log says the sender lacks it.
- Tampering with placement (another root for a reply, another envelope for an id): readers place by the sealed reference and check hashes.
- Withholding: a server can leave the newest pin lists out of its answers, so readers show an older list's pins, as it can withhold any message; it cannot show a message no moderator pinned.
- Reply counts: where the device has a post's whole thread, its own count and times, without reactions and edits, which the server can't tell from replies; elsewhere the server's newest word, shown as "n+ replies" for the n that are here, or as "Has replies"; for the rest the server's count, and a member can inflate one by sending messages listed under a root whose sealed thread names another; the opened thread shows the verified count.
- Information disclosure: the server learns thread shape, reply counts, that a pin list changed and who sent it, and ids fetched for pins outside the loaded page. Accepted (ADR 0010).
- Denial of service: thread replies and pin lists cost the sender's storage budget like any message; a pin list's 50 entries fit one envelope.
- Elevation of privilege: none new; posting and replying need Send Messages as before, pins Manage Messages, forums Manage Channels.

Personal data: no new kind; titles and pin lists are sealed message content with its retention.

## Test strategy

- Server integration tests (crates/server/tests): thread filter and counts, `NOT_FOUND` roots of each refused kind, pin list permission and `MALFORMED` combinations, `ids` fetch across threads, delete cascade (live).
- Engine tests (crates/client, server double): placement by sealed reference, pin list validity by permission and fallback, forum title rules, and a server double that ignores `thread`, `pins` and `ids` and lists replies and pin lists in the channel: replies are placed in their thread and pins are found from the channel listing.
- Browser test (web/tests): two members pin, reply in a thread, create a forum and post; after a reload the thread reply stays out of the channel.
- App placement test (web/tests/threads.spec.ts): a root whose hash no longer matches its replies' reference shows no thread under it, and a pin whose hash doesn't match shows no message.
- The replayed delete cascade in moves is covered by a server test of the shared function.

## Rollout and way back

Server and web app ship in one image; the migration adds columns with defaults, so the previous image runs on the migrated schema (it ignores the columns). Way back: deploy the previous image. Its DeleteMessage doesn't delete a thread's replies, so threads deleted meanwhile leave their replies stored until retention removes them, or for good in a community that keeps messages forever. Its web app shows thread replies as plain channel messages, forum posts without titles and no pins; desktop and Android apps already updated keep placing replies and pin lists by sealed content, without the server's filter or counts. Desktop and Android apps take these features with their own next release. Deployed to the owner's server after merge, by the owner's preapproval.

## Steps

- S1. feat(server): store and filter thread replies and pin lists — delivers R1, R2 server side, R5 — proven by server integration tests; README's "What servers see" adds which messages share a thread, reply counts, when a pin list changes and who sent it — after none — ~500 lines — way back: revert; columns stay unused.
- S2. feat(client): threads, pins and forum posts in the engine — delivers R1-R4 engine side — proven by engine tests — after S1 — ~700 lines — way back: revert.
- S3. feat(web): thread panel, pin list and forum channels — delivers R1-R3 for users — proven by browser test — after S2 — ~900 lines — way back: revert — worth shipping alone (with S1, S2).
