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
- **Asking.** A new device makes a one-time key and a code of 16 random characters. The person reads the code to each friend, who types it, never compares it. The home doesn't have the code. It gets a proof made of the code, the key, the account and the time the device began to ask, by which the friend's app finds the request, so the home can't put another key or time in its place. The device takes that time from the home, as its own clock may be wrong. The app refuses to help for a written message.
- **Two waits of 7 days.** The home tells every device of the account at the first yes, and gives nothing for 7 days. Each friend's app writes to the person at once in the chat of the two, whatever the home answers, and waits 7 days by itself from then. Before it passes anything on it reads that chat and the account's own lists anew. If the account wrote since the request was made, or since the yes where the device claims a later time, if it couldn't be told, or if the chat or some of the lists can't be read, the friend is asked first, about each of these by itself. Until then the friend's app says that they are helping, and they can take it back. So a home that hides its notice and skips its wait still meets the friends'. Each yes is an entry of its own in the lists: taken back on one device, it is over on all, whatever another that slept writes later.
- **What a friend's app takes from the home.** It decides by its own clock, its own lists and what it reads itself. What the home says can only keep the friend from helping:

  | The home says | A lie | What the app does |
  |---|---|---|
  | when the request was made | younger, so that "that isn't me" doesn't count | the code doesn't fit; and no time later than the yes counts |
  | the request's id, key and proof | another device's | the code doesn't fit |
  | the set, the place in it, the sealed key and part | another's | they don't open |
  | nobody chose this friend, or no request is there | keeps the friend from helping | says so, and to stop if the code doesn't fit twice |
  | when it will pass parts on | sooner | isn't read: the friend's own 7 days count |
  | it has the yes, or the part | though it lost it | nothing more; the person sees who said yes, and asks again |
  | the request is over (404 with its code) | though it isn't | the yes ends, and nothing is passed on |
  | 401, 403, 405, 429, 5xx, another 404, or nothing for 10 seconds | keeps the friend waiting | the yes stays for 31 days and is tried again; other friends' requests aren't held up |
  | two friends hear of different requests | has them help another device | the code fits one device's request alone |

  Not a lie of the home: whoever holds a device may claim an earlier or later time. So the app looks at what was written since the yes at least.
- **What becomes of a request.** It belongs to the set and the recovery key it was made for, and is in one of four states, which one function changes by a table of the steps there are, together with what the account's devices are told of that step.

  | From | To | When | The account's devices |
  |---|---|---|---|
  | asked | waiting | a first friend says yes; the 7 days begin | are told |
  | waiting | waiting | another friend says yes; the 7 days stay as they are | are told again |
  | waiting | asked | every friend took their yes back; the next one begins new 7 days | the notice goes |
  | waiting | given | the 7 days are over and enough parts were passed on | are told, before the new device can have any part |
  | waiting, given | ended | see below; and once every friend took their yes back after it was given | the notice that it can be stopped goes, the one that it was given stays |

- **Its person can be told and can stop it.** That is one condition, which each step to "waiting" and "given" checks: the set was made for the keys, the recovery key and the address that the account has now, and the account isn't suspended. That no device is signed in doesn't count, as the person may have lost them all; the friends' apps tell them too.

  | The account | Requests | The set | A removal under way | Notices |
  |---|---|---|---|---|
  | is suspended | end; none is taken | stays, unused | stands still | those that it was given, and that the friends were changed, stay |
  | may be used again | only new ones | as before | goes on with the time it had left | the same |
  | is deleted | go | goes | goes | go |
  | moved away, or changed its address | end | goes | goes | the one that it was given stays |
  | came here from elsewhere | none before | must be chosen here | none | none |
  | has new keys | end | goes | goes | the one that it was given stays |
  | has a new recovery key, also by a document that another server passed on | end | goes | goes | go |
  | has no password, or no device signed in | go on | stays | goes on | wait for the next sign-in |
  | owns the community | go on | stays | goes on | as for everybody |
  | is put back from a backup | end | as in the backup | has 7 days again | the one that it was given stays, if it is in the backup |
  | was served by 0.15.2 for a while | end if it was suspended, signed in to or changed its keys | goes if its keys changed | has that time added | are put right at the next start |

