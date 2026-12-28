# The keys of a call

- **Status:** built; takes the place of "The call's group" and "Keys, in RFC 9605 §5.2's shape" in design 0001
- **Date:** 2026-12-28

## Why no group

A call used to have an MLS group of the devices in it. A group is one state that all share: every member can change it for everybody, and nobody can check all of what a member hands to the others. So one changed app could take the sound from everyone, and each repair of that left another way. Here nobody shares anything. **Each device makes its own frame key and gives it to each device that may hear it.** Somebody else can make it change its key, by coming and going, as often as the rules below let one member.

Between two devices nothing is an event that has to arrive. The giver G has a state for the listener L (which of its keys L is to hold), and says the newest of it until L confirms it. So whatever is lost, doubled, late or played back, the next time it is said puts it right.

What is lost: there is no list of the call's devices that all have agreed on. A changed app can give its own key to some and not to others; those are told that they can't hear it. It can't do that to anybody else's.

## Rules

*Who gets my key.* A device to which all of this applies: my own replay of the log gives its member View Channel and Connect on the channel and lists the device; LiveKit lists it in the room, as my app sees the room; it asked me, with a signature by its device key. One the log allows and the room doesn't list gets nothing. One the room lists and the log doesn't allow gets nothing and is named on the screen.

*When my key changes.*

1. **Somebody who has it lost the right to.** At once, whatever else is under way: my app sends nothing more under the old key, nor under a next one given out already, also where somebody hears nothing for a moment. The others are given the new key in the same step. All other devices of that member lose it in the same change and come back as in 2, by that member's own allowance: else one member with many devices could have them taken off one by one, and each would cost everybody a moment.
2. **Somebody comes who hasn't got it.** They get only a key under which nothing was sent before. It is given to all, and my app goes over to it once everyone who hears it now has confirmed it, no sooner than 0.2 seconds after it was made, and no later than 2 seconds after the server took it, or 4 after it was made. So nobody misses anything on a line with up to 0.9 seconds each way, the slowest that was tried, and nobody can hold it up for longer. Without a connection to the server it stays with the old one, which all go on hearing. Whoever else comes meanwhile is given the same one.
3. **Somebody who has it has not been in the room for 10 seconds,** or it is 4 to 5 minutes old (each device draws its own time, so that not all change at once). As in 2.

Changes by 2 and 3 are gathered: four at once, then one in 2 seconds. While nobody has my key a change waits for nothing. One member's devices cause three by coming in, then one in 10 seconds; whoever comes more often waits, and nobody else does. For those who left it changes at most once in 10 seconds. A change by 1 waits for none of this, and takes nothing of it from those who come next.

*My own connections.* While my app has no connection to LiveKit it can't see the room, and LiveKit then reports everybody as gone. Nobody counts as gone during it, and the 10 seconds start anew after it, as they do after the device slept. While it has none to the server nobody can be given a key, so nothing changes by 2 or 3. But 6 minutes after my key was due to be replaced, so 10 to 11 after it was made, it ends as in 1, connected or not: nobody has it by then who wasn't given it anew. Else a server that lets me in for only a moment now and then could keep one key in use for as long as it liked. So a call whose server is away goes silent after 1 to 6 minutes, and is heard again once the server is back.

*A log that isn't up to date.* Each ask names the newest entry that its sender holds. Where I don't hold it, I ask the server for what I lack and give that device nothing until my log holds that very entry. I hold back from nobody else for it: once I have the entries, rule 1 covers what they say. Only the server is asked, not the sender: a voice channel has no text group through which entries travel, and an entry may be 16 KiB. So a server that hides a removal from me, and passes on nothing that names it, keeps the removed device hearing me until a text channel's gossip shows it (design 0001, "Head gossip"). The same is so for texts. Without a connection to the server my app hears of no removal: whoever has my key goes on hearing me until my app is connected again, or that key ends.

*The other side.* I take keys only from a device of which the first two conditions hold too. I drop all of a device's keys

- at once where the log doesn't allow it any more,
- 10 seconds after it left the room,
- 6 minutes after I made the last ask from whose answer I opened a list of its keys, however long the room goes on listing it. Nothing else extends that: not a list that comes late, as the server may have kept it back for any time, and not an answer without a list, as the server may have taken that out.

The last bounds for how long LiveKit's server can play recorded frames in the name of somebody who left while it goes on listing them. What it plays can be about 11 minutes old then, as a key is in use for up to 5 minutes, and up to about 17 where that device had no steady connection to its server (above). The price: a device without a connection to the server hears others for at most 6 minutes after its last ask that was answered, so for 1 to 6 minutes; the same is so for all when the server is away for that long. An app says then whom it can't hear, and who may not hear it: I drop the pair key by which another gets my keys 6 minutes after its setup, where they asked for no newer one.

