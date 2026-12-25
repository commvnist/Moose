---
status: accepted
date: 2026-12-25
decision-makers: Nick (project owner)
---

# Getting an account back through friends

## Context and Problem Statement

Whoever loses their password, their devices and their recovery key has lost their account: nobody holds anything that opens it (record 0002, item 1). Many people never save the recovery key. Friends could vouch for them, but friends can be fooled, and the server that would carry their word is run by somebody.

## Decision Drivers

- D1. Whoever runs the home server, alone or together with one friend, gets nothing from what it stores and passes on.
- D2. The person sees an attempt in time, and any device of theirs ends it.
- D3. Friends keep nothing and learn nothing until they help.
- D4. No new way to sign in, and nothing changes for who doesn't set it up.

## Considered Options

1. Friends hold parts of the recovery key, and most of them together give it back.
2. The home server gives the account to whoever friends vouch for.
3. A support contact or an e-mail address.
4. Nothing beyond the recovery key.

## Decision Outcome

Option 1. With option 2 the server decides, and it can't open the account's lists anyway. Option 3 gives whoever has the mailbox the account. Option 4 stays the default. This amends record 0002, item 1: the recovery key is shown only on the device that made it, or on one that friends gave it back to, which replaces it at once.

- **Who and how many.** 3 to 5 friends whose safety number was checked; a majority of them must agree. 3 friends, of whom 2 are enough, are possible only where the person owns the home server's community and says that nobody else has access to the server. The app leaves out who owns or administers that community, and says never to choose anyone who runs the server, as it can't know everybody who does.
- **What the home keeps.** Each friend has a random key, sealed to their identity key. The recovery key is sealed under each smallest majority of those keys. A friend finds their part by a token that only the two of them can make, so the rows don't name the friends. The recovery key signs the whole set, and signs when somebody is taken out at once.
- **Asking.** A new device makes a one-time key and a code of 16 random characters. The person reads the code to each friend, who types it, never compares it. The home doesn't have the code. It gets a proof made of the code, the key and the account, by which the friend's app finds the request, so the home can't put another key in its place. The app refuses to help for a written message.
- **Two waits of 7 days.** The home tells every device of the account at the first yes, and gives nothing for 7 days. Each friend's app writes to the person at once in the chat of the two, whatever the home answers, and waits 7 days by itself from then. Before it passes anything on it reads that chat and the account's own lists anew. If the account wrote meanwhile, if it couldn't be told, or if the chat can't be read, the friend is asked first. So a home that hides its notice and skips its wait still meets the friends'.
- **What ends it.** Any device of the account presses "Stop it", somebody signs in, the set is changed, or 30 days go by.
- **Whose account it is.** Each friend's app passes on the identity key it knows the person by with its part, sealed so that only who has the code can make or open it. The new device goes on only with the account that a majority names. Without that, a home alone could give the returning person an account of its own making, with false friends in it.
- **Afterwards.** The new device signs in with the recovery key, replaces it, then changes the account's keys, which signs every other device out. If it stops in between, the app says so until that is done.
- **What ends a set.** New keys, a new recovery key or another address. The app then asks to choose again. A friend who comes to run the server, or changes their keys, still counts until the person chooses again: the app says that too.
- **Taking somebody out** without the recovery key takes 7 days, is told to the other devices, and any of them can undo it. Whoever isn't trusted any more may have worked with who runs the server, so the app then makes a new recovery key and new keys.

### Consequences

- Good: an account can come back without its recovery key.
- Bad: most of the chosen friends, together with whoever runs the home server, can take the account. Nothing technical can tell them from friends who help.
- Bad: whoever runs the home server can take it alone where most of these friends use that server's website, which could give them a changed app, or have passwords there that can be guessed. The app marks friends of the same server.
- Bad: a home that also keeps the chats between the person and the friends can hide that it is happening.
- Bad: a friend who was told the code can, together with whoever runs the home server, give the returning person an account they made up. Comparing safety numbers with another friend afterwards shows it.
- Bad: a stolen device that is still signed in can stop requests, and take the friends out after 7 days if the person is signed in nowhere else.
- Bad: copies of the account's lists or messages made before still open with the old recovery key. Someone who kept it can also dispute the new keys (record 0002, item 10).

### Confirmation

- Core tests: every majority opens the recovery key and names its account, a home without the code makes up no account, nothing smaller does, one wrong part among five doesn't stop it, and parts of another account, request or place don't open.
- Server tests: nothing is given before the 7 days, without a majority, or after a stop, a sign-in or a change of keys; a name nobody has answers like any other; a flood of requests from one network, or many, doesn't keep a real one out; answers need the friend's own key; a set needs the recovery key.
- Browser test, two homes: the whole way, a stop, a swapped key, a home that skips its wait, answers that are lost, an account that writes while a friend's app is closed, a chat that can't be read, a device that stops between the new recovery key and the new keys, and the lost device signed out.
