# Hosting a Moose server

You need a Linux server with Docker (with Compose) and a domain name whose
DNS record points at it, with ports 80 and 443 open, and TCP 7881 and UDP
7882 for calls. Then run:

```sh
curl -fsSL https://raw.githubusercontent.com/commvnist/ComVOIP/main/deploy/install.sh | sudo sh -s chat.example.org
```

It checks that `chat.example.org` reaches this machine, starts the server
with HTTPS, and prints a link. Open the link to become the server's owner.
If something is missing (Docker, DNS, a free port), it says what and stops
before starting anything.

Choose a name you'll keep. Members' accounts and invite links carry it, so a
server's name can't change once it is set up, and one machine runs one
server. If this machine can't reach itself under its public name, as behind
some home routers, the check fails though everything is right: run the
command again with `--skip-dns-check` at the end.

Calls go to the address the domain points at when the server is installed,
kept as `COMVOIP_PUBLIC_IP` in `/opt/comvoip/.env`. If the domain's DNS goes
through a proxy (such as Cloudflare's), or the server's address changes,
give its own public address: `curl … | sudo COMVOIP_PUBLIC_IP=203.0.113.7 sh -s chat.example.org`
when installing, or `sudo COMVOIP_PUBLIC_IP=203.0.113.7 sh /opt/comvoip/install.sh --update`
afterwards.

The link works once. Until someone opens it, running the same command again
prints a new one.

## Looking after it

The installer adds the command `moose`, which runs the script kept at
`/opt/comvoip/install.sh`:

| Type | To |
|---|---|
| `sudo moose doctor` | see how the server is doing, and what to mend |
| `sudo moose update` | get the newest version |
| `sudo moose rollback` | go back to the version before |
| `sudo moose backup` | back up now; it also happens each night |
| `sudo moose restore` | put a backup back, here or on a new machine |
| `sudo moose set` | see the settings, and `set NAME=value` to change one |
| `sudo moose start` | start the server, after it or a part of it stopped |
| `sudo moose logs` | read what the server wrote in the last 2 days |
| `sudo moose uninstall` | stop the server and keep its data |

A server installed with 0.6.0 or earlier gets the command on its second
update. Until then, `sudo sh /opt/comvoip/install.sh --update` does the same.

Every command checks what it can before it changes anything, can be run
again, and says whether your data is safe and what to type next. Only one
runs at a time. What Docker said is in `/opt/comvoip/last.log`.

## Updating

```sh
sudo moose update
```

It downloads the new version and checks your settings with it while the
server runs on. If there is something new, it backs up the database, reads
that backup back, and starts the new version. If that doesn't start, or
HTTPS stops working, it goes back by itself to the version that ran, and
says why. Then nothing was lost. An update that would leave less than 1 GB
free stops with nothing changed.

If a new version runs but misbehaves:

```sh
sudo moose rollback
```

This runs the version before again, with your messages, files and settings
as they are now. Updates then stay on that version, and say so, until you
run `sudo moose update --newest`. To go back to another version, name its
backup: `sudo moose rollback 20261219T101500Z`.

If the earlier version can't use the database as it is now, the rollback
says so and leaves the server as it was. Then you can go back with that
version's own database, by adding `--with-data`. That is a restore: read
"Putting a backup back" first.

Not yet: an update checks no signature. It runs, as root, the
`install.sh`, `compose.yaml`, `Caddyfile` and `livekit.yaml` that are on
`main` when it runs, and the images their tags name then:
`ghcr.io/commvnist/comvoip:latest` (the newest build of `main`) and the
Postgres, Valkey and Caddy images by their tags. The server image isn't
among the files a release signs (its digest isn't in `SHA256SUMS`), so
[releases.md](releases.md) can check the server binary inside it, but not
the image. To choose what runs, pin a release (see "Pinning a release").

## Backups

Your server backs itself up each night at about 3:30, and before each
update. Each backup is a folder in `/opt/comvoip/backups`, readable only by
root and named by its time (UTC). It holds the database, members' files,
`.env` with the server's secrets, and which version ran. It is read back
once it is written. Files that didn't change are stored once, however many
backups hold them.

Kept are all backups of the last 24 hours, the newest of each of the last 7
days and 4 weeks, and the newest of an earlier version, for `rollback`.

**These are on the same disk as the server.** If the disk or the machine
goes, so do they. Copy them elsewhere too, with a line like this in
`sudo crontab -e`, for a machine you can reach by SSH as root does:

```sh
30 5 * * * rsync -aH --delete /opt/comvoip/backups/ backup@nas.example.net:comvoip-backups/
```

Whoever can read a copy can't read messages or files, which are end-to-end
encrypted, but can see who is in what and when they wrote, and can pretend
to be your server. Keep it where only you can read it.

`sudo moose doctor` says when the last one was made. To turn them off:
`sudo systemctl disable --now moose-backup.timer`.

## Putting a backup back

```sh
sudo moose restore latest
```

or name one: `sudo moose restore 20261219T101500Z`. It checks that the
backup is whole and loads it while the server runs on, then tells you what
would go and asks. Before it changes anything it backs up what there is
now, so you can take the restore back the same way. If the server doesn't
start with the backup, it goes back by itself to how it was.

Restore only when the data itself is lost or broken. For a new version that
misbehaves, `sudo moose rollback` keeps everything.

**What is gone afterwards:** every message, account, group and setting made
since the backup is gone from the server. Messages that people's apps had
received stay on their devices.

**What can stop working:** if someone joined or left a community or group
after the backup was made, people there may not be able to send any more.
Their apps are ahead of the server and, for now, can't go back with it. A
later version of the apps is meant to cure this; until then, the newer the
backup, the better. `restore` counts such changes and says so before it
asks. If it happens, taking the restore back lets everyone send again.

**What to check:** anyone you removed or banned after the backup may be back,
and so may a device that was lost and removed. Remove them again.

Use the command rather than `pg_restore` or a copy of the disk. A restored
server has to skip the message numbers given out since the backup, or
nobody sees new messages. The server notices most restores done by hand and
does that at its next start, but not a copy of the whole disk put back, nor
a backup made before 0.6.1.

## Moving to a new machine

1. On the old machine: `sudo moose backup`, then `sudo moose uninstall`,
   which stops the server and keeps its data.
2. Copy the newest folder in `/opt/comvoip/backups` to the new machine, with
   everything in it (`rsync -aH`).
3. Point your domain's DNS record at the new machine.
4. On the new machine, with Docker installed:

```sh
curl -fsSL https://raw.githubusercontent.com/commvnist/ComVOIP/main/deploy/install.sh | sudo sh -s restore /root/20261219T101500Z
```

People's apps carry on by themselves once DNS points at the new machine. The
same command brings a server back after its machine is lost.

## Checking what you run

Releases from v0.3.0 on are signed, and rebuild from source to the same
bytes. [releases.md](releases.md) says how to check a release's signature,
rebuild it yourself, and compare the server in your image with it.

## Pinning a release

By default the server runs `ghcr.io/commvnist/comvoip:latest`, the newest
build of `main`, and each update moves to it. A published release also has
an image under its version, such as `ghcr.io/commvnist/comvoip:v0.6.2`.

**Check first that the release is published.** This page names v0.6.2 ahead
of that: when 0.6.2 was merged it had no tag and no image, and the commands
below fail until it has both. It is published once
`docker pull ghcr.io/commvnist/comvoip:v0.6.2` works and `v0.6.2` is among
the repository's tags.

A release's image expects the `compose.yaml` of the same release, so pin
both: `COMVOIP_IMAGE` names the image, and `COMVOIP_SOURCE` the release's
`deploy` folder to take the stack's files from. To install a release:

```sh
curl -fsSL https://raw.githubusercontent.com/commvnist/ComVOIP/v0.6.2/deploy/install.sh | sudo COMVOIP_IMAGE=ghcr.io/commvnist/comvoip:v0.6.2 COMVOIP_SOURCE=https://raw.githubusercontent.com/commvnist/ComVOIP/v0.6.2/deploy sh -s chat.example.org
```

The installer keeps `COMVOIP_IMAGE` in `/opt/comvoip/.env`; it doesn't keep
`COMVOIP_SOURCE`, so give that on every update. To pin a server that is
already installed, or to move to a later release, set `COMVOIP_IMAGE` in
`.env` to the release's image yourself (an update doesn't replace a value
`.env` already has), then update from that release:

```sh
sudo COMVOIP_SOURCE=https://raw.githubusercontent.com/commvnist/ComVOIP/v0.6.2/deploy sh /opt/comvoip/install.sh --update
```

To follow `main` again, delete the `COMVOIP_IMAGE` line from `.env` and run
the update command without `COMVOIP_SOURCE`. Read
[CHANGELOG.md](../CHANGELOG.md) before moving back to an earlier release.
A server updated past 0.1.0 can't move back to 0.1.0: its database no
longer has a key 0.1.0 needs to store members' key requests.

## Where things live

Everything is in `/opt/comvoip`: `compose.yaml`, `Caddyfile`, `livekit.yaml`,
`.env` with the generated database password and LiveKit key (readable
only by root), and `backups` (also readable only by root). The data is in
Docker volumes: `comvoip_postgres` holds the server's database,
`comvoip_media` the files members attach, and `comvoip_caddy_data` its HTTPS
certificates. Messages and files are
end-to-end encrypted: the server can't read them.

## What the server keeps about people

By default the server keeps as little as it can about who uses it. It writes
no client's network address to its logs or its database, and when someone
deletes a friend request or invite from their inbox, it forgets who sent it.
Caddy keeps no log of visits. It notes a request only when it fails on the
way, as while the server restarts: when, which method, and what went wrong,
never who asked or the address asked for. Servers before 0.6.1 noted those
too; see the [changelog](../CHANGELOG.md) for clearing them. Its rate limits by network address
live in memory only and reset when it restarts. Backups hold what the
server held when they were taken: up to 4 weeks of it here, and as long as
you keep the copies you make.

A ban holds the banned person's identity. To also hold, for 30 days, the
network they last connected from, so that joining from it needs an invite
made after the ban, set `COMVOIP_NETWORK_BANS=true` in `/opt/comvoip/.env`
and run the update command. The server then keeps each member's last
network address for 30 days. Carrier networks share addresses between many
people, so this can catch others too. Turning it off again deletes every
address it kept, the next time the server starts.

## Files

Members can attach files of up to 100 MB. To change that, run
`sudo moose set COMVOIP_MAX_FILE_MB=200`, say.
All files together are capped by `COMVOIP_MEDIA_MAX_GB`, which the installer
sets to half the disk space free when it installs (or on the first update
that brings attachments), so files never fill
the disk the database needs. Once the cap is reached, members are told the
server is out of space for files, and text keeps working. To allow more
(after adding disk space, say), raise it in `.env` and run the update
command; the installer keeps the value you set.

A quarter of the cap is kept for your community's channels, and a quarter
of the rest for your members' conversations. Files in conversations are
refused once their part is full. Raise the cap if your people mostly write
each other directly. Of what is left, no one person or other server takes
more than a share. If your conversations already held more than their
part when you updated to 0.7, their files are still taken for 30 days,
and the log says each day how many are left. In the last quarter of the
cap, the 1 GB of files each person may start an hour shrinks as space
runs out.

## Notifications

Members turn notifications on in the app's Settings. With the app closed,
your server wakes their devices with standard Web Push (RFC 8030, 8291 and
8292): a browser's own push service (Google's for Chrome and Android's
Chrome, Mozilla's for Firefox, Apple's for Safari) or a UnifiedPush
distributor such as ntfy delivers it. Nothing to set up, and no account with
anyone: the server makes its own push key (VAPID) on first start and keeps
it in the database.