I keep a sender's earlier keys for 5 seconds after a newer one came, and void ones for one second. All keys are forgotten on hanging up; none is ever saved.

## Messages

All of it goes from one device to one other, in both directions independently. The server passes a message on to the one device it names, and stores none. One message (`CallKeyMessage`) carries what one has to say to the other at that moment: an ask, a setup, boxes, a confirmation, or several of these.

**Ask**, L to G, signed by L's device key for the purpose `moose.v1 call-ask`:

| Field | |
|---|---|
| `community` | hash of the log's first entry, 32 bytes |
| `channel` | |
| `listener`, `listener_device`, `stay` | L's member key and device key; 16 random bytes made as L joined the call |
| `giver`, `giver_device` | G's member key and device key |
| `number` | higher than in every ask of this device to that one before, across stays: L's clock in milliseconds, or one more than the last |
| `public_key` | a new X-Wing public key, for this ask alone (1,216 bytes) |
| `head`, `head_hash` | the newest entry of the log that L holds |

**Setup**, G to L, signed by G's device key for the purpose `moose.v1 call-setup`:

| Field | |
|---|---|
| `community`, `channel`, `listener`, `listener_device`, `giver`, `giver_device`, `number` | as in the ask |
| `stay` | 16 random bytes made as G joined the call |
| `ask` | SHA-256 of the ask's signed bytes, which covers L's stay |
| `kem_output` | HPKE's encapsulated key (1,120 bytes) |

HPKE (RFC 9180) comes from the library that MLS uses here, with the suite the groups have: X-Wing, HKDF-SHA-256, ChaCha20-Poly1305. G calls `SetupBaseS(public_key, info)` and `Export("moose.v1 call-key", 64)`; `info` is `moose.v1 call-setup`, a zero byte and the setup without `kem_output`. The first half of the exported secret is the **pair key** of G to L, the second the **confirming key**. G forgets the ephemeral key at once; L forgets the secret half of `public_key` as it takes the setup.

**Box**, G to L: the ask's `number`, a number `n`, and `ChaCha20-Poly1305(pair key, nonce = n, no associated data, list)`. The nonce is 4 zero bytes and `n` in 8 bytes, big-endian. `n` starts at 0 with each pair key and grows by one with every new list. `list` holds the keys of G that L may use now, one or two (that in use and the next, or only the next for a newcomer), each with its number and 16 random bytes, and `void_below`: keys with lower numbers are void, since somebody had them who lost the right. A box that is said again is the same bytes.

**Confirmation**, L to G: the ask's `number`, the `n` of the newest box that L opened, and the 16 bytes of `ChaCha20-Poly1305(confirming key, nonce = n, nothing, nothing)`. A nonce serves for that one text only, so it is always the same bytes for the same box. Nobody but L (and G) can make it, and it says no more than that L opened that box.

Frame key number `k` goes into LiveKit's key slot `k mod 16` for its sender. G's numbers start at 1 with each stay; a setup with another `stay` makes all of G's earlier keys void.

*No chain.* The pair key isn't changed from box to box. That has a price: whoever seizes a device and reads its memory, and has recorded the boxes, opens every box under the pair keys in it. Those are up to 6 minutes old, and the first list under each holds a key that may have been in use for 5 minutes by then: up to 11 minutes back, and up to about 17 for a device that had no steady connection to its server, also of those who have left meanwhile. A chain would shorten that to the keys still in use. It would need a repair for every lost box, and this has none.

## What is said, and when

*G to L.* For each pair G keeps only the newest list. It says it at once, and again after 1, 1.5, then every 2 seconds until L confirms it. After G's connection to the server is back it says all of it again, and confirmed lists only where L asks. A list that changes replaces the one before. A key that is no longer in it is no change: L drops it by itself once a newer one came. So a change of G's key takes one box, not two.

*L to G.* L asks G as soon as G is listed, says the same ask again after 1, 1.5, then every 2 seconds until it is answered, and makes a new one 4 to 5 minutes after it made that. An ask that isn't answered for 5 minutes is made anew. With 8 or more asks open, of which at most 4 of one member's devices count, and a thin line, the answers of the others are what keeps one waiting, and saying it all again would only add to it. So L then says an ask again only once nothing was answered for as long as all the open ones take on that line, by the time that its last request of 20 KB or more took to the server; 3 seconds at the most, and 15 after the ask was made in any case. Before there was such a request it says them as always. L also asks

