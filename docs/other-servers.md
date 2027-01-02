# Your server and other servers

Nothing here needs doing: a server works with others by itself. This page
says what yours does for them and they for yours, and how to turn each part
off. The [hosting guide](self-hosting.md) has everything else, and
`sudo moose set` lists the settings named here.

## When another server's key changes

Servers know each other by a key, which each publishes under its own name.
Yours reads the key of every server it deals with each hour, and keeps it:
the homes of people in the conversations it holds or keeps copies of, those
that keep copies for it or that it keeps copies from, and those in your
network. When
one publishes another key, your server goes on with the new one, since only
whoever holds the name can publish it, and tells you: `sudo moose doctor`
says how many did in the last 14 days, and this names them, once a day:

```sh
sudo moose logs | grep 'changed its key'
```

A server that was set up anew, without its old database, has a new key, and
nothing is wrong. Ask its owner, by phone or in person rather than through
that server, whether they did that.

- **They did.** Nothing needs doing, unless that server keeps your
  network's list: then ask for the network's new invite and run
  `sudo moose set MOOSE_NETWORK` with it.
- **They didn't.** Someone else may be answering under its name, by its
  domain or its machine. Messages stay unreadable to them, but they can see
  what that server would: who is in the conversations it has a part in, and
  when messages are sent. Tell the people on your server who write with
  people there, and to add nobody new from there until it is settled; take
  it out of `MOOSE_NETWORK_SERVERS` if you list it.

## Calls

