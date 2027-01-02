---
status: superseded
date: 2026-12-25
decision-makers: project owner
---

# Getting an account back through friends

> **Removed since 0.19.0.** Getting an account back through friends was much delicate code for a rare case, and it is gone. An account comes back by another device that is signed in, the password or the recovery key, and the app asks now and then whether the key is still at hand. What follows is how it was.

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
- **Asking.** A new device makes a one-time key and a code of 24 characters. The person reads the code to each friend, who types it, never compares it. The app refuses to help for a written message. The code has two parts, and neither has to stay secret for the account to be safe:

  - *Which device* (80 bits) is a hash of the request: its id, the device's key, the time the device began to ask, and the account's address. The friend's app works it out for each request the home shows, and takes the one it fits. What the friend passes on is sealed to the key that went into the hash. So whoever knows the code can't have a request of their own answered with it, and the home can't put another key, id or time in its place. Another request with the same code takes about 2^80 tries for an even chance, and proportionally fewer for a smaller one. As an address is known long before, somebody could try ahead of time, so each try is made slow (Argon2id, one pass over 2 MiB).
  - *From friends, not from the server* (40 bits) is a random word. What friends pass on is also sealed under it, so the new device knows that it comes from who was told the code. Without it the home alone could give the returning person an account of its own making.

  The word masks the first part, so a slip anywhere in the code makes it fit nothing, at once and not after 7 days. The device takes the time from the home, as its own clock may be wrong. The account's identity key isn't in the hash: the new device doesn't know it, and a home that told it would tell anybody which names exist. The friend's app seals the identity key it knows together with its part.
- **What the home could test a guess of the word against.** Nothing without the person. The request it gets has the id, key, time and name, which are drawn before the word. A friend's yes depends only on whether the request it shows is the real one. What a friend passes on is sealed to the device's key too, which the home doesn't have, and is always equally long. The tie in the friend's own lists is encrypted there. That leaves offering the device something of its own. The device tries an offer by itself when it asks what came of its request, which is each minute while its page is open. It takes one part for each of five friends, and notes each part that doesn't fit, whatever else is in the offer: the home can also put its own beside one that a friend passed on. After more than 5 different ones it stops for good and says why, over a reload too; all tabs count together. An honest home doesn't get there, as each of at most five friends passes on once. So the home has at most 10 guesses, 5 and those of one last offer, a chance of 10 in 2^40. The device also ends its request by its own clock after 30 days, also where the home doesn't say that they are over. They begin when the home or the device says the request was made, whichever is later, as the device's clock may be behind and be set right meanwhile. A home that names a later time makes it last longer, but until then friends' apps refuse it, and the count of parts that don't fit still holds.
- **Two waits of 7 days.** The home tells every device of the account at the first yes, and gives nothing for 7 days. Each friend's app writes to the person at once in the chat of the two, whatever the home answers, and waits 7 days by itself from then. Before it passes anything on it reads that chat and the account's own lists anew. If the account wrote since the request was made, or since the yes where the device claims a later time, if it couldn't be told, or if the chat or some of the lists can't be read, the friend is asked first, about each of these by itself. Until then the friend's app says that they are helping, and they can take it back. So a home that hides its notice and skips its wait still meets the friends'. Each yes is an entry of its own in the lists: taken back on one device, it is over on all, whatever another that slept writes later. A device that slept learns of it from the friend's own server, which can keep it back: the lists show a copy older than one the device saw, but not that there is a newer one it never saw. Then only the person's home still holds the share back, as it heard of the "no" too. Where both servers are against the friend, or are the same one, a yes taken back can still be carried out by another device of theirs.
- **What a friend's app takes from the home.** It decides by its own clock, its own lists and what it reads itself. What the home says can only keep the friend from helping:

  | The home says | A lie | What the app does |
  |---|---|---|
  | when the request was made | younger, so that "that isn't me" doesn't count | the code doesn't fit; and no time later than the yes counts. More than 10 minutes ahead of this device's clock, the app stops: one of the two is wrong |
  | the request's id and key | another device's | the code doesn't fit |
  | the set, the place in it, the sealed key and part | another's | they don't open |
  | nobody chose this friend, or no request is there | keeps the friend from helping | says so, and to stop if the code doesn't fit twice |
  | when it will pass parts on | sooner | isn't read: the friend's own 7 days count |
  | it has the yes, or the part | though it lost it | nothing more; the person sees who said yes, and asks again |
  | the request is over (404 with its code) | though it isn't | the yes ends, and nothing is passed on |
  | 401, 403, 405, 429, 5xx, another 404, or nothing for 10 seconds | keeps the friend waiting | the yes stays for 31 days and is tried again; other friends' requests aren't held up |
  | a great many requests | keeps the app busy | it looks through the newest 64, one at a time, and says that there were more. An honest home has at most 55 |
  | two friends hear of different requests | has them help another device | the code fits one device's request alone |

  Not a lie of the home: whoever holds a device may claim an earlier or later time. So the app looks at what was written since the yes at least.

  A friend's own 7 days are only as good as their device's clock. One that is behind the request by more than 10 minutes is noticed. One that is behind by less than the request is old, and is set right later, makes the friend's wait that much shorter; so does one that is set ahead after the yes. The home's wait doesn't depend on it.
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
  | may be used again | only new ones | as before | goes on with the time it had left, or more: at most 7 days, if the server was off meanwhile too | the same |
  | is deleted | go | goes | goes | go |
  | moved away, or changed its address | end | goes | goes | the one that it was given stays |
  | came here from elsewhere | none before | must be chosen here | none | none |
  | has new keys | end | goes | goes | the one that it was given stays |
  | has a new recovery key, also by a document that another server passed on | end | goes | goes | go |
  | has no password, or no device signed in | go on | stays | goes on | wait for the next sign-in |
  | owns the community | go on | stays | goes on | as for everybody |
  | is put back from a backup by `moose restore`, or from a copy of the disk once `moose restored yes` was said | end | as in the backup | has 7 days again | the one that it was given stays, if it is in the backup |
  | was served by 0.15.2 for a while | end if it was signed in to, changed its keys, or is suspended by then; one that was suspended and let in again meanwhile has no trace, and they go on, longer by that time | goes if its keys changed | has that time added | are put right at the next start |

