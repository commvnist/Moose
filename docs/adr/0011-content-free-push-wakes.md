---
status: accepted
date: 2026-12-15
decision-makers: Nick (project owner; 2026-12-15: "Go with your recommendation")
---

# Content-free push wakes: Web Push from the home, woken by other servers with per-server tokens

> **An account belongs to one server since 0.19.0.** A server wakes only devices of its own accounts, and takes no wakes from others: `POST /v1/push/wake` is gone ([record 0025](0025-an-account-belongs-to-one-server.md)). What follows on other servers is how it was.

> **Devices are woken by tags since 0.20.0.** A device no longer tells its server what it wants to hear of (`SetWake`), no token stands for a space, and a text no longer names whom it mentions. The apps of a community or conversation work out the same 16-byte numbers from keys the server doesn't have, one for each channel, thread, member and role and each four weeks. A device leaves those it wants to be woken by (`SetTags`), and whoever writes names those of the text (`WakeTags`). In the community that goes without a name, some seconds after the text, paid with a token whose class says how far it may wake: WAKE_HERE for texts, MENTION for people and roles anyone may mention, MENTION_ALL for everyone. So the server learns no level, channel, thread or mention, and driver 3 holds again but for this: it knows whose device left a tag, so it sees whom a text wakes, and which devices are woken together. What follows on tokens, levels and `Wake` is how it was.

## Status and changes

- 2027-01-01: a device's wake also names the channels it chose a level for and the threads it follows or not (design 0022), so that the same notifies with the app closed. This gives up part of driver 3: a community server learns these choices. Threads followed only because the member wrote in them are not told, as that would undo record 0006; with the app closed their replies wake a device only once its member turned that on for the thread. Closing or solving a forum post is sent quiet and wakes nobody; the server takes other headlines, such as a library's new version, for replies.
- 2026-12-25: the Android app can keep a line of its own to its home for the same pushes, and new set-ups do (record 0018). A UnifiedPush app stays a choice.
- 2026-12-24: the Android app's half is built (0.11), as Web Push to a UnifiedPush app the person installs, such as ntfy. There is no FCM fallback: a phone without such an app is notified only while Moose is open. A home sends pushes only to public addresses over HTTPS.

## Context and Problem Statement

A device learns of a message only while it holds a gateway connection to the server that stores it. A phone with the app closed, or a browser with no Moose tab, learns of a direct message or a mention only when it is next opened. Record 0001 (item 13) planned "content-free wake-up pushes through FCM, with UnifiedPush as an option", and design 0001 names a `push` module owning `push_targets`, but neither says which server sends a push or how a server that isn't the device's home reaches it.

This supersedes record 0001 item 13 in part: the Android app's push is Web Push to a UnifiedPush distributor, and FCM becomes a later fallback for phones without one; the rest of item 13 (content-free wakes) stands.

The owner asked for push notifications on 2026-12-15, and the request asked that they be privacy-preserving and self-hostable without Google where possible. The choice fixes stored data (subscriptions, tokens, wake rows), a server-to-server request every server will answer, and what every push service learns, so it is expensive to reverse.

Facts the options meet:

- A browser's push subscription (`PushManager.subscribe`) belongs to one origin's service worker and accepts pushes signed by one VAPID key (RFC 8292); Chrome refuses subscriptions without a key. The app's keys live only at the home's origin (design 0001), so the subscription is the home's.
- UnifiedPush distributors (ntfy and others) accept the same Web Push requests (RFC 8030 with RFC 8291 encryption) at a URL the distributor gives each app.
- Messages for a device are stored at many servers: the servers of the communities and conversations it is in, which it reaches directly.

## Decision Drivers