A conversation's call can run on the call service of one of its members'
homes, or of a server in the hosting server's network that keeps copies of
it (see [Server networks](#server-networks)), when that is nearer to its
callers than the server hosting the conversation. Your server answers such
calls only for its own accounts and the members of its community, or for
calls a server in its network vouches for, and only for calls another server
vouches for with its server key; the call's encryption keys still come from
its callers alone. To keep every call of your server on your own call
service and run none for other servers, run
`sudo moose set MOOSE_FEDERATED_CALLS=false`.

## Conversations that move

A member of a conversation can move it to the home server of one of its
members, for example when the server hosting it is slow for them. Your
server then copies the conversation, still encrypted, from the server
hosting it, and serves it once a member signs the move; a conversation
hosted on your server can move away the same way, and your server keeps what
it stored of it for a week after it moved. Your server takes a conversation
only when one of its members has an account on your server, one conversation
at a time for each such account, and at most a tenth of
`MOOSE_MEDIA_MAX_GB` for each conversation, messages and files together.
It answers other servers only about conversations whose members it is home
to, or that a member asked it to copy for another server, and a conversation
moves at most once a week. If the old server goes away for good just after a
conversation moved here, your server opens it with what it copied. If your
server can't tell whether it moved here, it keeps the copy for 90 days. To
keep conversations where they were started, run
`sudo moose set MOOSE_HUB_MOVES=false`.

## Copies of conversations

Your server also keeps a copy of each conversation hosted elsewhere that one
of its accounts is in, still encrypted, kept up to date within seconds, so
its members still read the conversation's history when the server hosting it
is down or gone. Each copy is held to the same tenth of
`MOOSE_MEDIA_MAX_GB`, at most 500 for each account, and its files count
towards `MOOSE_MEDIA_MAX_GB`. A copy is deleted once no member of the
conversation has an account on your server, or once any member turns copies
on members' servers off for that conversation; your server can't make other
servers delete theirs. A copy whose stored log is damaged can't be opened. It
is deleted once the hosting server gave no answer on 90 days on which nobody
read the copy here; the log says so on each of the last 14. Copies let your
server see who is in those
conversations and when messages are sent, as the hosting server does, but
not what they say. To keep no copies, run
`sudo moose set MOOSE_REPLICAS=false`: the copies your server holds are
then deleted.

## When a server is gone

When the server hosting a conversation has been out of reach from your
server for 15 minutes, a member at home on your server can take the
conversation over to your server's copy, so its members can send again: your
server then hosts it, as after a move. Such a takeover counts as the
conversation's move for the week, unless most members signed that they
couldn't reach the old server either. Within a week of the conversation's
last move, your server takes it over only when the home servers of all its
other members can't reach the old server either: it asks each, for at most 5
seconds, and one that doesn't answer counts as cut off too. Your server then
tells the old server, and every server keeping a copy, until each answers,
for a week.

**An old server back within a week joins up by itself.** The two servers
settle between them which side stands, and everybody ends up there. If the old
server was only cut off and took changes meanwhile, the takeover
still wins, unless the member who signed it was removed on the old server's
side, or that side moved the conversation itself or, for a community, handed
it over to a new owner; the side that loses stops
taking writes, its members' apps move to the side that won, and copies that
took the losing side are deleted and copied again. Until a member's app
carries over what the losing side removed (members kicked or banned,
permissions taken), the side that won holds members to it. What counts is how
things stood there in the end: somebody banned and let in again is in. What
its author has no right to do at the new server any more, or what would remove
somebody who was removed and let in again there since, isn't done: the apps of
those who may do it list it, for one press. An old server
that can still be reached refuses a takeover within a week of the
conversation's last move, unless most members signed or no other member
reached it meanwhile (by sending it something, or by their home server
keeping its copy up to date from it), and one by a member who sent it
something after they reported it out of reach. Where the old server doesn't
store who sent something, as with the messages by which apps pass on keys, it
counts as anybody's. Your server then gives way to
the old server, as when the old server's side wins: it stops taking writes
there, its members' apps move back to the old server and send their texts
again, the newest 200 of each device and without files, and copies that took
the takeover are deleted and copied again.

**What the owner looks over once the two are one again.** The apps carry over
who was removed, not everything that changed at the side that lost:

- **Roles.** If roles were made on both sides meanwhile, the two can be taken
  for one another: a new role here may lack a permission that was taken from
  the other one there, and what a moderator did there may not count here. Look
  at the permissions of the roles made in that time, and at who has them.
- **New keys.** Somebody who changed their keys at the side that lost is still
  in the community with the old ones here, though what was decided there about
  the new ones holds for them. If they changed them because somebody else had
  got hold of them, remove that member and invite them again. Who joined here
  with the new keys as well is in the community twice, and each of the two is
  banned by itself: ban both to keep the person out, also where one of them was
  banned before the other came to light. Lifting the ban of one lifts that of
  the other too. Don't ban the old keys before the person is in by the new
  ones: that would keep them out as well. If you did, revoke open invites, lift
  the ban, let them in by an invite made for them, then ban the old keys again.
- **Invites for one use.** One by which somebody new came in only at the side
  that lost counts as unused here, and lets one more person in. Revoke those
  still open, and make new ones.
- **A second takeover soon after the first.** Somebody banned, removed or
  without a role may have been forgiven before the first of the two. If they
  are out or without it now all the same, the app lists them for everybody who
  may change that: one press lifts the ban or gives the role back. Who was only
  removed needs a new invite. The app doesn't list a time-out that was ended
  early or a permission given back to a role or in a channel: look at those
  yourself if two servers failed one after the other.

**After a week both go on.** Your server then keeps what it has, whatever
happens at the old one, and tells it nothing any more. If the old one comes
back, those whose apps are still connected to it go on there, the others on
your server. The owner of your server sees a line in the app that names the
old server, and the community if they are in it, within an hour or so. It
goes once the old server has been gone again for three days, or the community
moved on from your server. For conversations only the server's log says so.

What the two owners then do:

1. **Agree on one server to keep.** Usually that is the one where most people
   wrote since.
2. **At each of the two, remove or ban whoever was removed or banned at the
   other**, before anybody gets a new link: they are still members there, and
   would read it and what the others write. Neither server learns of what
   changed at the other: members, roles, channels and bans.
3. **Bring the others over to the kept one.**

   *If you keep yours*, everybody opens a new invite link made at yours, also
   those who already see its new messages. Otherwise a device they sign in on
   later opens the old one, or nothing once that is off. Those with an account
   on the old server first join your server's own community, then move their
   account to your server (Settings › Account › Move home), and only then open
   the link, in the window where the account is now. All have their place and
   roles again. Whoever with an account there opens it before moving comes in
   as a new member without roles, and the community's owner can't become its
   owner again.

   The app may then list the community twice. Nobody needs to leave the old
   one, and whoever's app already showed yours must not: it may name the old
   server for the kept community, and leaving takes them out of that.

   *If you keep the old one*, those who already see its new messages have
   nothing to do. Those whose app shows yours sign out of the app and in again
   on each device, and are back at the old one with their place and roles.
   Signing out deletes the messages kept on that device. Those who joined only
   since the takeover need a new invite link made there.
4. Before switching the other server off for good, have everybody whose
   account is still there move it to another server. If you kept yours, they
   then open the link.

What is lost: what was written since the takeover at the server that isn't
kept. People's apps still show what they had received there until they leave
or sign out. Whoever signs out may also lose older messages, from before the
takeover. Copy what matters first.

The same happens in these cases, sometimes without a line in the app:

- **The old server was restored from a backup.** Within a week of the takeover
  it joins up by itself. If the backup is from before copies were turned on,
  it does so only once the app of a member who was there later has connected
  to it. New members and changes to channels, roles or invites wait there
  meanwhile, but not for ever ([what waits, and how
  long](self-hosting.md#putting-a-backup-back)): so after restoring it, open
  the app soon and ask members to. More than a week after the takeover,
  restore it only if you need something from it, and tell people not to write
  there. A conversation that began after that backup is unknown to the old
  server: whoever's app hadn't followed it to your server yet is told so, and
  needs a new invite.
- **The community moved on from your server** before the old one was back, by
  hand or by another takeover. Nobody tells the old server then, nor its
  owner.
- **The old server was set up anew**, with new keys, or somebody else has its
  name by then. Your server doesn't take it for the old one.

If the server that took over is itself restored from a backup made before the
takeover, it only has a copy again. If the old server is back by then and has
given way, it hands the takeover back within a minute or so, and people write
at the server that took over as before. Until then, each of the two says that
the community or conversation is at the other. A week after it gave way, the
old server has deleted its copy of the messages; the takeover it can still hand
back, and the messages are then those of the backup. If the old server is still gone,
the restored one has to take over anew, and people whose apps had followed the
first takeover may have to be invited again.

A conversation or community that was moved by hand to a server is not on a
backup made before that move. Put back to such a backup, the server doesn't
know it, and the server it came from only says that it moved. So before you put
a server back, look whether anything was moved to it since the backup was made.
If it's too late for that, somebody who was in it starts a new one and invites
the others. What their apps hold of the old one stays there.

The server it was moved from may be put back to a backup from before the move
too. For a week after the move, the server it moved to tells the old one of it
every few minutes, so that it lets the conversation go again. It takes that
only once it has [collected what changed since the
backup](self-hosting.md#putting-a-backup-back), as whoever signed the move may
have been removed meanwhile: minutes after the first app of a member who knows
of the changes connects, and a day after the restore at the latest. It is the
same with a takeover. That doesn't cover every way yet ([known
limits](../SECURITY.md#known-limits)). What somebody
writes at the old one before that, because their app hadn't followed the move
yet, doesn't reach the others. The old one keeps the conversation in these
cases:

- Its channels, members or roles were changed there first.
- More than that move is missing from its backup, until members' apps give the
  rest back.
- It keeps no copies (`MOOSE_REPLICAS=false`).
- The conversation moved to a server that is no member's home.

Then have those who still see it there invited again at the new server.

After restoring that server from a later backup, have the members who manage
the community open their apps within a week, so that they give back what the
backup lacks. After that it takes no removals from the old server any more.

A copy your server keeps of a conversation whose server it can still reach
stays with that server when told of a takeover, and follows it only once
that server takes it or can't be reached. Your server answers about a
takeover only to servers that conversation's log names. A community whose
copy your server keeps for your network is taken over the same way, by a
member with "Manage community"; such a takeover needs reports from more than
half of all its members (bots aside) to happen within a week of its last
move, unless every other server keeping its copy can't reach its server
either. If your server's own community is taken over elsewhere while your
server was cut off, it gives way the same way once back: it keeps its
accounts, sign-in and conversations, as after a move. To take no
conversations or communities over, run
`sudo moose set MOOSE_FAILOVER=false`; your server still settles
takeovers made elsewhere, and members can still move conversations by hand.

## Passing traffic on

For the conversations it keeps a copy of, your server also passes its
accounts' traffic on to the server hosting each one, so their apps need one
connection, to your server, rather than one to every server their
conversations are on. Each request is signed by the member's device for the
hosting server, which checks it as if the device had connected directly, so
your server can't make or repeat a request its members didn't; it sees what
the hosting server would see of them (who sends when, and how much), not
what they say. In the same way, the servers your members are at home on pass
their traffic on to the conversations your server hosts, at up to 20
requests a second for each device and up to 10,000 open conversations for
each of those servers at once, in each server process (past that, their apps
connect directly). Files and calls still go to the hosting server directly.
To have apps connect to every conversation's server themselves, and to take
no traffic passed on by other servers, run
`sudo moose set MOOSE_RELAY=false`.

## Choosing the nearest server

Apps move a conversation by themselves to the server nearest its members
once it has been clearly nearer for a day, among the servers that would take
it. Your server publishes how busy it is at `/.well-known/moose/load` (the
share of CPU it left unused over the last minute, signed with its server
key), and apps pass it over while it has less than a tenth spare.

Your server can also host conversations for people who aren't at home on it
but all belong to its community, so that members who share your community
can talk through your server when it is the nearest for all of them. This
costs your server bandwidth and storage for people it isn't home to, so it
is off unless you run `sudo moose set MOOSE_HOST_FOR_MEMBERS=true`. Each
such conversation counts against the member who asked for it as one of the
500 conversations an account may keep, one copy at a time, within the same
size bounds. Once your community moves to another server, your server hosts
no more such conversations: the new server keeps its members.

## Server networks

Servers can join into a network so that each keeps copies of the others'
conversations, still encrypted, and their history outlives any one of them.
One server keeps the network's list. Its operator lists the other servers,
with commas between:

```sh
sudo moose set MOOSE_NETWORK_SERVERS=friend.example.net,other.example.com
```

then prints the network's invite and sends it to the other operators:

```sh
cd /opt/moose && sudo docker compose exec moosed moosed network-invite
```

Each other operator runs this, which asks for the invite:

```sh
sudo moose set MOOSE_NETWORK
```

A server is in the network while the keeping server lists it and its own
settings name the invite; servers notice a change within the hour. Members
of a conversation hosted on a server in a network then see "Keep copies on
chat.example.org's network" (naming that server) under "Conversation
details": any member turns it on, which names the network's servers in the
conversation's signed log, and each of them copies it within a minute and
keeps it up to date, as a member's home does (the same bounds, at most 500
for each server hosting them). While the hosting server can't be reached,
members read the conversation's history from those copies, and once it has
been out of reach for 15 minutes a member's app can move the conversation to
the server whose copy it reads, which then hosts it, as a member's home
server would. Any member can turn it off again ("Stop keeping copies on the
network"), and those servers then delete their copies. They see who is in
those conversations and when messages are sent, as the hosting server does,
but not what they say.

To leave a network, run `sudo moose set MOOSE_NETWORK=` (or, on the
keeping server, set `MOOSE_NETWORK_SERVERS` without that server): the
copies kept for the network are deleted within about 70 minutes, whether or
not the servers hosting those conversations can be reached then. A server
that was taken off the list while it couldn't be reached is the exception:
your copies of its conversations stay until it answers again, as they may be
the only ones left. Your server can't make other servers delete theirs. A
server keeps no copies for its network while `MOOSE_REPLICAS=false`.

The servers of a network also keep copies of each other's communities, where
a community turns that on: a member with the "Manage community" permission
opens the community's settings and chooses "Keep copies" under "Copies on
other servers". Nothing is copied before. The choice is shown once the
community's server is in a network. A server keeping a copy sees the
community's whole log (its name, channels, roles, members and their
nicknames, and its invites, though never a code that still lets anyone join)
and when messages are sent, as the community's own server does, but not what
they say. "Stop keeping copies" ends it, and those servers then delete their
copies. Each server takes a copy only up to a tenth of its
`MOOSE_MEDIA_MAX_GB`, messages and files together; the settings say whether
it has one, which the app of whoever opens them asks that server itself. "Keep copies" also adds servers that joined the network later.

A copy holds the community's libraries too, every version and file, and they
count toward that tenth. The server keeping it learns what the community's
server does of them: who published what, when, which files form one release,
their number and sealed sizes. It also learns which messages change how a post
or item is listed. It is not told who sent a text whose sender the community's
server keeps only for 7 days, nor which channels and threads members chose
notifications for. Large files are copied piece by piece: a copy cut off goes
on where it stopped.

**With copies on, the community moves by itself when its server is gone.**
Once the server has been out of reach for 15 minutes, the app of a member with
"Manage community" moves the community to the copy it reads (see
[When a server is gone](#when-a-server-is-gone)). For that, one of those
members must have had the app open for 15 minutes. What counts is what that app and the server
with the copy can reach: if only those two are cut off, the community can
move although others still reach its server. What was written there meanwhile
is sent again by its writers' apps, as text, and shows when it was first
written; files, reactions and edits of
that time are lost. While the old server is down, invite links that name it
lead nowhere: make new ones after the move.

It stays there when the old server comes back: to return, choose "Keep
copies" again and move it back by hand, a week later at the earliest. **The
community's webhooks and bots don't follow a move,** and don't work again
after it moved back; a community that rests on them is better off without
copies. Before more than 15 minutes of maintenance, stop the copies until it
is done.

A member with "Manage community" can also move the community by hand to a
server keeping its copy, which then hosts it; members' apps follow it there. Your
server keeps its accounts, sign-in and the conversations it hosts, and keeps
serving the community's history, but takes no more changes to it, and makes
no more accounts by its invites: an old invite link sends people to the new
server, with the same code. A server that a community moved to makes
accounts for people invited to it, and lets members move their account
there, as for its own community. To make accounts only for your own
community:

```sh
sudo moose set MOOSE_ACCOUNTS_FOR_HOSTED=false
```

People invited to a community that moved to your server then make their
account on another server and join from there.