A push carries no message: only which of the device's wake tokens woke it
and whether it was a message or a mention, encrypted to the device and
padded to one size. The push service sees when a device is woken and which home server sent the push, nothing else. Servers send these wakes to their members'
homes over HTTPS (`POST /v1/push/wake`); the home pushes to its own
accounts' devices only. The server holding a community learns which
members each message mentions, so it can wake them; it stores none of it.

Pushes need outbound HTTPS from the server to the push services, which a
default install has. The desktop app shows notifications only while it
runs.

## Calls on restricted networks

Call media goes straight to your server: over UDP 7882, or over TCP 7881
where UDP is blocked. A network that lets out only HTTPS (port 443),
as some offices and hotels do, blocks both, and calls from it fail while
text keeps working.

LiveKit has a TURN server built in that can carry calls over more ports,
off by default. To turn it on for UDP port 3478, which some networks
allow when they block 7882, write `/opt/comvoip/compose.turn.yaml`:

```yaml
services:
  livekit:
    environment:
      LIVEKIT_TURN_ENABLED: "true"
      LIVEKIT_TURN_DOMAIN: ${COMVOIP_DOMAIN}
      LIVEKIT_TURN_UDP_PORT: "3478"
    ports:
      - "3478:3478/udp"
```

then add this line to `/opt/comvoip/.env`, open UDP 3478 in any
firewall in front of the machine, and run the update command:

