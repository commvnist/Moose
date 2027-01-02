---
status: accepted
date: 2027-01-02
decision-makers: project owner
---

# A server stands alone

## Context and Problem Statement

Since [record 0005](0005-federation-with-movable-hubs-and-measured-server-choice.md) servers kept copies of each other's conversations. A conversation could move to another server by hand, and one whose server was gone went on at a copy, by itself. Servers could form networks for that. What does this cost, and is it worth it?

It was the largest and most delicate part of Moose. Every rule of the log, of messages and of files had to hold on two sides that couldn't see each other, and then again once the two had to become one. Many of the hardest faults, which could lose a message or let somebody back in who was removed, came from that. Each copy also showed one more server who is in a conversation and when messages are sent. A server whose people are all at home on it got nothing from any of it.

## Decision Drivers

- D1. Nobody who was removed gets back in, and no message is lost or given another's number.
- D2. As few as possible see who talks to whom, and when.
- D3. The code stays small enough that one person can know it.
- D4. A conversation outlives the machine it is on.

## Considered Options

1. Keep copies, moves and taking over.
2. Keep moves by hand alone.
3. A server stands alone, and backups are what outlives the machine.

## Decision Outcome

Option 3.

- **A conversation stays on the server it was started on.** No other server keeps a copy, none takes it over, and there are no networks of servers. A server knows no other servers and answers none about its conversations.
- **The log takes no `HubMove`, `ReplicaSet` or `LostBranch`,** neither as a new entry nor when it is read back. Their names and numbers stay reserved. A log that holds one is refused.
- **What outlives the machine is the backup:** each hour, encrypted ([record 0027](0027-one-program-looks-after-the-server.md)), and copied to another machine where the operator sets that up. After a restore the apps give back what the backup lacks of the log. Where it went on before they could, the owner says how it goes on ([record 0026](0026-one-person-says-how-a-restored-log-goes-on.md)).
- **A restore keeps its rules:** no message number is given twice, tokens from before don't count, and every limit begins anew.

### Consequences

- Good: one order of entries and messages, and one place that decides.
- Good: only the server a conversation is on sees who is in it.
- Good: a large part of the server, the engine and the apps is gone, with eleven tables, seven settings and every request between servers about conversations.
- Bad: while a server is away nobody can send in its conversations, and only what devices kept can be read.
- Bad: when a server is gone for good and has no backup, its conversations are gone but for what devices kept. People start new ones elsewhere.

Option 2 would have kept most of the cost: a move by hand needs the copy, the check of it, and an answer for a server put back to a backup from before the move.

### Confirmation

- `no_log_moves_or_is_copied_elsewhere` in `crates/log`: the log refuses the three kinds.
- `crates/server/tests` put a backup back twice, and one from before the tables went, and check the numbers of messages.
