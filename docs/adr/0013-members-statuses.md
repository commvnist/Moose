---
status: accepted
date: 2026-12-22
decision-makers: Nick (project owner)
---

# Members' statuses, sealed under the names key

## Context and Problem Statement

People want to say whether they are online, away, not to be disturbed or offline, and to add a few words of their own (owner's request, 2026-12-22: "online, do not disturb, away, offline, similar to slack and discord"). Until now the server told members who is connected, and a status line sat in the profile, which an app reads every 10 minutes and which stays open to anyone who ever had a message from its author.

When people are at their computer, asleep or want quiet is a record that decision record 0006 keeps from community servers. A server must still answer for people whose app is closed.

## Decision Drivers

- D1. A server learns that something changed, not what.
- D2. Others see a change at once, and the status of someone who is offline.
- D3. Nobody can set another member's status, and an old one can't pass for new on a device that saw the newer.
- D4. Someone who appears offline looks no different from someone who is.
- D5. Apps and servers from before keep working beside new ones.

## Considered Options

1. One sealed row per member at the server of each community or conversation, with an event when it changes.
2. The profile, as before.
3. A message in a channel that shows nothing.
4. An entry in the signed log.
5. One row at the member's home that everyone follows.

## Decision Outcome

Option 1. The profile gives no live state and can't be taken back from former contacts. A message is stored for good at each change, and someone who joins later can't open it. A log entry is replayed by everyone for ever. A row at the home would tell the home who shares a community with whom.

- **What is sealed.** `MemberStatus` holds the place (the first 16 bytes of the log's root hash), the device, when it was changed, the state, the emoji and words, and until when each holds. The device signs it (`moose.v1 member-status`), and it is sealed under the newest names key the device holds (`moose.v1 name status`). Every sealed status is 560 bytes. Where the device lacks the newest key it waits for it for 10 minutes (not at all where whoever named it named another that never came to it in as long, within the last week), then goes on with the one it has, and seals the status again once the newest comes.
- **What counts.** A status counts where the signing device is in the member's document as the log has it now, the place is this one, and its words are one line within 300 bytes. So one that a removed device set goes with the device. Of two, the newer `changed_at` counts, and a device shows none older than one it saw, unless a device since removed set that one. Since 0.11 it keeps the time of the newest one it saw with its own state, so this holds across restarts too. A change that comes by itself says how much later it is than the choice it goes by, so that a choice made since on another device still comes first.
- **Ends.** Each viewer works out when a state or the words end, by the server's clock. Nothing is sent or removed then.
- **Several devices.** What a person chose is shared through the account's vault. Each device waits a random time, one posts, and the others see that it is done. A post names the row it replaces, so two never overwrite each other unseen. What a device kept from before it could read the vault may hide its member, but shows nobody again and is never posted. Where a server was restored from a backup and hands out an older row than the one a device posted, that device posts it anew (since 0.11), a few times an hour at most.
- **Away by itself.** The home counts the account's devices in use, and one device posts. It lapses after 4 hours unless renewed, and isn't posted in communities of more than 1,000 members. A phone with Android 15 or newer cuts the app off a few seconds after it is left, so its person shows as offline, not away. That stays so: if those who only use a phone always left with "away", a plain "offline" would tell that someone hides (D4).
- **Appear offline** is not sealed, since the server announces who is there. It is asked for in one request, together with the status to show when it ends. While it is on, the app posts and renews nothing by itself, attests only as an owner or moderator, at most every 20 hours and only where nobody else in charge has, and doesn't name the names key that is due after someone leaves (record 0006).
- **Communities joined under a member key** get no status until the member has written there: the same words in two places would tell someone who is in both.

### Consequences

- Good: servers don't learn states or words, and people who left can't open statuses made under a later names key.
- Bad: the server sees when a status changes and which member's it is. Servers that compare notes could match those moments, as they already can the moments an app connects.
- Bad: someone who left could, with the server's help, read statuses made before the next names key. One app online makes that key within about ten minutes (record 0006); where none may, the next change does.
- Bad: apps from before 0.10 show no status, and count as in use while connected.
- Bad: someone who appears offline is seen by what they do: writing, reacting, joining a call, and by every change they make to the community. Of what their app writes into the log by itself, which every member can read with its time, this is left while they appear offline: changed devices, keys, name or address, once in each community, as it is changed or as the app next connects there, since a new device can't read and a removed one would go on reading without it; and after a failover, what the server that failed took with it, such as a removal of theirs that has to hold again. While a server is out of reach for 15 minutes or more, the app goes on as if they were seen: every 5 minutes it leaves a report of that, signed with their key and dated, with the server whose copy it reads, and the entry by which another server takes over shows the reports it carries to every member; where they may manage the server, or in a conversation, their app may sign that entry itself. Without these reports a community whose members appear offline could never be taken over. In a conversation the app may also sign, by itself, the entry that moves it to a server nearer its members. The entry that ties a member key to an identity waits for something that all can see (record 0006), the names key is left to others, and so is the entry that ends old sending rights. A changed app can also tell when their device passes on a channel's keys.

### Confirmation

- Core tests: a status by another device, for another place, unsigned, too long or of another size counts for nothing.
- Engine tests: several devices post once; a newer choice elsewhere wins; nothing is posted while appearing offline; a removed device's status goes.
- Reopened if members of large communities ask for automatic away there, or if servers can announce presence without learning it.