```sh
COMPOSE_FILE=compose.yaml:compose.turn.yaml
```

Updates replace `compose.yaml`, `Caddyfile` and `livekit.yaml`, but not
this file or `.env`, so the setting stays. Once it runs,
`cd /opt/comvoip && sudo docker compose logs livekit | grep 'Starting TURN server'`
shows LiveKit's TURN server started.
Clients reach TURN at your domain, so its DNS record must point at this
machine, not at a proxy. To turn it off, delete the `COMPOSE_FILE` line
and run the update command.

TURN over TLS on port 443, which gets calls through networks that allow
only HTTPS, isn't available in this stack: Caddy holds port 443, and
sharing it with TURN needs routing by TLS server name (a Caddy built with
the layer4 module, and a `turn.` name of its own), or a second public
address for TURN.

## Calls for other servers

A conversation's call can run on the call service of one of its members'
homes, or of a server in the hosting server's network that keeps copies of
it (see "Server networks"), when that is nearer to its callers than the
server hosting the conversation. Your server answers such calls only for
its own accounts and the members of its community, or for calls a server
in its network vouches for, and only for calls another server vouches for
with its server key; the call's encryption keys still come from its
callers alone. To keep every call of your server on your own call service
and run none for other servers, set `COMVOIP_FEDERATED_CALLS=false` in
`/opt/comvoip/.env` and run the update command.

