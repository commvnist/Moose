---
status: accepted
date: 2026-12-25
decision-makers: project owner
---

# The Android app's own line to its server for wakes

> **Since 0.20.0 a push names the tag that woke the phone** in place of a wake token ([record 0011](0011-content-free-push-wakes.md)), and waits under it while the line is down. The app looks it up in the sealed list it keeps, without starting a page. Where it doesn't know the tag, it says that something came, and not where. A push of the kind "ending" asks to open the app, before the last tags it left run out.

## Context and Problem Statement

Record 0011 has the home send each wake as Web Push. On Android that needs a second app, such as ntfy, that holds the connection. People had to install it, open it once and come back, and many stopped there: their phone stayed silent while Moose was closed.

## Decision Drivers

1. Notifications work with nothing else to install.
2. No Google service, no account anywhere, nothing new to set up on a server (record 0011).
3. Nobody learns more than today.
4. A day's battery isn't what people notice.

## Considered Options

1. The app keeps a connection of its own to its server.
2. A distributor app stays needed.
3. FCM through a gateway the project runs.
4. The app asks its server every quarter of an hour.

## Decision Outcome

Chosen option: 1, with 2 kept as a choice in Settings. Whoever uses a distributor today keeps it.

The home sends the same pushes as before, 64 bytes encrypted to the phone (record 0011), but holds them for the phone instead of posting them to a push service: `push_waiting` has at most the newest of each kind for a place, for a day. The phone opens `GET /v1/push/listen`, on which the server writes them as they come, and says with `POST /v1/push/heard` which it has. The token for this line opens nothing else and names no account. It ends with the sign-in it was made in, and belongs to one account: a line that has an account can't be given to another, so whoever gets hold of a token can't put themselves in the phone's place.

On the phone a foreground service of the type `remoteMessaging` holds the line, in the process that has no WebView. Android asks for a notification while it runs, which people can hide. The server writes a sign of life every one to four minutes. The phone picks how often by what its network lets live. A server that says more than notifications need is left alone for five minutes, then longer. Where no line has opened for three hours though there was a network, the phone says once that notifications have stopped: a private server whose link was changed, say, lets it in again only once the app is opened.

### Consequences

- Good: one switch, no other app, and no third party that sees when a phone is woken.
- Good: a push that came while the phone was away waits for it.
- Bad: Android keeps the line through a night's sleep only where the person lets the app run unhindered. The app asks once. Without it messages may come late.
- Bad: some makers' phones end such services all the same. The app then says that notifications have stopped.
- Bad: each phone with notifications on is one more open connection at its server, as an open app is.
- Bad: the server learns when the phone is reachable, also while the app is closed, and from which network address. The push service knew that before, where it was another's.

### Confirmation

Server tests with two processes, a line that breaks, wrong tokens and an ended sign-in; the app's line against a scripted server; a run on emulators with Android 15 and 17: asleep, after a restart, and with the network changed.

## Pros and Cons of the Options

- Option 3 was turned down in record 0011: a Google service, and one gateway for everybody's servers.
- Option 4 brings messages up to 15 minutes late and wakes the phone more often than a line that rests.