- at once when G's ask shows another stay than the one L has keys of,
- when frames of G have come for a second and none opens,
- at once again when anything comes from G while an ask to it is open, at most once a second, unless many are: G is there now.

The first two come to six at once for all devices of one member, then one in 2 seconds. Where a member has more than 4 devices in the room, each of them waits so many times longer to be told or asked the same again as they are times 4: all of them together cost no more than 4 do.

L confirms every box it opens, and the newest one again whenever G says an old one.

*G and asks.* G drops every ask with a lower number than it has seen from that device. The one with the same number gets the same setup and box again, at most once in 2 seconds. One with a higher number gets a new setup, twelve for one member's devices at once, then one a second. An ask that can't be answered yet waits, the newest of each device and at most 50 of one member's, for 30 seconds after it was last said. G forgets a device's highest number once it holds neither an ask nor a pair key of it, as a wrong clock may have made it; an ask from before that is played back then is one that G doesn't know (below). Until L confirms something under a new pair key, G says its list under the one before too.

*L and answers.* L has at most one ask open to a device and takes only its answer. As the same ask is said again and not another, an answer that is long on its way still counts. A setup that answers an ask with a higher number, which L doesn't know of, means that L's clock was set back: L asks anew above that number.

*An old ask played back.* G knows the highest number of each device and drops it. Where G came in after that ask was made, or has forgotten it, it doesn't know it, and sets up a pair key that L can't have. L's own ask has a higher number and takes its place at once; L keeps what it has until then, and G learns from the missing confirmation. Two honest asks that overtake each other are the same case.

*A restart of the server.* The server holds nothing of this but its counts, which start full. Whatever it had accepted and not passed on is lost, and said again since it isn't confirmed.

*Failover.* Only conversations fail over, after their server was out of reach for 15 minutes (design 0002, S6). By then the keys of a call there have lapsed. The next call is in another LiveKit's room, with new stays and no key of the old one, and asks follow the log that won: whoever still follows the other side names an entry that isn't in it and is given nothing until their log is put right.

*LiveKit on another server.* A conversation or community held elsewhere has its calls there too; the messages then go through the connection to that server, and all of this is the same. `community` is that community's log, `channel` its channel.

## Why these fail

| Attempt | Why it fails |
|---|---|
| The server puts a public key of its own in an ask | the ask is signed by a device that the log lists, over the key |
| The server, or another member, makes up a setup | it is signed by the giver's device; the listener checks it before anything else |
| An ask is played back or doubled | its number isn't higher: at most the same answer once more, 2 seconds apart, which costs none of L's allowance. Whoever plays it back gets nothing they can open. Where G has forgotten the number, it answers once more, with what opens for nobody: L has forgotten the secret |
| An ask of an earlier stay is played back | the number rises across stays, so it is lower. Where G has forgotten the number, as above |
| A setup is played back | L takes one setup for an ask, and forgets the secret with it. After L rejoined it has other asks |
| A box is played back, or comes late | its number isn't higher than the last one opened |
| A box is dropped, by anyone | it is said again until L confirms it; G shows that L may not hear it |
| A confirmation is made up, or one for another box | only L and G have the confirming key, and the nonce is the box's number |
| A confirmation is played back | it says what was so: L opened that box |
| A message is turned round, L's sent back to L | the purposes differ, and the fields name listener and giver, who can't be the same device |
| A message for another pair, channel or community | the signature covers all of them, and so does HPKE's `info` |
| G passes L's ask on as its own, to hear H | the ask names G as the giver; H takes only asks that name H, from the device that signed them |
| L passes G's setup on | it opens only with L's secret, and is signed for L |
| Old state of G, from before G rejoined | the setup for L's newest ask is made by G's present stay; an ask from G with another stay makes L ask anew |

Anyone the log allows can still do these: hear the call openly, as they are listed; send noise under their own key, or no key; and pass on what they hear, with the keys. They also have the frame key of everybody they hear. With the help of LiveKit's server they could send frames as another, as in any call where all hear one stream: while that other is in the call, and up to 6 minutes after. And they can have their own devices taken off their account: each time everybody changes the key at once, and whoever hasn't got the new one yet misses what is said until then. That adds up over members, since stopping at once is what the rule is for: six who did it one after another, with ten devices each, took 2.5 seconds in all from the pair that missed the most, 40 ms each way.

## Limits

One question for each: can what one member uses up be missing for another? "Shared" stands where all draw on the same, with the reason why nobody can use it up.