A member of a conversation can move it to the home server of one of its
members, for example when the server hosting it is slow for them. Your
server then copies the conversation, still encrypted, from the server
hosting it, and serves it once a member signs the move; a conversation
hosted on your server can move away the same way, and your server keeps
what it stored of it for a week after it moved. Your server takes a
conversation only when one of its members has an account on your server,
one conversation at a time for each such account, and at most a tenth of
`COMVOIP_MEDIA_MAX_GB` for each conversation, messages and files together.
It answers other servers only about conversations whose members it is home
to, or that a member asked it to copy for another server, and a
conversation moves at most once a week. To keep
conversations where they were started, set `COMVOIP_HUB_MOVES=false` in
`/opt/comvoip/.env` and run the update command.

Your server also keeps a copy of each conversation hosted elsewhere that
one of its accounts is in, still encrypted, kept up to date within
seconds, so its members still read the conversation's history when the
server hosting it is down or gone. Each copy is held to the same tenth of
`COMVOIP_MEDIA_MAX_GB`, at most 500 for each account, and its files count
towards `COMVOIP_MEDIA_MAX_GB`. A copy is deleted once no member of the
conversation has an account on your server, or once any member turns
copies on members' servers off for that conversation; your server can't
make other servers delete theirs. Copies let your server see who is in
those conversations and when messages are sent, as the hosting server
does, but not what they say. To keep no copies, set
`COMVOIP_REPLICAS=false` in `/opt/comvoip/.env` and run the update
command: the copies your server holds are then deleted.