1. **Wakes reach devices with the app closed** for direct messages and mentions, from any server.
2. **The push service learns nothing but timing**: no content, sender or kind it can read.
3. **Servers learn little:** no server learns more about a person than it already knows, beyond the fact of a wake.
4. **Self-hostable with no third-party account** (the request; the owner's ease-of-setup rule).
5. **Reuse when well supported and not weakening security** (owner's rule, 2026-12-09).

## Considered Options

1. Web Push from the home, with wakes from other servers by per-server tokens.
2. Each server sends Web Push to the device directly.
3. FCM for every platform, through a gateway the publisher runs.
4. No push: notifications only while the app runs.
5. The home wakes its devices from the conversation copies it keeps, and other servers only for communities.

## Decision Outcome

Chosen option: 1, because it is the only one that reaches browsers at all (driver 1), keeps the endpoint that identifies the device to its push service on one server the person chose (driver 3, for the endpoint; mention hints fall short of it, see Consequences), and needs no account anywhere (driver 4).

The home keeps each device's Web Push subscription, made with the home's VAPID key, tied to the device's account session. For each server the device uses, it asks its home for a random token and gives it to that server with the level it wants (every message, or mentions only), and since 2027-01-01 the channels and threads chosen apart from that. When a stored message should wake the device, that server posts the token to the home, which sends one push encrypted to the device (RFC 8291) and padded to a fixed size, naming only the token's id and the kind of wake. The device maps the token id to a server itself, so the home is never told server names, though it sees each wake's network address. A conversation the device reaches through its home has its wake registration relayed to the hub like its other requests. The sender names the members and roles a message mentions to its server, in the clear, since the server must choose whom to wake; the server neither stores nor logs them, but it learns who every message mentions. From 0.9 to 0.13 it also learned who sent each message that mentions anyone, and kept it with the message; since 0.14 a community text shows an anonymous token for its mentions instead (record 0006).

### Consequences

- Good: works with every browser's push service and every UnifiedPush distributor; nothing to sign up for; no content or sender leaves the devices; a lost token wakes one device at most once each 30 seconds.
- Good: FCM can be added later for the Android app as one more endpoint behind a gateway, without changing servers.
- Bad: the home learns when its account's devices are woken, and from which network address. A community server learns which members and roles each message mentions, for every message, whether or not those members turned notifications on: more than the wakes alone reveal. It also learns which channels and threads a device chose, where that device has notifications with the app closed on. Since 0.14 it doesn't learn who sent them in a community's channels, but for slow mode and older apps (record 0006), and so can't leave out the sender's own devices when it wakes everyone.
- Bad: a home that is down delays no messages but silences pushes from every server until it is back.
- Reversing: the tables and the gateway request are additive; dropping them stops pushes and loses nothing else.

### Confirmation

Server integration tests with a stand-in push service that decrypts what it receives with the device's keys; RFC 8291's Appendix A example as a unit test.

## Pros and Cons of the Options

### 1. Web Push from the home, woken by tokens

- Good, drivers 1, 2, 4 as above.
- Good, driver 3: the endpoint stays at the home; servers hold only an unlinkable token per device.
- Bad, driver 3: the server that stores a message learns which members and roles it mentions, for every message (mention hints).
- Bad: one more request between servers (`POST /v1/push/wake`), authenticated by the token alone.

### 2. Each server pushes directly

- Bad, driver 1: browsers accept pushes signed only by the key the subscription was made with, which only the home holds.
- Bad, driver 3: every server would hold the endpoint, which links the device across servers.

### 3. FCM through a publisher gateway

- Good, driver 1 on Android phones without a distributor.
- Bad, driver 4: needs the publisher's Firebase project and gateway, through which every self-hosted server's pushes pass; Google sees every device's timing.
- Bad: does nothing for browsers.

### 5. Wakes from the home's conversation copies

- Good, driver 3: the hub learns nothing; no token for conversations.
- Bad: communities need tokens anyway, so two paths to keep right instead of one.

### 4. No push

- Bad, driver 1.
- Good: nothing new is learned by anyone.

## More Information

Reopened if browsers start accepting pushes without a VAPID key per origin (option 2 becomes possible), if UnifiedPush stops accepting RFC 8030 requests, if a channel gains a secret shared by its members, stable across epochs and unknown to the server (mention hints could then be tags only the named member's registration matches), or when sealed sender and hidden membership (record 0006) land: the server then can't tell the sender's devices apart or check the sender's Mention @everyone right, and wake rows keyed by device record membership that record means to hide. Plan: docs/design/0011-notifications-mentions-and-unread.md.