| What | Limit | Who gives way |
|---|---|---|
| One message | 4 KiB; a request goes to at most 500 devices, the others in the next | the request is refused |
| From one device to another | 20 at once, then 2 a second | that device: it says it later, to that one alone |
| From one member's devices to one device | 80 at once, then 4 a second | that member's devices |
| From one member's devices in all | 2,000 at once, then 200 a second | that member's devices: a new key of theirs reaches some later |
| Setups one app makes for one member's devices | 12 at once, then one a second | that member's devices |
| Asks before their time to one member's devices | 6 at once, then one in 2 s | those devices are heard later by this app |
| The same said again to more than 4 devices of one member | as often as to 4 | those devices |
| Asks waiting at one app | 50 of one member | that member's further devices |
| Changes of one app's key because one member's devices come in | 3 at once, then one in 10 s | that member's devices |
| Changes of one app's key for coming and going in all | 4 at once, then one in 2 s | shared: one change serves all who wait, and nobody waits for more than 2 s |
| Changes because somebody left | one in 10 s | shared: one serves all who left, and nobody hears less for it |
| Changes because somebody lost the right | none | see above |
| How long a next key waits to be confirmed | 2 s, 4 s in all | shared: whoever confirms nothing uses up that time once for all who come |
| Asking the server for entries that others say they hold | once in 3 s | shared: it is given all there are, so an ask that names one waits for 3 s at the most |
| One request on its way at a time | | shared: it goes to everybody at once, and holds of one member's no more than the rows above |

The server passes messages only from and to devices that may connect to this channel by its own replay. It counts in memory, by sending device, by member and by receiving device, and keeps nothing else. Those over the limit it names in its answer with a time to wait; the sending app holds that state back until then, and the server holds no message for later.

## On the screen

The people in a call are those LiveKit lists. For each, the app knows whether it can open what they send, and whether they confirmed the key it sends by. Once one of these has not been so for 5 seconds it says one of the following, and takes the first back once 2 seconds have gone by in which it held a key and no frames failed to open:

- "You can't hear Ada yet": it has no key of Ada's, or Ada's frames don't open.
- "Ada may not hear you yet": Ada's device hasn't confirmed. "May", since a confirmation can be lost as well.
- "Your sound doesn't go to Ada": the room lists Ada and the log doesn't allow it. Said only while the app's log is as new as the server's. It speaks for this device alone.

It names nobody as the cause of anything.

## What is simulated

`crates/client/src/call/keys/tests.rs` runs the rules in both directions, with the real keys and messages, against a network that loses up to 60 of 100 messages, doubles, delays by up to 3 seconds, reorders and plays back, with devices that sleep, lose either connection or start again. The demand: 5 seconds after the trouble ends everyone honest who is connected and may be there hears everyone else, goes on doing so without a gap, and no app says anything of them that isn't so. At every moment of it nobody without the right can open what an app sends that knows it.

Members in bad faith come, go, start again and send any message with any field changed and signed as their own, up to nine devices of three members, up to 50 times a second each. While they do, no honest one misses anything of another, and none is told anything of another.

| Measured there, 40 ms each way | |
|---|---|
| Three come at once, one more comes, one starts again | 0.36 s, 0.28 s, 0.36 s until all hear each other |
| Boxes lost with the connection; nothing passed on while one comes; none while all renew | 0.5 s, 1.2 s, 1.4 s after it is back |
| One was asleep for 3, 29, 61, 400 s as another came | 0.3 s, 0.3 s, 2.3 s, 2.1 s after it woke |
| 20 devices of one member taken off one by one | 0.6 s in all without somebody's sound, 8 keys |
| 12,000 storms with 2 to 11 devices; 300 with 40 | 4.1 s for the longest; 3.9 s |
| 300 storms with 40 devices and three more in bad faith | two took more than 5 s, the others less |
| 40 come at once, on a fast line; 1 Mbit/s; 150 kbit/s | 0.4 s; 1.5 s; 13 s |

What the keys cost one app in the same network, its engine built as for the page and run in Node on a desktop computer that had more other work than processors, the least of three runs. A phone takes several times as long; none was measured.

| Devices in the call | 2 | 10 | 40 |
|---|---|---|---|
| All come at once | 46 ms | 45 ms | 146 ms |
| One more comes | 4 ms | 4 ms | 6 ms |
| Five quiet minutes | 9 ms, sends 7 KB | 34 ms, 34 KB | 166 ms, 134 KB |
| A minute with one more in bad faith, sending up to 50 messages a second | 57 ms, 100 KB | 185 ms, 181 KB | 350 ms, 178 KB |
| The same with three | 174 ms, 309 KB | 457 ms, 462 KB | 988 ms, 454 KB |

These are what came out for what was tried, and no bound for what wasn't. In a call of 40 with three in bad faith the 5 seconds don't always hold. On a thin line they don't either: each of 40 devices then has to send up to 260 KB, and gets as much.