When the server hosting a conversation has been out of reach from your
server for 15 minutes, a member at home on your server can take the
conversation over to your server's copy, so its members can send again:
your server then hosts it, as after a move. Such a takeover counts as the
conversation's move for the week, unless most members signed that they
couldn't reach the old server either. Within a week of the conversation's
last move, your server takes it over only when the home servers of all
its other members can't reach the old server either: it asks each, for
at most 5 seconds, and one that doesn't answer counts as cut off too. Your server then tells the old
server, and every server keeping a copy, until each answers. If the old
server was only cut off and took changes meanwhile, the takeover still
wins, unless the member who signed it was removed on the old server's
side or that side moved the conversation itself; the side that loses
stops taking writes, its members' apps move to the side that won, and
copies that took the losing side are deleted and copied again. Until a
member's app carries over what the losing side removed (members kicked
or banned, permissions taken), the side that won holds members to it.
An old server that can still be reached refuses a takeover within a
week of the conversation's last move, unless most members signed or no
other member reached it meanwhile (by sending it something, or by their
home server keeping its copy up to date from it), and one by a member
who sent it something after they reported it out of reach. Your server
then gives way to the old server, as when the old server's side wins:
it stops taking writes there, its members' apps move back to the old
server and send their texts again, and copies that took the takeover are
deleted and copied again. A copy your server keeps of a conversation whose server it can
still reach stays with that server when told of a takeover, and follows
it only once that server takes it or can't be reached. Your server
answers about a takeover only to servers that
conversation's log names. A community whose copy your server keeps for
your network is taken over the same way, by a member with "Manage
server"; such a takeover needs reports from more than half of all its
members (bots aside) to happen within a week of its last move, unless every other
server keeping its copy can't reach its server either. If your server's
own community is taken over elsewhere while your server was cut off, it
gives way the same way once back: it keeps its accounts, sign-in and
conversations, as after a move. To take no conversations or communities
over, set `COMVOIP_FAILOVER=false` in `/opt/comvoip/.env` and run the
update command; your server still settles takeovers made elsewhere, and
members can still move conversations by hand.

For the conversations it keeps a copy of, your server also passes its
accounts' traffic on to the server hosting each one, so their apps need
one connection, to your server, rather than one to every server their
conversations are on. Each request is signed by the member's device for
the hosting server, which checks it as if the device had connected
directly, so your server can't make or repeat a request its members
didn't; it sees what the hosting server would see of them (who sends
when, and how much), not what they say. In the same way, the servers
your members are at home on pass their traffic on to the conversations
your server hosts, at up to 20 requests a second for each device and up
to 10,000 open conversations for each of those servers at once, in each
server process (past that, their apps connect directly). Files and calls
still go to the hosting server directly. To have apps connect
to every conversation's server themselves, and to take no traffic
passed on by other servers, set `COMVOIP_RELAY=false` in
`/opt/comvoip/.env` and run the update command.

Apps move a conversation by themselves to the server nearest its members
once it has been clearly nearer for a day, among the servers that would
take it. Your server publishes how busy it is at
`/.well-known/comvoip/load` (the share of CPU it left unused over the last
minute, signed with its server key), and apps pass it over while it has
less than a tenth spare.

Your server can also host conversations for people who aren't at home on
it but all belong to its community, so that members who share your
community can talk through your server when it is the nearest for all of
them. This costs your server bandwidth and storage for people it isn't
home to, so it is off unless you set `COMVOIP_HOST_FOR_MEMBERS=true` in
`/opt/comvoip/.env` and run the update command. Each such conversation
counts against the member who asked for it as one of the 500
conversations an account may keep, one copy at a time, within the same
size bounds. Once your community moves to another server, your server
hosts no more such conversations: the new server keeps its members.

## Open sign-up

