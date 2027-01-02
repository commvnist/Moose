---
status: accepted
date: 2026-12-15
decision-makers: Nick (project owner; delegated open choices to the recommended answer on 2026-12-15)
---

# Moderation tools under end-to-end encryption

*Before 1.0 no version older than the last is supported. What this record says of older apps and servers is its history.*

> **Accounts are chains of steps since 0.19.0.** A report is checked by the device that signed the message and the account that lists it in the log, in place of a certificate.

> **An account belongs to one server since 0.19.0** ([record 0025](0025-an-account-belongs-to-one-server.md)). What follows on other servers is how it was.

> **Automod's rules are sealed since 0.19.0** under the key of the community's names. The server no longer sees them; who breaks them is still caught by every honest receiver.

## Context and Problem Statement

Communities need automatic filters, slow mode, a gate on new members and a way to report messages to moderators. The server stores only sealed envelopes and must gain no power the signed community log doesn't give it, so each tool has to be enforced by whoever can see what it needs: devices for message text, the server for who sent when, and the log for who may change what.

## Decision Drivers

- The server can't read messages (design 0001, R8) and must not be able to forge or read reports.
- Every rule must come out the same on every device and the server: one replayed log, one permission function.
- Only well-supported dependencies (owner, 2026-12-15); none is needed.
- Older apps and a rolled-back server must keep replaying any log (ADR 0004: stored data and the wire protocol stay additive), and today's replay refuses an entry kind it doesn't know.
- A modified client must not get around a rule the honest majority enforces.

## Considered Options

For automod:

1. **Rules in the signed log; senders refuse, receivers hide.** Every device enforces the same rules from its own replay.
2. **Server-side scanning.** Impossible without reading messages; rejected outright.
3. **Rules sealed in a moderators' channel.** Members can't enforce rules they can't read.

For slow mode:

1. **Server enforcement,** plus a composer countdown. It went by the sending device stored with each message at first; now by a note of whose turn hasn't come, kept for the interval alone ([record 0006](0006-reducing-what-servers-can-see.md)).
2. **Receivers hide messages that came too fast.** Each device sees only what it has loaded, so two devices could hide different messages.

For verification:

1. **A community level evaluated in the shared permission function**, approval as a log entry.
2. **Approval by assigning a role.** Needs Manage Roles, a much wider power than approving someone.
3. **A new `ApproveMember` entry kind.** Clearest, but every 0.2.0 app and server would refuse the whole log once one is written.

For reports:

1. **Seal a copy to each moderator device's signed report key**, carrying the reported message's signed plaintext.
2. **Post into a moderators' channel.** A reporter who isn't a reader there can't encrypt to it.
3. **Seal to a community-wide moderators' key.** Needs a shared secret handed between moderators and rotated when one leaves.
4. **Send through moderators' home inboxes.** Inboxes limit items from strangers and live on other servers, so reports would be lost or delayed.

## Decision Outcome

Automod option 1, slow mode option 1, verification option 1, reports option 1.

- Every power is a field on an existing log entry kind, checked against existing permissions: Manage Server sets rules and the level (`SetCommunity`), Manage Channels sets slow mode (`CreateChannel`, `EditChannel`), Timeout Members approves (a `Timeout` marked as an approval, which ended in the past and so changes nothing to older code), Manage Messages receives and closes reports. Older code skips the new fields. The new limits are checked when an entry is submitted, never on replay, which skips a field that breaks them, so replay accepts exactly what the 0.2.0 rules accept whichever server version stored the entry.
- A report key is derived from the device key's seed by HKDF and published signed by the device key, so no new secret is stored and a key the server invents fails the reporter's check.
- Because the report carries the message's `Sealed` exactly as stored, and the server adds its own record of the named message's sending device and epoch, a moderator verifies the author's device signature and certificate against that message; a reporter can quote only a real message of that device's from that epoch.
- The server stores no link between a report and its reporter; the rate limit counts in memory.

### Consequences

- Good: no server trust added; reports are verifiable; nothing new to install.
- Bad: automod terms and the verification level are visible to the server, as channel names are today. A moderator who has never signed in since this release can't receive reports until they do. A modified sender's blocked message is still stored and counted against them, though no honest device shows it.
- Neutral: older clients keep replaying, skip the new fields and don't enforce automod or show reports until updated; the server enforces slow mode and verification for them. Approval borrows the `Timeout` entry, which the audit log shows as an approval.

## More Information

Design: [0012 moderation tools](../design/0012-moderation-tools.md).
