# Moderation tools: automod, slow mode, verification levels and reports

- **Status:** approved (2026-12-15, under the owner's delegation; plan review passed)
- **Owner:** the moderation tools branch
- **Approvers:** Nick (project owner; on 2026-12-15 delegated every open choice to the recommended answer and pre-approved merging, releasing and deploying this work)
- **Changes:** 2026-12-15 first draft. Same day, revised: no new kind of log entry (older apps and servers refuse an entry kind they don't know), so automod rules ride on `SetCommunity` and approval on `Timeout`; reports carry the server's record of the named message's sender device and epoch, so a reporter can't pair one message's text with another's id; the server keeps no record of who filed a report; the link rule, term limits, copy cap and demoted moderators are defined. Same day, revised again: the new limits are checked when an entry is submitted, never on replay, which skips a new field that breaks them, so a log a 0.2.0 server stored replays everywhere; a report names its message inside the sealed body, which the moderator's device checks; the Wait level counts from when the server stored the join, so a join another member relays can't be backdated. Same day, during S1: a link's host also ends at `\`, which browsers read as `/`; a term with no letter, digit or `'` is refused. Same day, after the branch review: a report's author must be a current member whose identity document lists the signing device (a certificate needs only its own identity's signature, so a reporter could otherwise name anyone); a report whose author has since left shows a problem.

> **The rules are sealed since 0.19.0.** Automod's rules are one field sealed under the community's names key (`SetCommunity.sealed_automod`), so the server learns none of its words. Only apps check the limits below: one that opens a set which breaks them passes over it. Where this page says that the server reads or checks the rules, that is how it was.

## Problem

Community moderators have kick, ban, timeout and message deletion, but nothing that works before harm lands: no filter for words or links, no way to slow a busy channel, no gate on brand-new members, and no way for a member to tell moderators about a message. Every comparable chat service has these, and communities that move here from one expect them (the owner's list of feature gaps, 2026-12-15).

End-to-end encryption shapes every answer. The server stores only sealed envelopes, so it can't read a message to filter it, and moderators who don't read a channel can't read a reported message unless the reporter hands it over. A server also must not gain any power from these tools that the signed log doesn't give it.

Signal: none of the four exists; after this work each is reachable from the app and enforced as described below.

Non-goals:

- Filters that classify content by machine learning, or any server-side scanning.
- Account-age or phone/email verification (accounts have neither a trusted creation date nor a phone or email).
- Reports to the server's operator or to the project (reports go to the community's own moderators).
- Mention-spam limits (the app has no mentions yet; a separate thread adds them).

## Requirements and acceptance criteria

- **R1. Automod rules.** Members holding Manage Server set up to 10 rules: a keyword rule (words or phrases, `*` as a wildcard, plus an allow list) or a link rule (any link except listed domains), each with exempt roles and channels. Source: the request ("automod filters (enforced on members' devices)").
  - A rule blocking `spoiler*` exists. Bea types "spoilers ahead": her app refuses to send and names the rule; the text stays in the composer.
  - A modified client sends that text anyway: every other member's app shows "Message hidden by automod" in its place; a member with Manage Messages there can show it.
  - Bea holds an exempt role, or the channel is exempt, or she holds Manage Messages there: the text sends and shows.
  - Edge: matching ignores case and treats letters with accents as written (no folding); `ass` doesn't match "class" (whole words), `ass*` matches "assets", `*ass*` matches "class". Scripts written without spaces between words (Chinese, Japanese) form one long word, so only a `*term*` rule matches inside them; the settings say so.
- **R2. Slow mode.** Members holding Manage Channels set a channel's slow mode (0 to 6 hours). A member then sends at most one message per interval there. Source: the request.
  - Slow mode 30 s; Bea sends; for 30 s her composer shows the time left, and what she writes meanwhile waits and goes by itself when the time is over; the server refuses a message sent too early (`RATE_LIMITED`, with the seconds left in `slow_mode_seconds`), and it waits again for that long.
  - Members holding Manage Messages or Manage Channels there are exempt.
  - Edge: a retry of the same message (same send id) is answered as before and is not counted twice; what apps tell each other about keys is never slowed.
- **R3. Verification level.** Members holding Manage Server set the community's level: None; Wait (a member can't send, speak or share video in any channel until 10 minutes after joining, counted by the server from the later of the join entry's own time and the time the server stored it, so neither the joiner nor a member relaying the join can backdate it); or Approval (a member can't until a moderator approves them). Members holding any role are exempt, as is the owner. Only a community has a level: a conversation's `SetCommunity` carrying one is refused when submitted and the field skipped on replay, since a conversation can move servers and a move stores every join anew. Source: the request ("verification levels for new members").
  - Approval level; Cy joins; Cy can read but the composer says a moderator must approve them first; a member with Timeout Members ranked above Cy presses Approve on Cy; Cy can send.
  - Raising the level to Approval doesn't silence members already in the community: everyone who is a member at that entry counts as approved.
  - Wait level; Cy joined 3 minutes ago; Cy's composer says she can send in 7 minutes; the server refuses her message meanwhile.
- **R4. Report a message.** Any member who can read a message can report it to the community's moderators, with a reason (spam, harassment, harmful or illegal content, other) and an optional comment. Moderators (members with Manage Messages in that channel) see open reports with the reported message's text, its author and time, can delete the message, time out, kick or ban the author, and close the report. Source: the request ("a report button").
  - Bea reports Dan's message as spam. Mo, a moderator who can't read that channel, opens Reports and sees Dan's text, "Dan", the time, "Spam" and Bea's comment, and that the message is signed by Dan's device.
  - The server can't read the report, and can't make a report show a text Dan didn't send: a report whose message isn't signed by a device that Dan's account lists shows "This report's message couldn't be verified" and no text.
  - Mo closes the report: it disappears for every moderator.
  - Bea names Eve's harmless message's id but hands over Dan's text: Mo's app shows the report as unverified, with no Delete button, because the server's record of that id names Eve's device.
  - Edge: the reporter isn't shown to moderators and the server keeps no record of who filed which report; a member files at most 10 reports an hour per community.
- **R5. Only well-supported dependencies** (the owner, 2026-12-15: "I only want well supported dependencies"). This plan needs none: X25519 sealing, HKDF and Ed25519 are already in `moose-core`, and matching uses only the standard library.
- **R6. Older apps and servers keep working.** (Held while this was built. Before 1.0 no version older than the last is supported any more.) A log holding any of these settings still replays on 0.2.0 apps, servers and replicas, and on the previous server image after a rollback. Source: ADR 0004's accepted rule that stored data and the wire protocol stay additive after the first release.
  - A 0.2.0 desktop app opens a community whose log holds automod rules, a slow mode, a verification level and an approval: it replays, shows the community, and simply doesn't enforce the new settings (a server running this release still enforces slow mode and verification).

Quality targets:

- Automod matching of a 4,000-character text against the largest rule set one 16 KiB entry holds (about 2,500 short terms): under 5 ms in the browser (proposed; it runs on every message shown).
- A report reaches a moderator's open Reports list within 2 s when both are online (proposed).
- Accessibility: every new control is reachable by keyboard and passes the axe checks the browser suite already runs on every screen.

## Options and decision

The decision record is [ADR 0012](../adr/0012-moderation-under-end-to-end-encryption.md). In short:

| Need | Chosen | Strongest alternative | Why |
|---|---|---|---|
| Where automod runs | Sender's device refuses; every receiving device hides | Server scans | The server can't read messages; devices can. A modified sender is caught by every honest receiver. |
| Where automod rules live | The `automod` field of `SetCommunity` in the signed log | Sealed inside a moderators' channel | Every member's device must enforce the rules, so every member must read them; the log is already what every device replays and trusts. |
| Slow mode enforcement | The server, which sees who sends a text there as it arrives, plus the composer's countdown | Receivers hide messages sent too fast | The server already gates sending on the log's permissions; receivers see only what they load, so hiding by spacing would differ between devices. |
| Verification | Part of permission evaluation in the shared core | A server-side gate | One function decides for the server and every device, as for timeouts. |
| Reports | Sealed to each moderator device's signed report key, carrying the reported message's signed plaintext | Posted into a moderators' channel | A reporter can't seal to a channel it doesn't read; per-device sealing needs no shared secret and the signed plaintext lets moderators check the author. |

## Design

### Context

All community state is a signed, hash-linked log that the server and every device replay with `moose_core::community`. Permissions come from `moose_core::permissions::in_channel`, called by the server's `may_send` and the client's `may_send` with the current time (timeouts already depend on it). A message is a `SealedBody` signed by the sending device key, sealed under the channel's epoch key; the server stores the envelope with the sending device and its own time.

### Contracts

**Log entries** (`community.proto`; field ranges claimed for this work). No new kind of entry: today's replay refuses an entry whose kind it doesn't know (`entry.change.ok_or(Malformed)`), so a new kind would stop every older app, replica and rolled-back server from loading the community (R6). Every setting rides on an existing kind as a new field, which older code skips, and replay accepts exactly the entries the 0.2.0 rules accept, so old and new replays never disagree on which entries stand, whichever version of server stored them.

```proto
message SetCommunity {          // existing fields 1-4 unchanged; still needs Manage Server
  optional VerificationLevel verification_level = 20;
  optional AutomodRules automod = 21;   // replaces the whole rule set
}
enum VerificationLevel {
  VERIFICATION_LEVEL_NONE = 0;
  VERIFICATION_LEVEL_WAIT = 1;      // 10 minutes after the join entry's time
  VERIFICATION_LEVEL_APPROVAL = 2;
}
message AutomodRules { repeated AutomodRule rules = 1; }
message AutomodRule {
  string name = 1;                   // 1..100 characters
  oneof trigger { Keywords keywords = 2; Links links = 3; }
  repeated uint64 exempt_roles = 4;
  repeated uint64 exempt_channels = 5;
}
message Keywords { repeated string terms = 1; repeated string allow = 2; }
message Links    { repeated string allowed_domains = 1; }
message CreateChannel { ... uint32 slowmode_seconds = 20; }          // 0..21600; needs Manage Channels as before
message EditChannel   { ... optional uint32 slowmode_seconds = 20; }
message Timeout       { ... bool approve = 20; }
```

The new limits below are checked only where an entry is made: by the server when an entry is submitted to it, and by the app before it signs one (`Community::check_new`, beside `apply`). Replay never refuses an entry for them, since a server still on 0.2.0 stores whatever the 0.2.0 rules accept; replay instead skips a new field that breaks them, as 0.2.0 does with every new field. A conversation's `SetCommunity` is refused there too if it carries anything but its name (`name`, `sealed_name`, `names_key_id`), relayed ones included: all of a group's members may hold Manage Server to name it, and retention set with that right would have the server delete their messages. Replay still takes such an entry. Limits:

- `automod`: at most 10 rules; each keyword rule holds 1 or more terms; a term or allowed domain is 1 to 60 characters with no space at either end; total size is bounded by the 16 KiB entry. A rule naming a role or channel that doesn't exist is refused. An exempt role or channel deleted later just stops matching anything. On replay, an `automod` field that breaks any of these is skipped whole, keeping the rules before it.
- `slowmode_seconds` above 21,600 is refused; on replay such a value is skipped. It has no meaning on a voice channel and is kept but unused there. An unknown `verification_level` is refused, and skipped on replay.
- Approval is a `Timeout` with `approve` set and `until` in the past (1, or 2 when the member's stored `until` is already 1, since the old rule refuses a timeout that changes nothing). It needs what any timeout needs (Timeout Members, ranked above the member), and also a member who isn't approved and isn't timed out now. To older code it is a timeout that ended long ago: a no-op. On replay, an approval that breaks those extra conditions counts as a plain timeout to `until`, as 0.2.0 reads it. A member keeps approval until they leave.
- `SetCommunity` raising the level to Approval marks every current member approved; a `Join` afterwards starts unapproved.
- Every refusal at submission is an `EntryError`, as for existing entries.

**Permissions.** `Evaluation` gains `unverified: bool`. A member is unverified when the community's level is Wait and `joined_at + 600 > now` (`joined_at` is the join entry's own time; the server also requires 600 s past the join entry's `governance_log.appended_at`, in `CommunityService::channel_permissions`, which decides both sending and what a member may publish in a call, so a backdated join gains nothing there; an app shows its countdown from `joined_at`), or Approval and they aren't approved, unless they are the owner or hold any role. An unverified member loses Send Messages, Speak, Video and Share Screen, as a timed-out member loses Send, Connect and Speak. View Channel never changes, so no encryption group changes.

**Automod matching** (`moose_core::automod`, pure): `check(rules, channel, roles, text) -> Option<&str>` returns the first matching rule's name. Text and terms are lowercased (Unicode lowercase); words are runs of letters, digits and `'`; a term without `*` matches a whole word or a whole run of words; `*` at a term's start or end matches any letters on that side. A word or run that an allow-list term matches doesn't count. Links: a link starts at each `http://` or `https://` anywhere in the text, and at each `www.` not preceded by a letter or digit (case ignored), and runs to the next space; its host runs to the first `/`, `\`, `?`, `#` or `:` after that, trailing dots dropped. A link rule matches when any link's host isn't an allowed domain or a subdomain of one. Bare names such as `example.com` aren't links ("file.txt" and "node.js" stay untouched); a fixed list of top-level labels, or a public-suffix crate, would catch more at the cost of a list to keep current or a new dependency.

**Gateway** (`gateway.proto`, request numbers 60 to 63, event 60):

- `SetReportKey { Signed key = 1; }`: a `ReportKey { bytes device_key = 1; bytes seal_key = 2; }` signed by the device key (purpose `moose.v1 report-key`). The seal key is X25519, derived as `HKDF-SHA256(device seed, info "moose.v1 report seal")`. Stored per device; any member device may publish once per connection. Refused (`MALFORMED`) unless signed by the connection's device.
- `GetReportKeys {}` → `ReportKeys { repeated Signed keys = 1; }`: the keys of the devices of everyone who has Manage Messages in any channel. Apps ask for them with each hour's tokens and never as somebody reports, so asking says nothing of a report. The reporter checks each key's signature and that its device belongs, in its own replay, to a member with Manage Messages in the reported channel; it drops any other.
- `SubmitReport { channel, message, copies, body, payment, pass }`, `ReportCopy { bytes device = 1; bytes sealed = 2; }`: over `POST /v1/sealed` alone, with no session. `payment` is one REPORT token, which any member gets, also one timed out: 10 an hour, and up to 30 where tokens ended within it. `pass` is a pass to read the channel, which shows that the reporter may. Both end as somebody is banned. It names a stored, non-control message there; `body` is at most 72 KiB, each copy at most 128 bytes, at most 50 of them, and only for moderator devices of that channel, else `NOT_PERMITTED`. Where moderators hold more than 50 devices, the reporter picks one device of each moderator first (their newest certificate), then further devices in turn, up to 50, and shows how many moderators it reached. Sent again after a lost answer it is the same bytes, and is stored once. Moderators' connections get `ReportsChanged {}`.
- `GetReports {}` → `Reports { repeated Report reports = 1; }`, `Report { uint64 id = 1; uint64 channel = 2; uint64 message = 3; uint64 created_at = 4; bytes sealed = 5; bytes sender_device = 6; uint64 epoch = 7; … bytes body = 33; }`: open reports with a copy for this device, in channels where its member holds Manage Messages at the server's head now, newest first, at most 200. `sender_device` and `epoch` are the server's record of the named message; a report goes when its message is deleted.
- `CloseReport { uint64 id = 1; }`: by a member with Manage Messages in the report's channel; deletes it for everyone and sends `ReportsChanged`. Closing a closed report answers `NOT_FOUND`.

**The sealed report** (`encryption.proto`): `ReportBody { uint64 channel = 1; uint64 message = 2; bytes sealed_message = 3; ReportReason reason = 4; string comment = 5; }`, sealed with the existing sealed box to a key made for this report (label `moose.v1 report body`), whose secret is sealed to each moderator's device (`moose.v1 report key`): so the body, which holds the message, goes once however many moderators there are. `sealed_message` is the reported message's decrypted `Sealed` exactly as stored, so any moderator can check its signature against the log. A moderator's device accepts a report as verified only when the `Sealed` verifies, the `ReportBody`'s `channel` and `message` equal the `channel` and `message` the server lists for it, the `Sealed` body's `group_id` names that channel, its device certificate's device key equals the report's `sender_device`, its body's epoch equals the report's `epoch`, and this device's replay shows its certificate's identity as a current member whose identity document lists that device, or lists it as revoked; it shows author, time and text, never the reporter. The author shown is whose device signed the message by the log, whatever account the `Sealed` names; where it names another, the moderator is told so. Otherwise it shows "This report's message couldn't be verified" with no text and no action on the message. Delete, and every action taken from a report, uses the message id in the `ReportBody`. A reporter can still name another message the same device sent in the same epoch; the moderator then sees a real message of that author's, and may delete a different one of theirs. A message stored sealed (decision record 0006) has no `sender_device`; its `Report` carries the stored `envelope` (field 30), which the moderator's device opens itself, accepting the report only when the `Sealed` matches what it opened (channel, identity, device, epoch, time and content); one it can't open shows as unconfirmed. A listing stops before such envelopes pass 4 MiB. A channel with slow mode on takes texts signed in only (`SEND_SIGNED_IN` for a sealed one) and stores them with no `sender_device` too, so their reports are checked in the same way.

### Stored data

Migration `0100_moderation.sql`:

- `report_keys (device BYTEA PRIMARY KEY, signed BYTEA NOT NULL, updated_at BIGINT NOT NULL)`. One row per device; rewritten by its device only.
- `reports (space BIGINT, id BIGSERIAL, channel BIGINT, message BIGINT, created_at BIGINT, PRIMARY KEY (space, id), FOREIGN KEY (space, message) REFERENCES messages ON DELETE CASCADE)`, `report_copies (space BIGINT, report BIGINT, device BYTEA, sealed BYTEA, PRIMARY KEY (space, report, device), FOREIGN KEY (space, report) REFERENCES reports ON DELETE CASCADE)`. `0494` adds `reports.body`. No column names the reporter. Rows go when closed, when their message is deleted, or 30 days after creation (the existing expiry task).
- A slow-mode check reads and writes one row of `slow_turns`, by its key. Size: at the target 1,000 members, reports are expected in the tens a day.

### Dependencies

No new crates or npm packages: X25519 sealing, HKDF and Ed25519 are already in `moose-core`.

## Added since

Design [0022](0022-library-and-forum-improvements.md) gives moderators more:

- **Messages that can't be opened.** Once 10 of the last 10 minutes can't be, whoever has Manage Messages is told and can remove them. Nobody can tell who sent them.
- **Sending limits.** A member may send 300 texts an hour in a channel and 2,400 in a community, a new one 100 and 1,200, counted by the server.
- **Closing a forum post,** kept by the apps.
- **Libraries.** Only who a channel lets publish can. Somebody else's version or item can be reported; Manage Messages deletes a version, and an item that has none.

## Risks and threat model

Failures without an attacker:

- A moderator with no report key published yet (never signed in since this release) gets no copy: the reporter's app says how many moderators the report reached, and says "No moderator can receive reports yet" when none.
- Automod rules change while messages are on screen: hiding follows the rules at the device's current head, so a newly added rule also hides older messages. Accepted, and it matches what a moderator expects of a newly banned word.
- Two devices of one member sending at the same moment under slow mode: the note of whose turn hasn't come is written in the message's transaction and locked until it ends, so the second waits and then sees the first's.

Threats (STRIDE):

- *Spoofing a report's message:* the reporter could invent text; moderators accept only a `Sealed` whose device signature verifies as one that the author's account lists, from the device and epoch the server recorded for the named message, so a reporter can show only a real message of that author's, sent from that device in that epoch.
- *Tampering by the server:* it can drop reports or withhold report keys (availability only); it can't read or alter a sealed copy, and a key it invents isn't signed by a moderator device the reporter's replay knows. Together with a member who reads the channel, it can make a report quoting one message of an author's show as verified for another message it lists under that author's device and epoch; alone it can only make a report show as unverified.
- *Repudiation:* a reported author can't deny a verified message. Reporters stay unknown to moderators and to the server: a report carries tokens that name nobody.
- *Information disclosure:* the server learns that a report about message N was filed, from which network address, and how many moderator devices received copies; it learns the automod terms and verification level, as it already learns channel names. Sealing the rules with the community's name key once the metadata-privacy work lands is a follow-up.
- *Denial of service:* report floods are limited by the tokens a member gets, 10 an hour, counted in the database, and to 72 KiB and 50 copies of 128 bytes each; automod rules are capped so matching stays bounded.
- *Elevation of privilege:* every new power over the community is a field on an existing log entry, checked against existing permissions (Manage Server, Manage Channels, Timeout Members); approvals can't be made by the server. Reading and closing reports is checked by the server against Manage Messages at its head.

Personal data: a report copies one message (already readable by every reader of the channel) to moderators who may not read that channel. That is the purpose of reporting, stated in the dialog ("Moderators will see this message and your reason, but not who reported it. This server's operator can see that you filed a report, but not which one."). Reports are deleted on close or after 30 days.

## Test strategy

- Core unit tests (`crates/core`): a log holding entries whose new fields break the new limits (stored by a 0.2.0 server) replays under the new rules to the same head, each such field skipped and such an approval read as a plain timeout; a log with every new field replays under rules that skip them (decoded as the 0.2.0 proto would, without the new fields) to the same head; submission refusals by `Community::check_new` for each new field (limits, unknown role or channel); replay refusal of a new entry only where the 0.2.0 rules refuse it (permission); approval marking on raising the level; `in_channel` with `unverified`; automod matching on the edge cases in R1 (whole word, wildcards, allow list, links with allowed subdomains).
- Server integration tests (`crates/server/tests`): slow mode refusal and its exemptions; verification refusal by `SendMessage` and in a call's publish sources, each including a relayed join dated early; a submitted entry breaking a new limit refused; report submission refused for non-readers, for copies to non-moderator devices, past the rate limit; closing by a non-moderator refused.
- Client engine tests (`crates/client`): a report from a reader opens at a moderator device that doesn't read the channel; a report whose message is altered, or that names another sender's message id, is marked unverified; automod hides an incoming message.
- Browser test (`web/tests`): one journey through the settings, a blocked send, slow-mode countdown, approval, and report-to-close, with axe on each screen.

## Rollout and way back

Released as one minor version; the web app comes from the server image, while desktop and Android builds update on their own. Logs replay in either order (R6). Until a community's server runs this release, slow mode and verification are stored and shown but enforced only by updated members' own apps; the app can't tell, since the server reports no version. Way back: the previous image replays logs holding the new fields, skipping them, and ignores the new tables; nothing is lost. The migration only adds.

## Steps

- S1. feat(core): moderation entries, verification in permissions, automod matching — delivers R1 rules, R2 setting, R3 — proven by core unit tests — after none — ~700 lines — way back: revert
- S2. feat(server): slow mode, verification and reports — delivers R2, R3 server side, R4 server side — proven by server integration tests — after S1 — ~600 lines — way back: revert; the migration only adds
- S3. feat(client): automod on send and receive, slow mode, reports — delivers R1, R4 engine and wasm — proven by engine tests — after S2 — ~700 lines — way back: revert
- S4. feat(web): moderation settings, report button and reports panel — delivers R1 to R4 in the app — proven by the browser test — after S3 — ~900 lines — way back: revert — worth shipping alone

## Open questions

None open: the owner delegated each to the recommended answer. Settled that way: reporters are hidden from moderators (as on comparable services, so members report without fear of retaliation); the Wait level is fixed at 10 minutes (one setting fewer; a later change can add a choice).