By default only people with an invite (and you, by the setup link) can make
an account on your server. To let anyone make one from its front page, set
`COMVOIP_OPEN_SIGNUP=true` in `/opt/comvoip/.env` and run the update
command. Accounts made that way join no community: they can add friends,
talk with them and join communities by invite, yours included, but your
community still needs an invite. Each network can make at most 3 accounts
an hour this way, per server process. There is no other check that a person, rather than a
script, is signing up, so turn it on only if you're prepared to remove
accounts made in bulk.

## Server networks

Servers can join into a network so that each keeps copies of the others'
conversations, still encrypted, and their history outlives any one of
them. One server keeps the network's list. Its operator lists the other
servers in `/opt/comvoip/.env`, comma-separated, and runs the update
command:

```sh
COMVOIP_NETWORK_SERVERS=friend.example.net,other.example.com
```

then prints the network's invite and sends it to the other operators:

```sh
cd /opt/comvoip && sudo docker compose exec comvoipd comvoipd network-invite
```

Each other operator pastes the invite into their own `.env` and runs the
update command:

```sh
COMVOIP_NETWORK=comvoip-network:…#chat.example.org
```

A server is in the network while the keeping server lists it and its own
`.env` names the invite; servers notice a change within the hour. Members
of a conversation hosted on a server in a network then see "Keep copies on
chat.example.org's network" (naming that server) under the conversation's
server: any member turns it on, which names the network's servers in the
conversation's signed log, and each of them copies it within a minute and
keeps it up to date, as a member's home does (the same bounds, at most 500
for each server hosting them). While the hosting server can't be reached,
members read the conversation's history from those copies, and once it has
been out of reach for 15 minutes a member's app can move the conversation
to the server whose copy it reads, which then hosts it, as a member's home
server would. Any member can turn it off again ("Stop keeping copies on the
network"), and those servers then delete their copies. They see who is in
those conversations and when messages are sent, as the hosting server
does, but not what they say.

To leave a network, remove `COMVOIP_NETWORK` (or, on the keeping server,
the server from `COMVOIP_NETWORK_SERVERS`) and run the update command: the
copies kept for the network are deleted within about 70 minutes. Your server
can't make other servers delete theirs. A server keeps no copies for its
network while `COMVOIP_REPLICAS=false`.

The servers of a network also keep copies of each other's communities
once the community's log names them: a member with the "Manage community"
permission names them, never members' home servers. A server keeping one
sees the community's whole log (its name, channels, roles, members and
their nicknames, and its invites, though never a code that still lets
anyone join) and when messages are sent, as the community's own server does,
but not what they say. Apps don't offer this yet.

A member with "Manage community" can also move the community to a server
keeping its copy, which then hosts it; members' apps follow it there. Your
server keeps its accounts, sign-in and the conversations it hosts, and
keeps serving the community's history, but takes no more changes to it,
and makes no more accounts by its invites: an old invite link sends people
to the new server, with the same code. A server that a community moved to
makes accounts for people invited to it, and lets members move their
account there, as for its own community. To make accounts only for your
own community, set this in `/opt/comvoip/.env` and run the update command:

```sh
COMVOIP_ACCOUNTS_FOR_HOSTED=false
```

People invited to a community that moved to your server then make their
account on another server and join from there.

## Limits per network

A server holds at most 256 signed-in connections of its community's
members from one network (an IPv4 address or IPv6 /64) and 512 from one
IPv6 /56, and 8 and 16 for people who aren't members. A larger crowd
behind one address, such as a big school on one carrier NAT, sees some
devices refused with "too many requests" until others close.

Each server process works on at most 5,000 requests at once, and 2,000 from
one IPv4 address or IPv6 /56, uploads included. Past that the request that
has been moving the fewest bytes lately ends, so unfinished requests kept
open on purpose make room for new ones. Requests the server itself is still
working on don't end, so those that can wait for long have limits of their
own: at most 100 from one IPv4 address or IPv6 /56, and 1,000 in all, wait
for the card of a server not known here yet; more are told to try again in
a moment. `/healthz` and people's connections are answered in any case. A
request other than an upload has a minute to arrive, and longer if it is
large. The log says when requests start being ended.

