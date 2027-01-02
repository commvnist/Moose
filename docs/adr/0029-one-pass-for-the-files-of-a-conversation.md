---
status: accepted
date: 2027-01-02
decision-makers: project owner
---

# One pass for the files of a conversation, the same for all its members

## Context and Problem Statement

A file's read secret comes with its message, and whoever read that has it for good. A download of the community's files therefore also shows a pass ([record 0006](0006-reducing-what-servers-can-see.md), "Reading files"): a token that names nobody and ends with a ban, a removal or a suspension. Files of conversations were given to whoever had the secret, because members could have their account on another server and get no pass. There are no other servers any more ([record 0024](0024-a-server-stands-alone.md)).

How does the server refuse somebody who was removed from a conversation, or whose account was suspended or deleted, and still learn no more of who opens what?

## Decision Drivers

- D1. Who is no member now gets no file, whatever they kept.
- D2. The server learns no more from a download than from the secret alone: that somebody in the conversation fetched this file.
- D3. Nothing of it is stored.

## Considered Options

1. The reader signs in for the download.
2. Each member has passes of their own, as in the community.
3. All members show the same pass.
4. A new read secret for every file as somebody leaves.

## Decision Outcome

Option 3.

- Option 1 names the reader for each file.
- Option 2 shows which files were opened with one pass. Among thousands that says little. Of two to ten people, whose opening hours the server sees, it puts a name to an hour's reading.
- Option 4 takes every member's app to agree on new secrets for all files there ever were.

How it works:

- **The same token for everybody.** A token's output follows from its input, from what it is for and from the server's key. In the community the input is random. In a conversation it is a hash of the conversation's number (`tokens::shared_input`), so every member who asks gets the same token. The server takes no other there.
- **It says which members there are.** What it is for holds the log's `rights`, which rises as somebody leaves, is removed or changes their keys, the number that rises with a suspension or a deleted account, and the hour. So the old one is good for nothing from that moment.
- **The server can't mark anybody by it.** With each token comes a proof that it was made with the server's published key. Apps take only one of this hour, of their own log's `rights` and of the number they were told. Every message names the key and the number its sender was given, now in conversations too, and apps say so if they differ.
- **Asking says nothing.** An app that asked as a file is opened would tell whose device reads it. So it asks as the conversation opens, at a random moment in the first five minutes of each hour, and at once after somebody left. After a suspension, which ends the passes of all conversations together, apps ask over five minutes.
- **Nothing is counted.** A pass that all share can't have a limit of its own: one member could use it up for the others. Neither the asking nor the showing is stored.

### Consequences

- Good: a removed member's app gets nothing more, also with the secret and with the pass they had.
- Good: the server can't tell two members' downloads apart by the pass, and can't tell that two downloads are one person's.
- Bad: each device asks once an hour for each of its conversations.
- Bad: a file opened before the pass has come has the app ask just then. That is so mainly in the five minutes after a suspension or a deleted account.
- Bad: how much is fetched from conversations has no limit by person, as before.
- As before: the server sees the network address a file is fetched from, and of two people it can guess that the one who didn't send a file is the one who fetches it.

### Confirmation

- `crates/server/tests/spaces.rs`: somebody removed from a group, suspended, or deleted in a conversation of two; that all members show the same pass, and that nothing is stored.
- `crates/server/tests/hostile.rs`: the same for somebody banned from the community.
- `crates/client/src/outbox/reading.rs`: when an app asks.
