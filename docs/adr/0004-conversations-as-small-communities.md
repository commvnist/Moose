---
status: accepted
date: 2026-12-10
decision-makers: Nick (project owner; delegated open questions to the recommended answer on 2026-12-09)
---

# Direct and group conversations as small communities hosted on a server

> **An account belongs to one server since 0.19.0.** Everybody in a conversation has an account on the server it is on ([record 0025](0025-an-account-belongs-to-one-server.md)). What follows on people from other servers is how it was.

> **An inbox for strangers alone.** A friend is asked into a group by a message in the direct conversation with them, and not through the inbox.

## Context and Problem Statement

Friends text and call each other end-to-end encrypted, whether or not they share a server (R3), in direct messages and group conversations of up to 10 people (R11). A conversation is hosted on one participant's home server (the design's DM-host rule). The server must not be able to add a reader, as for community channels (R8), and history should reach a member's new device as it does in channels.

Every server today holds exactly one signed community log, and the client engine keeps one community's MLS groups, keyrings, head gossip and attestations in step with that log. A conversation needs nearly all of that: a member list that only members can change, an MLS group whose readers follow it, history for new devices, leaving and removal, and (in S10) a call.

## Decision Drivers

- R3, R8, R11: encrypted conversations across servers, no server-made readers, up to 10 people.
- Reuse what already exists and is reviewed, rather than build a second membership and encryption path (owner's rule: reuse when well supported and not weakening security).
- One connection per server from each device, however many conversations it hosts.
- After the first release, stored data and the wire protocol stay additive: older clients and the previous server image keep working. Option 1's migration lands before that release (see Consequences).

## Considered Options

1. **Spaces.** A server hosts several signed logs ("spaces"). Space 0 is the server's community, as now. Each conversation is another space: a log founded by the participant who starts it, with a member limit (2 for a direct conversation, 10 for a group), one text channel, and invites bound to the invited identity. Everything else (MLS groups per channel, keyrings, gossip, kicks, root pinning) is the existing code, with two rules that differ for conversations (the owner may leave, passing ownership on; the moderator-absence clock runs on the owner's attestations, noting a week's absence in a direct conversation and pausing a group's sending after 7 days, as in a restricted channel), run once per space over one shared connection.
2. **A separate conversation subsystem.** A small conversation log of its own (start, add, leave, remove) with its own MLS group handling in the server and the engine.
3. **Conversations as private channels of the host's community.** Each conversation is a channel in the host server's community, visible only to its participants.

## Decision Outcome

Chosen option: **1, spaces**, because it delivers R3, R8 and R11 by running code that already replays, encrypts and shares history under review, and adds only the parts conversations need: space routing, a member limit, identity-bound invites and an inbox.

- Option 2 would duplicate the engine's group, keyring and catch-up machinery (about 2,400 lines of the engine and the delivery module's checks), and each copy needs its own reviews and tests. Its smaller log is not simpler for the user or for security.
- Option 3 makes every participant a member of the host's community, which shows them its member list and channels and subjects them to its moderators; a direct conversation must not depend on someone else's community. It is refused.

### Consequences

- Good: group conversations get history for new members and devices, leave, kick (by the owner), the audit log and later calls with no new encryption code.
- Good: a conversation invite names the invitee's identity, so its code is useless to anyone else, including the home server that relays it.
- Bad: a group whose owner stops using Moose pauses sending after 7 days for good (since 0.16 it asks the person instead: record 0017); its members start a new group, losing nothing they can read.
- Bad: each stored table that a log or its groups own gains a `space` column in its key, and every service query names it. An image from before this change cannot run on the migrated schema, so this lands before the first release, and rolling it back means a forward fix or restoring the database from before the migration.
- Bad: conversations carry the community log's machinery (head gossip, attestations) that a 2-person log hardly needs. It costs a few small entries and an hourly attestation per member.

### Confirmation

Server integration tests show two spaces' isolation (a reader of one space reads nothing of another), the member limit, an invite refused for another identity, a conversation invite that can't register a home account, and that only home accounts create spaces, and that the owner may leave, ownership passing to the earliest-joined remaining member, and that an emptied space is swept, and the clock rule (a direct conversation's note without a pause, a group's pause after 7 days without the owner's attestation, a question since 0.16: record 0017). A two-server browser test shows a friend request, a direct conversation and a group conversation across homes.

## More Information

Design: docs/design/0001-architecture-services-and-ux.md, "Conversations and friends" and steps S9a to S9c.
