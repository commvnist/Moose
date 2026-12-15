---
status: proposed
date: 2026-12-15
decision-makers: Nick (project owner; delegated open questions to the recommended answer on 2026-12-09 and 2026-12-15)
---

# Pinned messages, threads and forum channels, end-to-end encrypted

## Context and Problem Statement

Communities need three ways of organising conversation that the app lacks today (owner's request, 2026-12-15: "Pinned messages, threads and forum channels"):

- **Pins:** moderators keep important messages one click away in a channel.
- **Threads:** a side conversation hangs off one message, so a busy channel stays readable.
- **Forum channels:** a channel whose top level is a list of titled posts, each with its own thread of replies.

All three must stay end-to-end encrypted like every other message: the server stores and relays envelopes it cannot open (ADR 0003), and it must not be able to make a reader see a message somewhere other than where its sender put it.

Today a channel's messages form one list. The server stores each sealed message with its channel, sender device, epoch and time, answers `GetHistory` with the newest page of a channel, and fans each new message out to the channel's readers. The client opens only that newest page. A message's id is picked by the server after the message is sealed, so nothing ties an id to its envelope: a server asked for id T can answer with any other envelope of the channel.

Clients and servers already released refuse a community log entry they cannot apply, and every entry after it: an unknown channel kind in the log would freeze their view of the community.

## Decision Drivers

- D1. Content stays sealed: titles, text, which messages a pin list names and who pinned them are inside envelopes.
- D2. A thread or a pin list opens with one request, without the client downloading a channel's whole history, which the server cannot search for it.
- D3. The server cannot make a reader show a message in another thread, under another root, or as another pinned message.
- D4. Only members allowed to manage messages change pins; anyone who may send in a channel may reply in its threads and post in a forum.
- D5. Apps, servers and peers from before this change keep working beside new ones, and no new dependency.

## Considered Options

### Where a thread's messages live

1. **Sealed thread reference, server-visible index.** The sealed text names its thread's root by id and by the SHA-256 of the root's envelope. The message is also sent with the root's id in clear, which the server stores beside the envelope only to filter history and count replies. Readers place a message by its sealed reference alone and show it only under a root whose envelope matches the hash.
2. **Sealed thread reference only.** As 1 without the clear id. The server cannot filter, so a client must page through the whole channel to show one thread or a reply count.
3. **One channel per thread.** A thread is a new channel in the signed log, with its own MLS group. Creating one needs Manage Channels and a log entry per thread, and every thread costs a group of every reader's devices.

### How pins are kept

1. **Sealed pin lists.** A moderator's client sends a sealed message whose content is the channel's whole pin list (at most 50 entries, each an id and the SHA-256 of that message's envelope). It is sent marked as a pin list, which the server stores as an index, accepts only from a member with Manage Messages in the channel, and returns on request. Readers take the newest list whose sender holds Manage Messages in the channel by the log as they replay it.
2. **Pins in the signed community log.** A `PinMessage` log entry like `DeleteMessage`. The server reads which ids are pinned and by whom, every pin grows every member's log replay, and released clients refuse the unknown entry (D5).
3. **Pin and unpin events replayed by readers.** Each event names one message; the state is the replay of all of them, which needs every event a channel ever had.

### Forum channels

1. **A new channel kind** in the log. Released apps and servers refuse the entry and every later one, so it needs a staged rollout across releases (D5).
2. **A forum flag on text channels,** set when the channel is created. Released apps ignore the unknown field and show the channel as a text channel; new apps show its top level as titled posts, each post's replies as its thread (thread option 1).

## Decision Outcome

Chosen: **thread option 1, pin option 1, forum option 2.**

- Thread option 1 meets D2 with one `GetHistory` per thread and reply counts in the same answer, and D3 because placement rests on the sealed reference and its hash, never on the clear id. What it reveals is which messages share a thread, which the server can mostly infer from timing; content, titles and senders' identities stay sealed. A server that ignores the new fields (one released before this change) still works: it lists thread replies in the channel, and readers move them to their thread. Option 2 fails D2; option 3 fails D4 and costs an MLS group per thread.
- Pin option 1 meets D1 for the list itself: the server sees that a pin list changed, not which messages it names. A reader fetching a pinned message outside the loaded page shows the server that id. It meets D3 by the hash in each entry, and D5 because released apps show no content they don't know. Option 2 shows the server the pinned ids and the pinner and breaks released apps; option 3 fails D2.
- Forum option 2 meets D5 without a staged rollout; a released app shows a forum as a text channel of messages without titles. Option 1 would freeze released apps' logs at the forum's creation.

### Consequences

- Good: threads and forum posts reuse the channel's MLS group, keyrings and history sharing; no new encryption code.
- Good: a new device sees threads and pins like the rest of history, from keyrings it already gets.
- Bad: the server learns which messages form a thread and how many replies each has, and which ids a reader fetches when it opens pinned messages outside its loaded page. Hiding these needs private information retrieval, out of scope.
- Bad: two moderators who each change pins from the list as it stood before the other's change lose the earlier change; the client shows the list that won once it is sent.
- Bad: when a moderator loses Manage Messages, readers fall back to the newest list from a sender who still holds it, which can bring back pins the former moderator removed.
- Bad: a released app shows thread replies that arrive live inline in their channel, and forum posts without titles, until it is updated.
- Reversing it: the fields and columns are additive. Dropping the features means clients ignore them and a later migration drops the columns; sealed content stays readable as plain messages.

### Confirmation

Server tests for each refusal and filter; engine tests for placement by the sealed reference and pin-list validity; a browser test that pins a message, replies in a thread and posts in a forum between two members; and a test of the app's placement rules that shows no thread under a root, and no pinned message, whose hash doesn't match the reference. Contracts, steps and rollout are in docs/design/0010-pins-threads-and-forum-channels.md.

## More Information

Reopened if a later change hides from the server which member sends each message, since the server's Manage Messages check on pin lists rests on knowing the sender (readers' own check stands either way).
