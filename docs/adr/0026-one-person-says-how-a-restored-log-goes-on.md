---
status: accepted
date: 2027-01-02
decision-makers: project owner
---

# One person says how a log goes on after a restore

## Context and Problem Statement

A server that was put back to a backup lacks the changes made since. Members' apps give them back while its log hasn't gone on ([self-hosting.md](../self-hosting.md), "Putting a backup back"). Once somebody changed something first, they no longer fit: the server holds one continuation of the log, and the apps of those who knew more hold another.

Until now each person decided for themselves whether to go on with the server's, and each app named and redid what its person might redo. So everybody was asked about things that most can't judge, the answers came at different times, and until the last one had answered the members didn't agree on who is in. Who decides, and how does an app know that it may follow?

## Decision Drivers

- D1. No server can undo a removal or a ban, or hand the community to somebody, by going back in time.
- D2. Everybody ends up with the same log.
- D3. Whoever decides sees what is at stake, and everybody else one sentence.
- D4. What decides can take a second signature later, and a deputy's.

## Considered Options

1. Each person decides for themselves, as before.
2. The owner decides once, by an entry in the log that every app checks.
3. The server's log counts, and apps tell what is missing.

## Decision Outcome

Option 2, as option 3 fails D1 and option 1 fails D2 and D3.

- **A new beginning is an entry in the log** (`NewBeginning`), signed by a device of its author's as any other. It names the last entry both logs hold, the last one it replaces, and the hash of each entry between. One names up to 400. Where more were lost, several follow one another.
- **An app goes over only by the owner's word.** `Community::word_on` judges it by the app's own log: who signed is the owner in the newest state that the app knows, the device they signed with isn't one they took off their account, and the statement names the app's own newest entry. If the owner knew less than the app does, the app stays, hands in what it knows and waits for another one.
- **Without being asked, an app follows only** where nothing of weight is missing: names, looks, new invites, or what is so there by now.
- **The server checks the same** before it takes the entry, by the same code: it is the owner's alone, and in a conversation of two either one's. It takes 40 a day, and the limit holds for the owner too.
- **The owner sees a list.** Who was removed or banned stands first, with a tick. What is ticked is done again, or undone where somebody did it who may not. The statement comes last, so nobody follows before those changes are in the log. Deletions by moderators are among them, so they don't depend on the moderator's own app.
- **What others know reaches the owner through the server.** Members hand in the entries it lacks (`GiveLost`), and the owner's app asks for them (`GetLost`). They are signed and follow one another, so the server can hold some back but make none up. It keeps them for 30 days.
- **A group or community whose owner isn't in there** can only be read. In a group the app offers to start a new one with the same people.

### An owner on one side only

The community may have been handed to somebody in what was lost. At the server the one before still owns it, so the new owner's statement would be refused. They send another one first, which names nothing and shows both entries that made them the owner (`owner_since`): the offer, which takes the password or recovery key of the owner before, and that they took it. From then on the log knows them as the owner. No app follows by that one, only by the one after it.

The owner before can sign as well, as the server knows no better. An app that knows of the hand-over doesn't follow them. One that was away does, and goes back to what was lost once it hears of that.

**Its weak spot:** an offer that was taken back in what was lost still looks good. Whoever it was for can take the community at the server with it, and an app that was away since before it was taken back believes them. An app that knows that it was taken back doesn't. An offer ends in the log only by what comes after it, and that is what the server lost. It takes somebody the owner once chose, and a server that went back to just that time. Nor does this carry more than one hand-over: where the community changed hands twice since the backup, the second owner can't show it.

### What a hacked server can still do

- Hold back what members hand in. The owner then starts over knowing less, and the apps that know more stay where they are and say so.
- Show one app nothing at all. That is so at any time, and the gossip of heads tells of it.
- Sign nothing: it has no member's device. Where it lists one again that the owner took off their account, whoever holds that device can start over there. Apps that know it was taken off don't follow.

### Where more signatures go

What a statement takes to count is asked in two functions of `crates/log/src/community/beginning.rs`, one for a log that holds it and one for an app that knows more. It is signed in one place, in `crates/client/src/restoring/starting.rs`.

### Consequences

- Good: one answer, which counts for everybody.
- Good: what was done again is there before anybody follows, so nobody who was removed reads what is written from then on.
- Bad: until the owner opens their app, members whose apps know more can read but not write.
- Bad: if the owner is gone for good, a community stays so for them. The operator can take the restore back.
- Bad: a member can fill up to 2,000 rows with what they say was lost.

### Confirmation

- `crates/log/src/community/tests/beginning.rs`: signed by somebody else or by a device taken off its account, played again, for another community or another way on, without what the app knows, two different ones, and every way to claim a hand-over.
- `crates/client/src/restoring/lacking.rs`: what is named and done, and an app that was closed half way.
- `crates/server/tests/client.rs` and `new_beginning.rs`: the same against a server that was put back.