## Limits on a community's log

Changes to a community or group (who is in it, its channels, roles and
invites, names, deleted messages) go in a log every member's app reads and
which is never pruned. Past 64 MiB or 100,000 changes it can't move to
another server. Limits make filling it take days, not minutes:

- A member may write 200 changes or 128 KiB at once, which come back over
  12 hours; someone who manages the community, 5,000 or 4 MiB.
- People who joined within the last day may write 10,000 changes or 8 MiB
  a day together, joining included. Members who joined earlier and manage
  nothing have as much together, apart from that.
- Removing a device, and moving to a new key after a theft, have room of
  their own: 10 changes or 24 KiB each per person and 12 hours, and 1,000
  or 1 MiB a day for each of those two groups together. The first move in
  30 days has another 2,000 or 2 MiB, so holding those up takes over 100
  accounts, and as many new ones each day. A new recovery key counts as
  any other change.

People who manage the community share no limit with others, so a flood
can't keep them from ending it.

What doesn't fit waits and goes through later, or the app says when to try
again. The server's log has one warning for each spell in which a limit is
met. For a limit people share, `most` names the keys that wrote the most.
If it is about people who joined within the last day, close the invites
they came by and remove them: until then other newcomers may have to wait,
but nobody else does. If it is about members without a role that manages,
look at those it names, and remove the ones that mean to fill the log.

Act on these warnings. The limits slow a flood down; they don't end it.
Accounts made a day ahead can still hold up what members who manage nothing
change, such as a nickname, an invite or a new or removed device, until you
remove them and the room comes back. A flood that goes on without pause
from both groups fills the log in about two days.

"Joined" is when this server stored it. A community that moves to another
server starts there with nothing spent and no newcomers; after restoring
an old backup, people whose joining the backup didn't hold count as
newcomers for a day.

## More capacity

To spread the load over several server processes, set `COMVOIP_PROCESSES=2`
(or more) in `/opt/comvoip/.env` and run the update command. They share
events through Valkey, and updates keep the count.

Each open app or browser tab keeps a connection, and each connection holds
an open file in the server process. As it starts, the server raises its
limit to the most Docker allows and logs it ("open files"). Where that is
low, the log warns "nearly out of open files" at four fifths of it; beyond
it nobody else can connect. Where it is high, as Docker usually has it,
other limits come first and the log doesn't warn of them: one process takes
about 28,000 connections through Caddy, and a machine with little memory
fewer. More processes raise the first; only more memory helps with the
second.

Channels whose readers are the same people share one encryption group, so
someone joining is added once rather than once per channel. Should that
ever need turning off, set `COMVOIP_GROUP_MODE=per-channel` in `.env` and
run the update command; apps then give each channel a group of its own
again.

## Bots and webhooks

A community's admins can add bots (members with keys of their own, run by
whoever set them up with `comvoip-bot`) and incoming webhooks; see
[bots.md](bots.md). Servers take neither until you turn them on: set
`COMVOIP_BOTS=true` in `/opt/comvoip/.env` and run the update command.

Turn them on only once your members' desktop and Android apps are on a
release whose changelog lists bots and webhooks (the first release after
0.3.0). An older app can't read a community's log once it holds a bot or
a webhook, and stops at that entry until it is updated; the web app
updates with the server.

While they are off, the server refuses adding a bot or making a webhook,
and every webhook URL answers 404. Removing a bot and deleting a webhook
always work, so turning the switch off again stops new ones without
stranding the ones that exist.

Posts to a webhook reach the server unencrypted and wait in its database
for a member's app, or the webhook's bot, to encrypt them into the
channel: at most 100 per webhook, for at most a day. The server never logs
a webhook URL, whose last part is its secret, and from 0.6.1 on neither does
the bundled Caddy. If you put another proxy in front, keep it from logging
`/v1/hooks/` paths, and the `access_token` in `/livekit/` ones. The
limits on webhook posts (30 a minute each, bursts of 10) and bot messages
(1 a second, bursts of 10) are counted per server process.
