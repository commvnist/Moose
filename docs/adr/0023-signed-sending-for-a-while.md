---
status: superseded
date: 2027-01-01
decision-makers: project owner
---

# Signed sending for a while

*Superseded on 2027-01-01, before 1.0: signed sending is gone, and no new entry of the log can ask for it. Old entries still replay and change nothing. In its place:*

- *Against somebody who misuses a channel there are [slow mode](0012-moderation-under-end-to-end-encryption.md), the limits by number ([record 0006](0006-reducing-what-servers-can-see.md)) and time-outs. Messages that can't be opened are still told to whoever moderates, who can remove them; nobody is told who sent them.*
- *A community text that reaches the server signed in is stored at once as a sealed one is, with no sender, so nothing is kept for 7 days. Slow mode goes by a note of its own ([record 0006](0006-reducing-what-servers-can-see.md), "Signed in only").*
- *Where a server wants to see who writes and the log has no slow mode, the text waits until the person says that it may go so.*

*What follows is the decision as it was.*

## Context and Problem Statement

Who writes in a community is hidden from its server (record 0006). So the server can't help where somebody misuses a channel, and neither can a moderator where the messages can't be opened: nothing says who sent them. How can a community act on that without giving up hidden senders for everybody, always?

## Considered Options

- Signed sending in one channel, for a while, turned on by a signed entry of the log.
- A lasting means to trace every sender.
- Signed sending everywhere.
- The server reads or scans messages.
- The server turns signed sending on by itself.

## Decision Outcome

Signed sending for a while. Whoever has Manage messages in a text channel, or Manage channels, may ask for it for 1, 8 or 24 hours (`signed_until` of `EditChannel`, at most 24 hours after the entry's own time; 0 ends it). While it is on, the server takes sealed only deletions of one's own in that channel and gives out no tokens for its texts. It ends by the clock, by the server's; the app goes by its estimate of that clock, and a text refused near the end goes again in the other way.

- **It is off by default,** since hidden senders are what members were promised, and it is for the times a channel is misused.
- **Only a member's signed entry turns it on,** so that everybody sees that it is on, until when and who asked, and it can be undone. A server that answers `SEND_SIGNED_IN` where the log has neither slow mode nor signed sending gets the text signed in, as before, and the app tells the person once for each server and run that nobody in the community turned that on.
- **What the server learns,** for that time alone: which members write in that channel, and when. Not what they write, nor who wrote anything before.
- **How long it keeps it:** 7 days, then it forgets the sending device, turns the send id into that of a sealed message so that a retry is still known, and the sender deletes the message by its tag. Copies on other servers never get it, and files sent with it don't say who uploaded them. The same holds for every other community text sent signed in where neither slow mode nor a library asks who sent it (over a limit, or for want of tokens), which before was kept for good. A bot's, a webhook post and a pin list keep theirs.
- **What it can't undo:** whoever runs the server can note the sender while it is there, and can often tell it by time and network address anyway. A backup made in those 7 days holds it until the backup is deleted.
- A takeover or a server that goes onward doesn't turn it on again.

Refused: a lasting way to trace senders, and signed sending everywhere, would take every member's privacy, always, for the sake of a few. A server that reads messages would end the encryption; word rules stay in the apps. A server that turned it on by itself could find out who writes whenever it liked.

### Consequences

- Good, because a moderator can act on a flood, and on messages that can't be opened, with the server's word for who sent them.
- Good, because senders the server saw for any reason no longer stay for good.
- Bad, because the server learns who writes while it is on, and that word is the server's alone.
- Bad, because a text whose sender the server has forgotten may still be deleted signed in, by an app that knows only that the server was told. The server then sees the sender again, for 7 days.

### Confirmation

Log, server and engine tests: who may turn it on, the day's limit, the end by the clock, tokens refused while it is on, deletions sealed all along, senders forgotten after 7 days and absent from copies, and a server that asks by itself named.