- **What ends it.** Any device of the account presses "Stop it", somebody signs in, a friend is taken out, friends are chosen anew, the recovery key or the account's keys change, or 30 days go by. That ends every request there is, answered or not, and the home takes none made earlier: a device says when it began to ask. One that says a later time is a new request, with a new code, new answers and new 7 days, and none is taken from the future. A friend's app takes no code that ends before its 7 days would.
- **While a new device can't reach the home** its request and code stand, and it asks again. It makes no other request before the person stops this one.
- **While the server is off,** or runs a version that knows nothing of this, nobody can stop a request or a friend's removal. The 7 days are longer by that time.
- **Once enough parts were passed on** the new device can have the recovery key. The notice of it can't be put off. It names the friends who said yes, as far as the account's lists know them, and choosing friends again names them too. It leads to a new recovery key and new keys. It stays however long nobody answers, until the recovery key is replaced or, on each device by itself, the person says that it was them. Who lacks the recovery key can't replace it: the app says to look for it, and else to ask the friends themselves from a new device.
- **When a part is bad,** the new device drops what it was given and asks the home again, so that another friend can help. It can also stop asking or sign in another way at any time.
- **What the home tells whoever asks.** Until a friend said yes, the answer comes from the words of the request alone, and the request goes to one inbox, whatever the name. The account is looked at only afterwards, by one task that takes these in turn. What friends' apps send is likewise first looked up by a secret that only they have. What is done for one account and not for another still keeps the server a little busier, so each answer goes out at the end of a step of 100 ms. So the answer never depends on whether a name is taken or has friends chosen, and its time doesn't while the server keeps up. On a server so busy that answers take longer than a step, many measurements could still show it. A request that ended before a friend said yes, or that was made before the friends were chosen, isn't said to be over either: the friends' apps then don't find its code, and the page says to stop asking and ask again.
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
- Bad: once the parts are handed out, only who still has the recovery key, or a device that does, can replace it. Who has neither can ask the friends in turn, but a sign-in of whoever took the key ends that too.
- Bad: a stolen device that is still signed in can stop requests, and take the friends out after 7 days if the person is signed in nowhere else.
- Bad: copies of the account's lists or messages made before still open with the old recovery key. Someone who kept it can also dispute the new keys (record 0002, item 10).

### Confirmation

- Core tests: every majority opens the recovery key and names its account, a home without the code makes up no account, nothing smaller does, one wrong part among five doesn't stop it, and parts of another account, request or place don't open.
- Server tests: nothing is given before the 7 days, to which the time is added that the server didn't run, without a majority, while the account is suspended, to a request from before that or from before a backup was put back, or after a stop, a sign-in or a change of keys; thousands of calls in random order never have an account given without 7 days in which every device was told, or to a request made before the friends or the keys were what they are; the same steps with a name nobody has, an account without friends chosen and one with them give the same answers, whatever is asked in which order and at what times, and as soon, in a crowd of 55 and while the account is busy; once enough parts are passed on every device is told until the recovery key is replaced; a flood of requests from one network, or many, doesn't keep a real one out; answers need the friend's own key; a set needs the recovery key.
- App tests: a request that a home or a device calls younger than it is, a yes taken back on one device while another slept, a home that runs an older version for a while; each doubt of a friend's app is asked about by itself; a bad part, or a recovery key replaced since, leaves room for another friend, over a reload too; what a friend wrote counts from the request on.
- Browser test, two homes: the whole way, a stop, a swapped key, a home that skips its wait, answers that are lost, an account that writes while a friend's app is closed, a chat that can't be read, a device that is opened again, cut off or refused at each request of the way back, and the lost device signed out.