- **What ends it.** Any device of the account presses "Stop it", somebody signs in, a friend is taken out, friends are chosen anew, the recovery key or the account's keys change, or 30 days go by. That ends every request there is, answered or not, and the home takes none made earlier: a device says when it began to ask. One that says a later time is a new request, with a new code, new answers and new 7 days, and none is taken from the future. A friend's app takes no code that ends before its 7 days would.
- **While a new device can't reach the home** its request and code stand, and it asks again. It makes no other request before the person stops this one.
- **While the server is off,** or runs a version that knows nothing of this, nobody can stop a request or a friend's removal. The 7 days are longer by that time.
- **Once enough parts were passed on** the new device can have the recovery key. The notice of it can't be put off. It names the friends who said yes, as far as the account's lists know them, and choosing friends again names them too. It leads to a new recovery key and new keys. It stays however long nobody answers, until the recovery key is replaced or, on each device by itself, the person says that it was them. Who lacks the recovery key can't replace it: the app says to look for it, and else to ask the friends themselves from a new device.
- **When a part is bad,** the new device says how many don't fit the code, before it asks for a password, and asks the home again, so that another friend can help. If the others are enough, it goes on. It can't say whose it was: the home doesn't know the friends' names, and to the device they are places in the set until it has the account. Each friend passes on once for a request, also after taking the yes back. So a chosen friend who wasn't told the code can waste their own part, and no more. It can also stop asking or sign in another way at any time.
- **What the home tells whoever asks.** Until a friend said yes, the answer comes from the words of the request alone, and the request goes to one inbox, whatever the name. The account is looked at only afterwards, by one task that takes these in turn. What friends' apps send is likewise first looked up by a secret that only they have. What is done for one account and not for another still keeps the server a little busier, so each answer goes out at the end of a step of 100 ms. So the answer never depends on whether a name is taken or has friends chosen, and its time doesn't while the server keeps up. On a server so busy that answers take longer than a step, many measurements could still show it. A request that ended before a friend said yes, or that was made before the friends were chosen, isn't said to be over either: the friends' apps then don't find its code, and the page says to stop asking and ask again.
- **Whose account it is.** The new device goes on only with the account that a majority of those who know the code's word name. Where they name different ones, it says so.
- **Who gets what.**

  | Who | The account | What stands in the way | What else they can do |
  |---|---|---|---|
  | a stranger | no | no friend helps without a code | ask. From fewer than 50 networks (a provider's block of addresses each) that takes no place of the only request from another network. From more, it can push one out until its device asks again, which it does each minute while its page is open |
  | somebody who overheard the code | no | *which device* | nothing alone |
  | one friend | no | *which device*; one part opens nothing | not help, or pass on something wrong, once |
  | most friends | after 7 days | the account's devices are told and stop it | |
  | the home | no, unless most friends use its website or have passwords there that can be guessed | *which device*; the parts are sealed to the friends | keep friends from helping; hide its own notices |
  | the home, where the person asks on its own website | after 7 days | nothing but the friends: a false page shows the code of another device | |
  | whoever runs the server that most friends use | like most friends, if these use its website or have passwords there that can be guessed | the same as for them; the app says so when they are chosen | |
  | the home and somebody who was told or overheard the code | no | *which device* | give the returning person a false account: nothing is left of *from friends, not from the server* |
  | the home and one friend | no | *which device*; one part opens nothing | the same |
  | the home and most friends | at once | nothing | |
  | a thief with a device that is signed in | no more than the device has | friends help only a new device, by the code | stop requests; take the friends out after 7 days |
  | whoever has the new device while it asks | once friends helped it | the person stops it from another device, or the friends take it back | |

  The app for computers and Android doesn't take its pages from the home. The page that asks says to use it.
- **Afterwards.** The new device signs in with the recovery key, replaces it, then changes the account's keys, which signs every other device out. If it stops in between, the app says so until that is done.
- **What ends a set.** New keys, a new recovery key or another address. The app then asks to choose again. A friend who comes to run the server, or changes their keys, still counts until the person chooses again: the app says that too.
- **Taking somebody out** without the recovery key takes 7 days, is told to the other devices, and any of them can undo it. Whoever isn't trusted any more may have worked with who runs the server, so the app then makes a new recovery key and new keys.

### Consequences

- Good: an account can come back without its recovery key.
- Bad: most of the chosen friends can take the account: after 7 days if nobody stops it, and at once together with whoever runs the home server. Nothing technical can tell them from friends who help.
- Bad: whoever runs the home server can take it alone where most of these friends use that server's website, which could give them a changed app, or have passwords there that can be guessed. The app marks friends of the same server, and warns where a majority of those chosen share any one server. It doesn't refuse them, as for many people that is the only server their friends use.
- Bad: whoever runs the home server can take it alone where the person asks for it on that server's website.
- Bad: a home that also keeps the chats between the person and the friends can hide that it is happening.
- Bad: a friend, or whoever else heard the code, can, together with whoever runs the home server, give the returning person an account they made up. Comparing safety numbers with another friend afterwards shows it.
- Bad: once the parts are handed out, only who still has the recovery key, or a device that does, can replace it. Who has neither can ask the friends in turn, but a sign-in of whoever took the key ends that too.
- Bad: a stolen device that is still signed in can stop requests, and take the friends out after 7 days if the person is signed in nowhere else.
- Bad: copies of the account's lists or messages made before still open with the old recovery key. Someone who kept it can also dispute the new keys (record 0002, item 10).

### Confirmation

- Core tests: every majority opens the recovery key and names its account, the code of a request worked out by other programs; it fits no other id, key, time or address, and with a slip in any place it fits nothing; a home that wasn't told the code makes up no account, and has one guess each time; nothing smaller does, one wrong part among five doesn't stop it, and parts of another account, request or place don't open.
- Server tests: nothing is given before the 7 days, to which the time is added that the server didn't run, without a majority, while the account is suspended, to a request from before that or from before a backup was put back, or after a stop, a sign-in or a change of keys; thousands of calls in random order never have an account given without 7 days in which every device was told, or to a request made before the friends or the keys were what they are; the same steps with a name nobody has, an account without friends chosen and one with them give the same answers, whatever is asked in which order and at what times, and as soon, in a crowd of 55 and while the account is busy; once enough parts are passed on every device is told until the recovery key is replaced; a flood from a few networks takes no place of a request from another, and one from more than there are places not while its device asks again; a friend passes on once for a request, also after taking the yes back; a request from the future is told so, whatever the name; answers need the friend's own key; somebody who knows the code and asks themselves isn't given the account by an honest home; a set needs the recovery key.
- App tests: somebody else's request with the code that was overheard, shown first or alone, and the real one with another id, key or time; a great many requests; nothing the home gets depends on the word, the device stops after more than 5 parts that don't fit, also where the home puts them beside a friend's own, and one friend's wrong part ends nothing and asks for no password; a request ends after 30 days though the home doesn't say so; a server that a majority of those chosen share is named; a wrong clock on either side; a request that a home or a device calls younger than it is, a yes taken back on one device while another slept, a home that runs an older version for a while; each doubt of a friend's app is asked about by itself; a bad part, or a recovery key replaced since, leaves room for another friend, over a reload too; what a friend wrote counts from the request on.
- Browser test, two homes: the whole way, a stop, a swapped key, another device's request beside the real one, a home that skips its wait, answers that are lost, an account that writes while a friend's app is closed, a chat that can't be read, a device that is opened again, cut off or refused at each request of the way back, and the lost device signed out.
