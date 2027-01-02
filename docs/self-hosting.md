# Hosting a Moose server

- [Before you start](#before-you-start): the machine, Docker, the name
- [Install](#install)
- [Day to day](#day-to-day): the commands, the settings most people look for, and [what the app tells you](#what-the-app-tells-you)
- [Updating](#updating), going back a version, and [new versions at night](#new-versions-at-night)
- [Backups](#backups), [their key](#the-key-to-your-backups), [copies elsewhere](#copies-on-another-machine), [putting one back](#putting-a-backup-back), [a new machine](#moving-to-a-new-machine)
- [When something is wrong](#when-something-is-wrong), and [what members may ask you](#what-members-may-ask-you)
- [Stopping the server for a while](#stopping-the-server-for-a-while)
- [Taking the server down](#taking-the-server-down)
- [Every setting](#every-setting)
- [More](#more): checking what you run, building it yourself, calls on strict networks, privacy, bots

## Before you start

**A machine.** Any Linux server, rented or at home, with a 64-bit Intel or
AMD processor, and not an ARM one, as in a Raspberry Pi or many of the
cheapest rented machines. It needs systemd, which Ubuntu, Debian, Fedora and
most others have, and Linux 4.10 or newer (`uname -r` says which you have).
2 GB of memory is ample for a quiet server, and for a video call of eight. The
software takes about 1.2 GB of disk, and an update needs 2 GB free besides, and
room for a second copy of the database; members' files take what you allow them,
and backups come on top.

**Docker,** version 25 or later, with Compose:

| On | Run |
|---|---|
| Ubuntu | `sudo apt install docker.io docker-compose-v2` |
| Debian 13 | `sudo apt install docker.io docker-compose` |
| Debian 12 and others | Docker's own packages: [docs.docker.com/engine/install](https://docs.docker.com/engine/install/) |

`docker version` says which you have. If it is older, take Docker's own
packages.

**A place for a key.** The server makes encrypted backups, and the install shows
you the one key that opens them. Have your password manager open, or pen and
paper.

**A name,** such as `chat.example.org`, in a domain you own. Where you manage
the domain's DNS, add a record of type A with that name and your machine's
public address, such as 203.0.113.7 (and one of type AAAA if the machine has
IPv6). If you use a proxy such as Cloudflare's, turn it off for this name
("DNS only"). **Choose a name you'll keep:** members' accounts and invite
links carry it, so it can't change later. One machine runs one server.

**Open ports.** If your provider or router has a firewall, let these in:

| Port | For |
|---|---|
| TCP 80 and 443, UDP 443 | the app, over HTTPS, and calls where a network allows only that |
| TCP 7881, UDP 7882 | calls |

A firewall on the machine itself, such as `ufw`, usually doesn't stop these,
since Docker opens them ahead of it.

You need no email server and no account with anyone. There is no sign-in
with other services (single sign-on).

## Install

```sh
curl -fLO https://github.com/commvnist/Moose/releases/latest/download/install.sh
sudo sh install.sh chat.example.org
```

This installs the newest [release](https://github.com/commvnist/Moose/releases):
the server (about 50 MB to download), then PostgreSQL, LiveKit and
Caddy (about 210 MB). The script checks that the release is signed with the
project's key, takes the program `moose-host` from it and starts that, which does the rest. Nobody has checked the script
itself: [Checking what you run](#checking-what-you-run) says how you can,
before you start it. It needs `curl` and `ssh-keygen`, which most systems
have (the packages `curl` and `openssh-client`; OpenSSH 8.1 or later). To run
what you built from source instead, see
[Building it yourself](#building-it-yourself).

What happens then:

1. It looks whether this machine has what it needs, and whether the name leads
   here. If something is missing it says what, and stops with nothing changed.
2. It shows **the key to your backups**. Save it, and not only on this machine,
   then paste it back. Without it nobody can open a backup, you neither:
   [more about it](#the-key-to-your-backups).
3. It asks whether new versions may [install themselves at
   night](#new-versions-at-night). Type `yes` or `no`; you can change it later.
4. It downloads the server, starts it with HTTPS, and prints a link. Open the
   link to set the server up and become its owner. It works once; until someone
   opens it, running the same command again prints a new one.

If the install is cut off or the server doesn't start, what it made is taken
away again, and you can type the same command once more.

It doesn't install beside something it could harm. It stops where the machine
has a server already, backups of one in `/opt/moose/backups`, or messages or
files of one in Docker's volumes, and says what to do with them. A server of
version 0.19.0 or before isn't taken over: remove it first.

A script can give settings after the name, such as `MOOSE_BOTS=true`, and the
key with `--key-file /root/key`, a file with a key you made before. Where nobody
sits at a terminal the third question isn't asked either, and new versions don't
install themselves until you turn that on.

**It says that the name didn't get to this machine,** though everything is right?
Behind some home routers a machine can't use its own public name. Run the command again
with `--skip-dns-check` at the end, and open the server on a phone off your
Wi-Fi.

**Calls go to the address the name points at** when you install. If the
machine has another public address, or its address changes, set it:
`sudo moose set MOOSE_PUBLIC_IP=203.0.113.7`.

## Day to day

| Type | To |
|---|---|
| `sudo moose doctor` | see how the server is doing, and what to mend |
| `sudo moose update` | start a newer version (see [Updating](#updating)) |
| `sudo moose rollback` | go back to the version before |
| `sudo moose auto-update on` | have new versions [installed at night](#new-versions-at-night) |
| `sudo moose releases` | see the newest release this server saw, [to compare with other people's](releases.md#the-list-of-all-releases) |
| `sudo moose backup` | back up now; it also happens each hour |
| `sudo moose backup-copy` | copy the backups [to another machine](#copies-on-another-machine) too |
| `sudo moose backup-key` | see which key [opens the backups](#the-key-to-your-backups), try yours, or make another |
| `sudo moose restore` | put a backup back, here or on a new machine |
| `sudo moose export`, `import` | take the server [to another machine](#moving-to-a-new-machine) |
| `sudo moose notice` | send a test to the address that [hears of trouble](#word-to-an-address-of-yours) |
| `sudo moose set` | see the settings, and `set NAME=value` to change one |
| `sudo moose start` | start the server, or a part of it that doesn't run; also after you changed `.env` by hand |
| `sudo moose stop` | stop it [until you start it again](#stopping-the-server-for-a-while) |
| `sudo moose logs` | read what the server wrote in the last 2 days |
| `sudo moose private` | [hide the server](#private-mode) from anyone without its link |
| `sudo moose accounts` | see the accounts here, and [suspend or delete one](#suspending-or-deleting-an-account) |
| `sudo moose uninstall` | [take the server down](#taking-the-server-down); its data stays |

Every command checks what it can before it changes anything, can be run
again, and says whether your data is safe and what to type next. Only one
change runs at a time. Each step of a change is written down before it is made.
So if the power goes or the connection breaks in the middle of one, the machine
ends it or undoes it by itself, within a minute or so of being on again.

For scripts: a command ends with 0 when it was done, 1 when it wasn't, 2 when it
was typed wrong, and 3 when a change is half done and goes on by itself.

Another program is called `moose` too. If the machine has it, the installer
leaves it alone and says so: use `sudo /opt/moose/bin/moose-host` then wherever this
guide says `sudo moose`.

Some settings people look for (all are [below](#every-setting)):

- **Let anyone sign up:** `sudo moose set MOOSE_OPEN_SIGNUP=true`. By
  default an account here takes an invite. Accounts made without one join no
  community: they can add friends, talk with them and join communities by
  invite. Each network can make at most 3 accounts an hour this way, per
  server process. Nothing else checks that a person is signing up, and
  accounts are [suspended or deleted](#suspending-or-deleting-an-account)
  one at a time, so turn it on only where you share the address with people
  you know.
- **Bigger files:** `sudo moose set MOOSE_MAX_FILE_MB=200`.
- **More room for files:** `sudo moose set MOOSE_MEDIA_MAX_GB=50`. The
  installer allows half of the disk space that is free when it installs, and
  leaves the rest to the database and the [backups](#backups), which keep
  some of the files members delete. At the limit, members are told the server
  is out of space for files, and text keeps working.
  A quarter of the limit is kept for your community's channels, and a
  quarter of the rest for your members' conversations. Files in
  conversations are refused once their part is full, so raise the limit if
  your people mostly write each other directly. Of what is left, no one
  person takes more than a share: what someone sent in
  conversations counts for 30 to 60 days, or until it disappears by itself
  if that is sooner. It counts no longer once they delete it. Files that others
  delete, or that go when a report is closed, go on counting for that time,
  since the server doesn't keep who sent them. In the last quarter of the
  limit, the 1 GB of files each person may start an hour shrinks as space
  runs out.
- **Libraries keep every version** until someone deletes it: neither
  disappearing messages nor the community's retention removes them, and
  backups hold their files too. Libraries may fill
  half of `MOOSE_MEDIA_MAX_GB`, and take nothing once all files fill three
  quarters of it, so that chat goes on. One library file is at most
  `MOOSE_MAX_LIBRARY_FILE_MB`, or what that half holds if that is less, never
  over 45,000 MB, and
  one person may upload four files of that size an hour. A release has up to
  `MOOSE_MAX_RELEASE_FILES` files. One that someone didn't finish is cleared
  a day after its last upload, and after a week at most.
  **Settings › Your server** shows what libraries use.

**Handing the community over.** To make someone else its owner, open them in
the member list, press **Hand over…** and enter your recovery key. They then
see "Become the owner…" above the channels, and it is theirs once they
accept. Until then you can take the offer back; after that, only they can
give it back to you. You stay a member with the roles you have, and can
leave; whoever takes over should look at which roles that is. If you hold no
role, give yourself one first to keep more than what every member may do. If
only you can see a channel, give them access before you hand over, or they
can't read what is in it. This changes who runs the community,
not who runs the machine: `sudo moose` and the settings stay with
whoever can sign in there.

Notifications need no setting up, unless members use an ntfy server of their
own (see [Notifications](#notifications)).

### What the app tells you

**Settings › Your server** shows the owner how the machine stands: when it was
last backed up, where the backups are, whether calls and the disk are well,
which version runs and which comes next. Beside each is the command that
changes it, and there are two buttons:

- **Back up now** starts a backup within a minute, at most one an hour. Pressed
  sooner, it is made once the hour is over.
- **Install tonight** installs the version named there at the next
  `MOOSE_UPDATE_TIME`, without the rest of [its wait](#new-versions-at-night), also where new
  versions don't install themselves. It must have been out for 12 hours, and be
  offered unchanged.

The server's program can't do either itself. It writes a byte into a file in
`/opt/moose/asked`, and a job of the machine looks there each minute. So
someone who took over that program could have these two done, and nothing else;
the version is one signed with the release key that the machine found by itself.
That job is `moose-tick.timer`, and all else that happens by itself hangs on it
too: backups, their copies, new versions at night, ending a change that was cut
off, and starting a part of the server again that hangs. So don't turn it off.
If it stops, the app says after an hour that nothing looks after the server.

When something needs you, the app shows one line about it to the owner of the server's community,
with what to do. **OK** puts it away until something new is wrong. Its other
administrators are told one thing: after a week of trouble, that the owner is
needed, not why.

| The app says | What to do |
|---|---|
| A release hides another one from your server, or the version it runs is missing among the releases | Install nothing. `sudo moose releases` shows what was found, and [releases.md](releases.md#if-a-release-is-refused) what it means |
| Nothing has looked after the server since some hour | `sudo moose doctor` says how to start the job again that looks after it each minute |
| A change of the server is half done | Nothing at first: it goes on by itself. `sudo moose doctor` shows how the server is |
| The database, the calls, the server or HTTPS isn't well | `sudo moose doctor` names the part and what helps |
| The last backup failed, or none was made for some hours | `sudo moose doctor` says why and what helps |
| The disk is 90, 95 or 99% full | Free some space or add a disk: once it's full, nobody can send |
| The certificate wasn't renewed, with the day it ends | `sudo moose doctor` says why. Once it ends, nobody who reaches the server directly can use it, nor anyone through a proxy of yours that checks it, as Cloudflare's "Full (strict)" does. The line goes a minute after it was renewed |
| The backups don't get to your other machine | `sudo moose doctor` |
| A change was cut off, so it was undone | `sudo moose doctor` shows how the server is now |
| A new version didn't start, or the update at night didn't work | `sudo moose update` tries again and says why |
| It can't be told which versions are out, for 3 days | `sudo moose update` tries and says why not. Until then no new version is installed at night |
| A new version is out | `sudo moose update --newest` installs it |

A failed backup is told at once where waiting doesn't help: the disk is full,
the key is damaged, or the newest backup can't be read. Anything else is tried
again first, and told after 2 hours; copies that don't get through, after a day.

To know of new versions, the server asks GitHub each night which one is the
newest, as `sudo moose update` does, and changes nothing. One you built
yourself doesn't ask. An old server in private mode that came back with
another link isn't noticed, so nothing is said of it. If the server is down
altogether, the app can't say why: [start here](#when-something-is-wrong).

### Word to an address of yours

The server can also tell an address of yours, such as a topic at
[ntfy](https://ntfy.sh) that your phone follows:

```sh
sudo moose set MOOSE_NOTICE_URL
sudo moose notice
```

The first line asks for the address, such as
`https://ntfy.example.org/a-long-random-name`. It isn't typed behind the name, as
it would then stay in the list of what you typed. The second sends a test.
`sudo moose set MOOSE_NOTICE_URL=` ends it. From then on the address gets a sentence of
plain text, by `POST`, once something in the list above has been wrong for 10
minutes, or the server's clock went far ahead, and again each week while that
lasts. New versions that are out count only where they should have installed
themselves and didn't for a week. Of a certificate that wasn't renewed it is told once, about
three weeks before it ends. It says nothing of your server's name, its members or what
they write, since whoever runs the service at that address can read it. Whoever knows
the address can too, so make it hard to guess. It has to be `https://` with a
name, and is only reached on the public internet, never in your own network.

A server that is down can't say so. For that, have a service elsewhere ask
`https://chat.example.org/healthz` every few minutes; it answers `ok` while all
is well. In [private mode](#private-mode) that address is hidden from strangers.

## Private mode

Anyone who opens your server's address sees that it is a Moose server. In
private mode they get an empty page instead, and "not found" at every other
address, as from a web server with nothing on it. Only someone with your
server's link gets further. It is off unless you turn it on.

| Type | To |
|---|---|
| `sudo moose private on` | hide the server; it first says who would be shut out |
| `sudo moose private link` | see the link |
| `sudo moose private new-link` | make another link; the old one goes on working beside it |
| `sudo moose private forget-old` | end the old link |
| `sudo moose private off` | let anyone see the server again |

The link looks like `https://chat.example.org/`, with 32 letters and digits
and a `/` after it. It signs nobody in, and lets nobody make an account who
couldn't before: it only shows that the server is there. Invites and the
setup link have it in them. The browser of someone who came by it keeps it in
a cookie, which the server's own page can read: so an invite opened in a
browser can be passed on to the visitor's app. Pages on other ports of the same
name can read it too, so run nothing there that you don't trust with the link.

**Who gets in.** People who are signed in stay signed in, if their app has
been open since the server was updated to a version with private mode: each
app learns the link by itself then. So update first, and turn private mode on
some days later. `private on` says how many devices haven't learned it, and
asks before it goes on. For each of those, and for each new device, open the
link there; in the desktop and Android apps, paste it where they ask for a
server's address. The same goes for a browser whose data was cleared. An app put on an
iPhone's home screen takes it along from the browser from iOS 17.2.

Invite links made before stop working, so make new ones. A bot needs the new
address too: what stands after the `/` in your link goes right after the
server's name (`https://chat.example.org/<the 32 characters>/v1/…`).

**If the link got out,** `sudo moose private new-link` makes another, and
people's apps change over the next time they are open. Bots and open invites
don't: those with the old link in their address stop when it ends. So give
bots the new address and make new invites, give people's apps some days, then
type `sudo moose private forget-old`. It says how many devices don't know the new
link yet, and asks. Until you have ended the old link you can't make a third.

If the server doesn't run with the new link, that change is undone, and nobody is
shut out. Type `sudo moose private new-link` again: it goes on with the link it
had made.

If someone shouldn't have the new link, see to that before you make it: ban
them from the community, or type `sudo moose accounts suspend <name>`. A banned
account doesn't get the new link, and is out once the old one ends; lifting the
ban gives it the link. Removing someone without a ban isn't enough.
If you see your own server's empty page, `sudo moose private link` on its
machine always shows the way in.

**Backups.** After each of these changes a backup is started, so that restoring
the newest one on another machine brings the server back as it is now, and not
with a link you ended. If it can't be started, the change stays and the command
says so.

**What stays visible.** Private mode hides what the server is, not that a
machine is there:

- Its name: in DNS, in the public logs of certificates (for good, also those
  from before), and in each connection to it.
- A web server (Caddy, which many sites use) with an empty page, and an open
  TCP port 7881, for calls. UDP 7882 answers only someone who was let into a
  call. To anyone else it stays silent. With `MOOSE_CALLS_ON_443`, which new
  servers have on, port 443 also takes what begins as a call does, so one
  packet there shows a call server as an open 7881 does. To avoid both, turn
  it off and close TCP 7881; calls then need UDP.
- Traffic: who connects, when and how much. A call looks like a call.
- What search engines, archives or people saw before you turned it on.
- To the services that deliver notifications, the server's name; to GitHub,
  that it asks for updates, which it does each day.
- To everyone who ever had the link, that the server is there. A new link
  doesn't make them forget.
- On a device that opened the link: the browser may keep it in its history,
  and so does the chat it was sent in.

On the server's machine the link is in `/opt/moose/.env` and in the copies of it
under `/opt/moose/sets`, and in the configuration Caddy saves for itself, in its
volume `moose_caddy_config`. In backups it is encrypted. Whoever can read those has it.

If another web server or proxy of yours stands in front, only that one can
hide what it answers by itself. `sudo moose doctor` asks as a stranger would
and says when something shows. One that takes the place of Moose's own Caddy
has to set the header `Moose-Way` to the link's 32 characters where a request's
path starts with them, and remove it everywhere else: without it, someone who
isn't given the link, such as a banned account, can't join calls.

## Updating

```sh
sudo moose update
```

It downloads the newest release (about 50 MB, or about 130 KB if there is
nothing new) and checks it: signed with the release key, every file as it
was signed, and no older than any version that has run here. If any of this is
wrong, it says so and stops before it uses or changes anything. What to do
then is in [releases.md](releases.md#if-a-release-is-refused).

Then, in this order:

1. It looks whether the new version takes your settings, and whether the disk
   has room for a second copy of the database and 1 GB more. If not, it stops
   with nothing changed.
2. It makes a backup and reads it through.
3. It stops the server, copies the database, and starts the new version on the
   copy. This is the only time the server is away: some seconds for a small
   server, longer the bigger its database is.
4. If the new version runs and HTTPS works, people get in again, and the old
   copy is deleted. If not, it goes back by itself to the version and the
   database that ran, and says why. Nothing was lost then.

If the power goes in the middle, the machine does the same once it is on again.
The program behind `sudo moose` comes with each release too, and stays the
newest one, also when the server goes back a version.

Update the server before the apps.

### Going back a version

If a new version runs but misbehaves:

```sh
sudo moose rollback
```

This runs the version before again, with your messages, files and settings
as they are now. It backs up first, and tries the version before on a copy of the
database, as an update does. Updates then stay away, also at night, until you
run `sudo moose update --newest`.

Sometimes the version before can't use what the new one made of the database.
Then the rollback says so and leaves the server as it was. You can still go back
with the database that the version before left behind:

```sh
sudo moose rollback --with-data
```

That takes the newest backup made by an earlier version, or the one you name,
such as `sudo moose rollback --with-data 20270119T101500Z`. It is a restore: what
was written since that backup goes, and it asks for [the
key](#the-key-to-your-backups) and then whether to do it. So read [Putting a
backup back](#putting-a-backup-back) first. It goes back only to versions that
ran on this server and came after 0.19.0: an earlier one can't make a
backup's database ready.

### New versions at night

```sh
sudo moose auto-update on
```

The install asks about this, so it may be on already; `sudo moose auto-update off`
turns it off. New versions are then installed at 03:30 by the machine's clock, or
as soon as the machine is on again after that, just as `sudo moose update` does it:
checked, backed up first, and taken back if they don't work. For another time:
`sudo moose set MOOSE_UPDATE_TIME=04:45`.

- A version is installed 3 days after your server first saw it, and only if
  exactly the same signed files are still offered then. So a fault others meet
  first can still be mended, and a release that shouldn't be can be taken back.
  The date it carries doesn't count, and each version waits for itself, also
  when newer ones come out meanwhile. One marked urgent waits a day.
  `sudo moose set MOOSE_UPDATE_DAYS=7` has them wait longer, up to 30 days.
- The time counts by your server's own clock, and only while the page with the
  releases answers. If it can't be reached for 3 days, the app tells you. It
  also does when a newer version was out a week longer than one waits, and none
  was installed.
- While people are in a call it waits, for up to 3 hours, and otherwise until
  the next night, but for 3 nights at most. Then it is installed at the end of
  the 3 hours, call or not. The server is away for a short time, as at any
  update.
- One that didn't start isn't tried again. The app tells you, and `sudo moose update`
  says why.
- After a `rollback` the server stays on its version, at night too. A server
  you built yourself is left alone, and so is one whose releases come from a
  folder.

It needs no backup key. What you chose goes along to a new machine with an
export or a backup.

## Backups

Your server backs itself up each hour, and before each update, rollback and
restore. For fewer: `sudo moose set MOOSE_BACKUP_EVERY=6` makes one every 6
hours. Where the database is so big that a backup takes longer than 6 minutes,
they come less often by themselves, so that they take a tenth of the time at
most.

Each backup is a folder in `/opt/moose/backups`, named by its time (UTC), such as
`20270119T101500Z`. Only root can read it. It holds the database and the
settings, with [the key that belongs to the database](#every-setting) among them,
both encrypted. Members' files are beside it in the folder `files`,
once each, however many backups need them. Every backup is read back once it is
written, and at least once a day PostgreSQL itself reads one through.

Kept are:

- all backups of the last 24 hours;
- the newest of each of the last 7 days;
- the newest of each of the last 4 weeks. For more weeks or fewer, up to 104:
  `sudo moose set MOOSE_BACKUP_WEEKS=12`;
- the newest one made by an earlier version, for `rollback --with-data`.

All of it makes room before the disk is full. The databases in the backups take a
quarter of the disk at most, and a tenth of the disk stays free; where that is too
little, those of the last hours go first. Files that members delete stay for the
backups made before, until they take more than a quarter of `MOOSE_MEDIA_MAX_GB`
or the disk gets full: then the oldest backups lose their files and keep only the
database. The newest backup and the one of the earlier version always stay whole.
When members delete very much at once, those two can still take as much again as
the files did. `restore` says when files aren't there any more: the messages come
back, with those files that are still on the server.

If a backup fails, [the app tells you](#what-the-app-tells-you).
`sudo moose doctor` says when the last one was made. To turn them off:
`sudo moose set MOOSE_BACKUP_EVERY=off`.

**These are on the same disk as the server.** If the disk or the machine
goes, so do they. So have them [copied to another
machine](#copies-on-another-machine) too.

### The key to your backups

The install shows you this key once, and has you paste it back. **Keep it
somewhere else than on the server:** in your password manager, or on paper. The
server itself can only lock backups with it, not open them.

| Type | To |
|---|---|
| `sudo moose backup-key` | see which key is in use: its number and since when, never the key itself |
| `sudo moose backup-key check` | try whether the key you saved opens the newest backup |
| `sudo moose backup-key new` | make another key, for the backups from then on |

Making backups, updating and `moose rollback` need no key. Putting a backup back
does: `restore`, `rollback --with-data` and `import` ask for it. A script gives it
on standard input, which leaves no copy of it on the server:
`sudo moose restore --key-file - < /media/usb/key`. `--key-file /root/key` reads
it from a file on the server. Delete that file afterwards: whoever copies it with
the backups can open them.

**If you lose the key,** nobody can open the backups made with it. Not you, not
the makers of Moose. While the server runs, nothing is lost yet: make another key
with `sudo moose backup-key new`, which also makes a new backup at once. **If the
key and the machine are both gone, everything is gone.** So try now and then
whether you have the right one.

Make a new key too if someone else may have seen yours. Older backups still need
the old key, so keep it for as long as any of them is left, here or elsewhere.

What encryption does and doesn't do:

- Whoever reads a backup sees how big the database is, how many files members
  sent, their sizes and dates, which version ran and when. Not who is on the
  server, nor its name.
- The server's own disk still holds the database as it is, and its settings.
  Someone who takes that disk needs no backup. Only encrypting the whole disk
  helps there.
- Put back only backups that nobody else could write to: whoever has
  `/opt/moose/host/backup-key` can make a false one that opens with your key.
  Only root can read that file.
- The key stays on the screen until you press Enter, and is cleared from it
  and from what scrolled by where the terminal allows that. If yours keeps a
  log, delete it.

The encryption is [age](https://age-encryption.org)'s, with keys that also
hold against quantum computers. So a backup opens without Moose, on any
computer with age 1.3 or later and a file `key` that holds your key:

```sh
age -d -i key -o database database.age
```

What comes out is for PostgreSQL's `pg_restore`. To bring a server back, use
`moose restore` all the same: [it does more](#putting-a-backup-back).

### Copies on another machine

Any machine that this one reaches by SSH will do, such as a small rented one
or a NAS at home, if it has `rsync` and room. Name a user there and a folder:

```sh
sudo moose backup-copy backup@nas.example.net:moose-backups
```

It shows one line to paste on the other machine, signed in as that user, and a
fingerprint to compare with the one of that machine. Press Enter once you did
both, and it copies. From then on it copies after each backup. For fewer copies,
such as one a day: `sudo moose set MOOSE_COPY_EVERY=24`. If SSH there has another
port, add `--port 2222`.

`sudo moose backup-copy` alone shows where the copies go, `backup-copy now` copies
at once, and `backup-copy off` ends it; then also delete the line you pasted,
which ends in `moose-backups`, from `.ssh/authorized_keys` over there. When copies
stop coming through, the app and `moose doctor` say so.

**What the line allows.** It lets a key that this server made add files to that
one folder, and nothing else. Whoever takes over your server then has that key.
They can't read, change or delete what is there, nor sign in. They can fill
that disk, and add false backups beside the real ones: after a break-in, put
back one that you know from before it. Give the copies a folder of their own,
not the user's home folder itself, nor one in which something else looks for
files.

**Old copies stay** until you delete them there; nothing else does. That goes
for files too that members have deleted since. To delete the backups of more
than 60 days ago, with the files that no newer one names, run this there now
and then, in that folder. It deletes nothing if no backup newer than that is
there:

```sh
(
set -e
export LC_ALL=C
old=$(date -d "@$(($(date +%s) - 5184000))" +%Y%m%d 2>/dev/null || date -v-60d +%Y%m%d)
new=$(ls -d 20*Z | tail -n 1)
[ "${new%%T*}" -ge "$old" ] || { echo "No newer copies are here, so nothing was deleted."; exit 1; }
for b in 20*Z; do [ "${b%%T*}" -ge "$old" ] || rm -r "$b"; done
cat 20*Z/files.list | cut -d ' ' -f 3- | sort -u > names
[ -s names ] || exit 0
find files -type f | grep -x 'files/[A-Za-z0-9._/-]*' | cut -c 7- | sort | comm -23 - names | while read -r f; do rm -f "files/$f"; done
)
```

**To put one back,** copy its folder and the folder `files` beside it to the
server's machine, into one place, and name the first:
`sudo moose restore /root/back/20270119T101500Z`. That is all it takes on a new
machine too, with the [install script](#moving-to-a-new-machine).

The copies are encrypted with [your key](#the-key-to-your-backups), as the
backups are. So the other machine may be someone else's.

## Putting a backup back

```sh
sudo moose restore latest
```

or name one: `sudo moose restore 20270119T101500Z`. Then:

1. It asks for [the key](#the-key-to-your-backups), and looks whether the backup
   is whole.
2. It loads the backup beside your data while the server runs on.
3. It tells you what would go: how many messages, accounts, devices and changes
   are newer than the backup, and which files are missing. Then it asks.
4. It stops the server, backs up what there is now, and starts the server with
   the backup. If that doesn't work, it goes back by itself to how it was.

At the end it prints the command that takes the restore back. The server stays
the version it is, and keeps the settings it has now. Files that members deleted
since the backup stay deleted. It needs room for the database several times over,
and says so if there isn't enough.

It takes only backups of this same server, and none made by a newer version than
runs: update first then.

Restore only when the data itself is lost or broken. For a new version that
misbehaves, `sudo moose rollback` keeps everything.

**What is gone afterwards:** every message, account, group and setting made
since the backup is gone from the server. Messages that people's apps had
received stay on their devices, where "No longer on the server" stands under
them. Nobody can answer them in a thread.

**What comes back by itself:** who joined, left or was removed since the
backup, and changes to channels and roles. People's apps hold a record of
these and give the server what it lost when they connect. Then they set up
the channels' encryption again, which takes some seconds, and go on. What
somebody was still sending is sent. What somebody deleted since the backup is
there again until the app of whoever deleted it connects, which deletes it
again. Apps that knew of the deletion don't show it meanwhile.

**What waits until then:** new members and any other change to members,
channels or roles. A change taken too early would have the place of a lost
one, which then couldn't come back. So these are refused for now:

- removing and banning people, and moderators' deletions of others' messages;
- leaving, and so deleting an account: the app says so at once and doesn't
  delete the account, though it may have left other places already;
- changing keys, and listing a new device: until it is listed, that device
  can't read anything. If it still can't once changes are taken again, close
  its app and open it again;
- joining. Whoever opens an invite reads that the server was put back to a
  backup and is still collecting what changed since. Friends added to a group
  get in by themselves later.

With anything else that somebody does, the app tries for up to five minutes
and then says that the server is still collecting. Make the change again after
that: it isn't kept. Messages don't
wait, except those of someone whose app is still trying to remove somebody.

**To keep somebody out at once meanwhile,** suspend their account:
`sudo moose accounts suspend <name>`. Don't wait for the app first: it tries a
removal or a ban for nearly five minutes before it says that it can't be done
yet. Suspending works at any time for accounts on
this server. But look at "Before you delete or suspend an account again" below
first.

Each community and conversation waits for itself:

- until a minute after the first app connected that knew it as the backup
  has it or better, and until everything such an app knows of is back;
- ten minutes after that app connected at the latest;
- a day after the restore where no such app connects. An app that was last
  open before the backup doesn't count, nor does a new device;
- ten minutes after the restore where the backup holds only one member.

So where you are the only one who still uses a community that has other
members, open the app on a device that you used it on before the restore. If
you only have a new one, its changes wait for that day, and nothing shortens
it.

**What to do, in this order:**

1. Open the app yourself, and ask people to open theirs and to leave it open
   for two minutes: some of what it gives back is only taken after a minute.
   The app of someone who was away since the backup can't tell that others know more. If only
   such apps connect within that time, and something is changed then, what
   the others know can't come back by itself. Their apps then say that the
   server was put back to an older state, and send nothing. Everything on the
   device can be read meanwhile. The community's owner decides for everybody
   how it goes on: their app lists what is missing there ("Ada removed Cara"),
   also what only other members' apps know of, and what was done there since,
   such as by an administrator who was removed after the backup and used that
   place again ("Mallory, whom Ada removed, made Eve an administrator"). Who was
   removed or banned stands first. Many of one kind by one person are one line.
   What is ticked, the app does again or undoes. Once the owner has pressed
   **Start over from here** and that is done, everybody's app follows by itself.
   What the app can't do, such as deleting a channel or bringing back somebody
   who was removed there, it names, and the owner does it by hand. In a
   conversation of two either one decides, and in a group whoever owns it.
   Apps follow without asking anybody where nothing is missing, or only names,
   looks and new invites are.
   If you own the community, open your app soon: until then those members can't
   write. If whoever owns it isn't a member any more in the backup, nobody can
   decide. Taking the restore back makes all of it unnecessary.
2. Look at who is a member. People and devices removed after the backup are
   back until the owner has started over. Until
   then, whoever was removed can read what others write there, and nobody who
   didn't see the removal is told. Remove again whoever is still there.

Someone who joined after the backup can't get in until the app of another
member who saw them join has connected. Their app says so meanwhile. That takes up to two minutes, unless
it is your app or that of someone who manages the community. If none has it,
invite them again.

**Tell people who made their account here after the backup to open the app and
press "Make it again…", and not to clear its data before.** Their account is
gone from the server, with its password, and its keys are only on
their devices. They choose a new password, and their name, friends, servers
and conversations come back from the device. On their other devices they then
press "Sign in again…" and use that password, with the new account code, which
the first device shows under Settings › Privacy and security. If someone took the name
meanwhile, the account gets a number after it, and the app shows the new
name.

A device whose "Remote wipe" was turned on, or whose PIN was changed with it
on, after the backup can't be unlocked any more: half of what opens it was on
the server. Taking the restore back opens it again. Tell people not to erase
such a device or clear its data before: it may hold the only copy of their
account.

**What can be refused:** the server takes the changes back in order. It
refuses a community's handover to someone whose account the backup holds as
suspended, though you had let them in again since. Look at
`sudo moose accounts` right after the restore, and resume those first.

**Before you delete or suspend an account again that the backup brought
back,** open the app yourself, ask members to, and wait until the server
takes changes again, as in step 1. If a community was offered to that person,
or taken over by them, after the backup, the
server refuses that change once the account is gone or suspended, and no later
change comes back past it. If none of these happened, you needn't wait.

Use the command rather than `pg_restore` or a copy of the disk. A restored
server has to skip the message numbers given out since the backup, or
nobody sees new messages, and have the channels' encryption start again.

### If the database itself is damaged

Type the same: `sudo moose restore`. Before it loads anything it finds that the
database can't be read, says why, and asks whether to go on all the same: what
was written since the backup is lost then. The backup goes into a new place, and the
damaged database isn't deleted. It stays in a Docker volume, and `restore` says
which, and how to remove it once nobody needs it.

Where the disk is only full, nothing is damaged: free some space instead. Where
the disk is failing, [move to a new machine](#moving-to-a-new-machine).

## Moving to a new machine

With both machines on, and [Docker](#before-you-start) installed on the new one,
type this there:

```sh
curl -fLO https://github.com/commvnist/Moose/releases/latest/download/install.sh
ssh root@old-machine moose export --close - | sudo sh install.sh import -
```

It asks for [the key to your backups](#the-key-to-your-backups), which what comes
over is encrypted for. The old server closes at once, so that nobody writes
something that would be left behind, and the new one goes on with all it had.
Then point your domain's DNS record at the new machine. People's apps carry on by
themselves once it does.

- **The old server stays closed.** People who still come to it read that it
  moved, and not even a start of the machine opens it. If the move didn't work
  after all, open it again there with `sudo moose start --not-moved`, and only if
  the new one isn't in use. Once the new one runs, delete the old one:
  `sudo moose uninstall --delete-data`.
- **If you can't sign in there as root** by SSH, or the machines don't reach each
  other, write a file: `sudo moose export moose.export` on the old machine, which
  asks before it closes the server. Carry it over, and
  `sudo sh install.sh import moose.export` on the new one.
- **To change the address too,** see [Move to another address](#move-to-another-address).
- **To try it first,** `sudo moose export --keep-running moose.export` leaves the
  old server open. What people write after that isn't in the file.

The new machine gets the newest version, whatever the old one ran, and keeps
your settings, except what belongs to a machine: its address
(`MOOSE_PUBLIC_IP`), how much memory each part may take (`MOOSE_MEMORY_MB`), where its
releases come from (`MOOSE_SOURCE`), and Compose files of your own
(`COMPOSE_FILE`).

**If the old machine is gone,** copy a backup's folder and the folder `files` beside
it to the new one, and have its key at hand:

```sh
sudo sh install.sh restore /root/back/20270119T101500Z
```

Backups that are in `/opt/moose/backups` already need no name:
`sudo sh install.sh restore` takes the newest.

If the server was in [private mode](#private-mode) when the backup was made,
it is on the new machine too, and `sudo moose private link` shows its link. If it
wasn't, strangers see the server as soon as it starts, and `sudo moose private on`
hides it. A backup older than your last change of links brings back the links of
then: a newer one doesn't work any more, and one you ended works again, until
`sudo moose private forget-old`.

If the old machine copied its backups to another one, the new one doesn't yet:
[set that up](#copies-on-another-machine) again there with `sudo moose backup-copy`.
Its backups have the same key as before.

## Move to another address

Moose can go on under another domain, such as from `chat.old.org` to
`chat.new.org`, on another machine or on the same one. Everything comes along.
People's apps go after it, but only because you, the owner of the community, sign
the new address with your password or recovery key. So nobody who took over the
old domain or the server's machine can send your people elsewhere.

**Everybody has to sign in once more** on each of their devices: to a browser,
and to the apps too, the new address is another place, which has none of the keys.
They need their name with their password and account code, or their recovery key.
Who has none of these can't come along.

1. **A day or more before,** open the community's settings in the app, and under
   "Server address" press **Move…**. Type the new address, and sign it. The app
   then tells everybody what they will need. Their apps save in their accounts the
   keys that open older messages, so that those can be read at the new address. Who
   doesn't open Moose between now and the move may lack some of them there. A
   device locked with remote wipe on can't be unlocked any more once the old server
   is closed.
2. **Point the new domain** at the machine that Moose will be on
   ([Before you start](#before-you-start)). Leave the old one as it is.
3. **Close the old server:** `sudo moose export moose.export`. From then on all
   that it says is where you went.
4. **Install at the new address,** with the file and the key to your backups:

   ```sh
   sudo sh install.sh import moose.export --new-address chat.new.org
   ```

   This is for a machine without Moose. On the same machine, copy the export
   somewhere safe and run `sudo moose uninstall --delete-data` first. The old
   address then can't tell anybody where you went: tell people yourself.
5. **Let the old machine run,** with its domain, until everybody has come: some
   are away for months. It needs no care. People who come to it later find the way,
   and its page sends old invites on.
6. When you don't want it any more: `sudo moose uninstall --delete-data` there.

Each app looks for itself before it goes: whether you signed the address, and
whether the server there has the same key and the same history. Until then it
stays where it is, and looks again. Once it went, it never goes back to the old
address by itself, whatever runs there: an old server put back from a backup gets
nobody.

- **If you changed your mind,** press **It stays here…** in the same place before
  the move. After the move, going back is another move.
- **If the old server is gone,** with nothing that answers at its address, apps
  only say that they can't reach it. Tell people the new address. They sign in
  there as above.
- **In [private mode](#private-mode)** the new address has the same secret link
  behind the domain. Apps that know it take it along.
- **Bots** need the new address in their `--server`.
- **Notifications** start again on each device once somebody signs in there.
- **The old copy on a device** stays until its person signs out at the old
  address. What they wrote and didn't send is still there to copy.

## When something is wrong

Start with `sudo moose doctor`. It has a line for each part, and what to do
where one needs it. It prints no secrets and no addresses of members, so you
can show it to someone who helps.

| What you see | What it is | What to do |
|---|---|---|
| The page doesn't open, or the browser warns about it | The name, port 80 or 443, or the certificate | `doctor` says which. After a DNS change, wait a few minutes. |
| "Back in a moment" | The server is starting, or stopped | If it stays for more than 2 minutes: `doctor`. |
| `doctor` says a part no longer answered and was started again | Docker starts a part again that ended, and the machine's job that looks each minute one that runs and hasn't answered for some minutes | Nothing, if it was once. If it happens again, the machine is too small or too busy. To start one yourself: `sudo moose start`. |
| `doctor` says that a change is half done | The power went or the machine was turned off in the middle of it | It goes on by itself. To have it end at once: `sudo moose start`. |
| A command says that `.env` was changed by hand | You, or a program, wrote in `/opt/moose/.env`, and the server still runs with what was there before | `sudo moose start` starts it with what the file says now. If it doesn't run with that, it goes back, and says so. |
| `moose restore` says that the backup is from a time still to come, and asks whether the clock is right | The machine's clock is behind, or was ahead when the backup was made. With a wrong clock, people could miss messages written after the restore | Answer no if it is wrong. `sudo timedatectl set-ntp true`, or without internet `sudo date -u -s '2027-01-31 18:30'` with the time in UTC, then the same command again |
| Calls don't connect, text works | TCP 7881 or UDP 7882 is closed, or the machine's address changed | Open both in your provider's or router's firewall. Check `MOOSE_PUBLIC_IP` with `sudo moose set`. |
| "Your network seems to block calls", for some people only | Their network allows only web pages | [Let calls use port 443](#calls-on-restricted-networks) |
| Nobody can send | The disk is full | Free some space or add a disk. The server goes on by itself then. Files members sent are kept. Fewer backups take less room: `sudo moose set MOOSE_BACKUP_WEEKS=1`. |
| People read that their clock is off, and it isn't | The server's clock is wrong | `sudo timedatectl set-ntp true` |
| Disappearing messages went too soon, or stay | The server's clock is wrong, or was when they were sent: one sent while it was days behind goes days early. After a jump ahead, and after more than an hour off, the server deletes none until it has run for an hour, nor messages past the community's limit, so that you can set the clock right; up-to-date apps still clear theirs. What else goes by its age (such as devices taken out) waits until it has run for three days | `sudo timedatectl set-ntp true` |
| Someone's right password is refused with "Slow down" | Others are guessing at it. The last 10 places they signed in from can still sign in; a new one can't until it stops, nor can a home connection whose IPv4 address changed | Go on with a device that is already signed in, which can also let a new one in: **Use a signed-in device** there. The recovery key signs in too. |
| Someone can't send or get in after a restore | Their app is ahead of the server | [Putting a backup back](#putting-a-backup-back) |
| You lost the owner's password and every signed-in device | Only the recovery key brings that account back, and nothing on the machine does | On the sign-in page, choose **Forgot your password?**. Without either, the server runs on, but nobody can manage it as its owner. Now, while you can: save the recovery key, sign in on a second device, and give someone you trust a role with Administrator. After a week without the owner, and without two moderators, people are asked before what they write in a private channel is sent. An administrator can make people moderators. If two of your devices made the role at the same moment, delete the one nobody has: Community settings, Roles. |

**Logs.** `sudo moose logs` shows the server's, of the last 2 days; add `calls`, `database` or
`https` for the other parts, and `-f` to go on reading as it writes. Lines
with `ERROR` matter; `WARN` ones are worth a look if they repeat. Times are
in UTC. What could tell who somebody is, such as an address, is left out of what
it shows. What `moose` itself did, and what Docker said to it, is in
`/opt/moose/host/log`. Lines about a conversation give its number (`space`).
They name a member only by the first 8 characters of their key, when they fill a
community's log: the app shows the same for someone whose name it can't read.
Docker keeps up to 50 MB of log for each part and deletes the oldest beyond
that. It has no limit by age, so a quiet server's logs can go back months,
though `moose logs` shows 2 days. A part's log starts anew whenever its
container is made again: the server's with each update, the others' when their
version or settings change. To delete all logs now, make the containers again,
which takes the server away for some seconds and ends calls:

```sh
sudo moose stop
sudo docker ps -aq --filter label=com.docker.compose.project=moose | xargs sudo docker rm
sudo moose start
```

### What members may ask you

| What they see | Why | What helps |
|---|---|---|
| Older messages in a channel don't open | Read Message History is off there. Messages written while a device was away can stay unreadable on it, if people joined or the channel's access was changed meanwhile, or the app was closed before it had used the keys it was sent. What was written while devices were apart in the encryption comes back by itself for those who were there, once somebody who has the key opens the app | Turn Read Message History on: the app then gets the keys by itself |
| Names of channels or people can't be read | The device lacks the key to them. A message from someone who has it brings it | If nobody had it for three days, any member who may change their own nickname can press **Start names anew…**. Whoever manages the community then gives new names. |
| "This device is also on the device list of …" | That member's app was changed, and claims a device that isn't theirs. Others' apps may not let the real owner's device in | Remove the member it names |
| Names stay unreadable for many, or statuses don't show, again and again | A member with a changed app can hold them up for some minutes at a time, or for one hour more where nobody has the key any longer. It opens no messages to them | If the community's audit log shows one member making new keys for the names again and again, remove them. Not every such trick leaves a trace there |
| "… let people into #…, a channel … can't see" | A server let someone do what the community's rules don't allow. What people write in that channel waits until they press **Send anyway**; in a call their voice doesn't go to whoever was let in, until they press **Let them hear you**. A bot's posts wait too, and its program says so. A device added to an account later doesn't hold what was opened before; the person's other devices do | Someone who may set who sees the channel presses **Who can see it…** and takes out who shouldn't be there. |
| "… joined by an invite of …, who is banned", "… made while timed out" or "… was timed out, left and joined again" | The same, but they joined the community against its rules | Someone who may remove members presses **Remove …**, unless they belong there |
| "This device can't show your recovery key any more" | The copy the app kept is gone or doesn't open, as after a new password on another device | If they saved the key, nothing. If not, they press **Make a new one…** and type their password. The new key counts after 7 days |
| "Codes can't be read here just now" in the Android app | The phone's reader of codes failed several times | Try again later, or link the device the way the app names |
| The Android app doesn't start, or stays white | Its Android System WebView is too old. Moose says so where it can tell the age, but not for makes of their own, such as Huawei's | Update Android System WebView, or use a browser |
| A phone shows as offline though its owner only left the app | Android 15 and newer cut an app off a few seconds after it is left | Nothing: messages still notify them |
| What Moose stored on the device was deleted | The disk was full and the browser or Android made room, or somebody cleared it | Sign in again with the password and account code, or the recovery key. Messages come back from the person's other devices or the people they talk with, as far as those still have them. If every device was lost, a channel's older messages come back only from somebody who can still read that channel: where nobody is left who can, they are gone, and those who could once and no longer may don't hand them on. Without another device, the recovery key is the only way back if the password or its account code is lost |
| An invite to a private server opens in the browser, and the page says that it needs the whole link | They came by an invite before the server's last update, or typed its address | Open the invite once more from where it was sent. Or copy it and paste it in their own app, under "Add a server" |
| A community they left is still in their list | The app was closed before the server had answered | Leave it again |
| An empty place in a thread | A reply names a message that this device never had | Nothing |

On a full disk a browser may delete what it never promised to keep, which no
page can prevent. Even one that promised may delete everything if the disk
fills up at the very moment Moose stores something, as a page isn't told how
much room is left. The desktop and Android apps know, and stop storing below
50 MB.

After such a failed write, Moose opens nothing before there is room to mend
what it left. In a browser it looks for that room by writing 40 MB, deleting
it and writing 20 MB more; the apps ask the system for 40 MB. The mending
itself writes about 15 MB. If the browser or the computer ends while the
first half of that is written, the data can still be lost.

The desktop app and the Android app mend the files themselves before they open
them, so they need no such room. Both cut nothing that didn't read the same
twice, or that something still uses. The second reading finds what is written
meanwhile. It doesn't find what the disk gave wrong the first time: the system
keeps what it has read, and gives the same again. Files that can't be read are
no damage: nothing is opened then, and the app says so. What is said here of a
copy is only true of the desktop app: on a phone nobody can reach the app's
files, so nobody could open one, and the Android app makes none. What it cuts is
gone, and it says so wherever that may be more than a write that failed.

First the desktop app keeps them a second time, in the folder
`Mended` beside `IndexedDB` in its data folder (`%APPDATA%\Moose` on Windows,
`~/Library/Application Support/Moose` on a Mac, `~/.config/Moose` on Linux).
Only the logs, the list of tables and tables that Chromium may write over are
written again. The other tables and the large files get a second name there, which takes no room at first. As Moose replaces
tables later, the old ones stay on the disk for as long as the copy does. So the
copy can come to take as much as all that was stored when it was made.
On a disk where files can't have a second name, or that has no room even for
that, only the logs and the list of tables are kept, unless the list is changed
too or something isn't understood: then everything is copied.
Then each file ends after the last write that is whole, and opens. Zeros that a
power cut left at its end go too, and count as something lost, unless the next
log goes on exactly where they begin. Nothing
behind a broken write is taken, even where it looks whole: some of what lies
there was chosen by whoever sent it, such as a picture, and could be made to look
like a stored write.

Where something that was stored went that way, or may have, the app goes back to
how things were before the damage, and says so until somebody has read it.
Messages since then are fetched from the server again where they can be. If
somebody was blocked or unblocked just then, or the PIN or password of this
device was changed, that has to be done again. A device that is locked says
that it went back, as an earlier PIN or password may open it then. In one case
the app may not notice: where an earlier part of the same file, once deleted,
was still on the disk in the place of what was lost, it can look like a write
that failed.

There is no other way that the app tries, now or later. Where the account can't
be read afterwards, the app says so and the copy still has what was cut.

Where the account can't be read, as where a fault of the disk or a cleaning
program took the file it is in, the first page says that it can't be opened here
and offers to try again. A file that another program holds, such as a virus
scanner, is tried for some seconds first. Only where the person chooses to sign in
again instead is the rest deleted; a copy stays, and nothing of it is put back
over the new account. An account that somebody signed out of here, or that was
shut out from elsewhere, is never put back, and is deleted again where the
damage itself brings it back. If the device was taken off the account
since, it deletes what it keeps, and the copy of it too, as any removed device
does.

Two things look the same to the app as what a full disk leaves, and are mended
too, with the copy kept: a disk that copied part of such a file over a place
just before or behind it, and an app whose first write after a start left
nothing at all. A list of tables that is damaged before its end, and a file that
is missing, has another size than was written or lacks its end, are left as they
are, and the copy is made before they are opened. The app doesn't read the
tables (`.ldb`) through at each start, as that takes a second for each 500 MB
even once they are in memory. So a byte that changed inside one shows only once
Chromium reads it, and then there may be no copy. Without room for the copy
the app first deletes older copies from before the account was last read. If that
isn't enough nothing is opened, and the app says how much to free, unless the
person wants it opened all the same: then everything may be lost. Where something else still
uses the files the app opens nothing either, and asks the person.

After a run that met a full disk the app keeps such a copy even where it finds
no damage, as Chromium may still delete everything. It does so only where 100 MB
stay free, and at most once a week. There are never more than two copies: a new
one stays beside the oldest from before the account was last read, or else beside
the one before it.

The copy goes by itself once 30 days went by since the account was read here
again, messages included. The app counts these days from the time its server says, or
from the computer's clock where it hasn't heard from the server since. It looks
at each start and every few hours while it is open, and counts at most ten days
from one look to the next. So a clock that is set wrong once, or set right again,
ends that time at most ten days early, and a copy stays longer where the app is
opened less than every ten days. A clock that jumps ahead over and over can end
it sooner still, as long as the server isn't heard from.

Until then the copy stays, however old it is. On a computer where nobody opens
an account any more, or where the device is never unlocked, that is for good. To
delete it by hand, quit Moose and delete the folder `Mended` in its data folder.
In `Mending` beside it the app only notes what it still has to say or to delete.

What is in the copy is sealed as the storage was when it was made: a PIN
or password set on this device later doesn't protect it, and neither
does turning remote wipe on. Where there is a copy, the settings of this
device's lock say so and offer to delete it.

Signing out on this device deletes the copies at once, and so does a change of
the account's keys, on this device or another. The first page and the settings
can delete them too. A copy can hold old keys and messages deleted since. Time
Machine leaves it out on a Mac, and so do programs that know the mark
`CACHEDIR.TAG`; Windows has no such mark, so leave the folder `Mended` out of
backups there yourself. A copy that couldn't be deleted is tried again at each
start, and the app says so.

To try again from it, quit Moose, put a copy of `Mended` somewhere safe, and
move the folders named after the server out of `IndexedDB`: one ends in
`.indexeddb.leveldb`, and there may be one ending in `.indexeddb.blob`. `Mended`
has a folder of the first name, too (those with a number behind it are from
later full disks). Copy the folders inside that one into `IndexedDB`. That works
only for a copy of everything. One with a file named `part` in it has only the
logs and the list of tables (see above), and doesn't open by itself: what was cut
is in there for somebody who knows LevelDB. Moose
mends them again at its next start, so this helps after an update of Moose, or
once somebody who knows LevelDB has looked at them.

Who can open a copy depends on how the device was protected when it was made.
Without a PIN or password, and without the system's key storage, anybody
who gets the folder can open it on any computer. With the system's key storage it
opens only for the same user of the same system, and with a lock only with what
opened the device then.

While the disk is full nothing is sent or received, and what somebody writes
then is gone once they close the app: it asks them to copy it first. The
desktop app warns when less than 1 GB is free, and the
Android app stops before it comes to that. Only when more than 4 GB are written
while Android has put the app to sleep can its data still go.

When somebody leaves a community, its names and statuses get a new key with the
next change, or by the app of someone online who may change their own nickname,
usually within ten minutes. Statuses set before that could still be read by the
person who left, if the server helped them.

## Stopping the server for a while

```sh
sudo moose stop
```

The server then stays stopped, also when the machine starts anew, until
`sudo moose start`. Nothing starts it by itself, and no new version is installed
at night. One more backup is made, for which the database runs a few minutes, and
none after that until the server runs again. `doctor` says that you stopped it. It also works on a server that is
broken and doesn't start.

`update`, `rollback`, `restore`, `export` and `private` need the server running, and
say so. `set` only writes the setting down, and it counts from the next start.

To people it is a server that is gone for a while: they read what is on their
devices and can't send. Nobody else can go on with its conversations.

Use `moose` for this, and not `docker`. What you told `moose` is what counts: a
server that Docker was told to stop is started again within a minute or so, and a
part that was started with Docker while the server is stopped is stopped again.

## Taking the server down

`sudo moose uninstall` stops the server, takes the command `moose` and the
machine's jobs away, and keeps all data. It asks you to type the server's name
first. To start the server again: `sudo /opt/moose/bin/moose-host start`.

`sudo moose uninstall --delete-data` deletes everything for good: accounts,
messages, files, settings, and the backups on this machine. It asks for the name
too, and once it began nothing brings that back. Copies of the backups on another
machine stay, and open with your key.

Installed again after that, it is a new server under the old name. People's
apps then say that it was started over, and "Start fresh" there deletes the
old account from their device, so that they can join again with an invite.

## Every setting

`sudo moose set` shows each with its value. `sudo moose set NAME=value`
checks the value and starts the server with it, for which it is away some seconds.
If it doesn't run well with it, it goes back to the value before, and what was
tried is in `/opt/moose/.env.failed`. Nothing after the `=` sets it back to what it is if
not set. A setting changes no messages or files, so no backup is made. `MOOSE_` in
front may be left out: `sudo moose set BOTS=true`.

They are kept in `/opt/moose/.env`. If you write in that file yourself, it counts
from `sudo moose start`.

| Setting | If not set | What it does |
|---|---|---|
| `MOOSE_OPEN_SIGNUP` | `false` | Whether anyone may make an account here without an invite |
| `MOOSE_BOTS` | `false` | Whether admins may add bots |
| `MOOSE_MAX_FILE_MB` | `100` | The largest file a member may attach, in MB |
| `MOOSE_MEDIA_MAX_GB` | half the free disk, when installed | All members' files together, in GB |
| `MOOSE_MAX_LIBRARY_FILE_MB` | `2000` | The largest file in a library, in MB, up to 45,000; no larger than libraries' [half of the room](#day-to-day) holds |
| `MOOSE_MAX_RELEASE_FILES` | `100` | How many files one release may have, up to 1000 |
| `MOOSE_NETWORK_BANS` | `false` | Whether a ban also holds the network last connected from; keeps members' addresses for 30 days |
| `MOOSE_MEMORY_MB` | a fifth of the machine's, when installed | The most memory each part of the server (database, server process, call server, web server) may take, in MB. After adding memory to the machine, raise it |
| `MOOSE_BACKUP_EVERY` | `1` | Every how many hours it is backed up, 1 to 24, or `off` |
| `MOOSE_BACKUP_WEEKS` | `4` | How many weeks back one backup of each week is kept, 1 to 104 |
| `MOOSE_COPY_EVERY` | `1` | Every how many hours the backups are [copied to your other machine](#copies-on-another-machine) at most, 1 to 168 |
| `MOOSE_UPDATE_TIME` | `03:30` | When new versions are installed [at night](#new-versions-at-night), by this machine's clock |
| `MOOSE_UPDATE_DAYS` | `3` | How many days a new version waits before it is installed at night, 1 to 30 |
| `MOOSE_NOTICE_URL` |  | An `https` address of yours that is [told of trouble](#word-to-an-address-of-yours) |
| `MOOSE_PUBLIC_IP` | where the name points | The address apps send calls to: this machine's public one |
| `MOOSE_CALLS_ON_443` | `no`; the install sets `yes` | Whether [calls also work on networks that allow only web pages](#calls-on-restricted-networks) |
| `MOOSE_GROUP_MODE` | `shared` | How channels are encrypted: `shared`, or `per-channel` if sharing must be off |
| `MOOSE_SOURCE` | Moose's own page | Where new versions come from (see below) |
| `MOOSE_TLS` | `public` | `internal` makes a certificate of its own, which browsers warn about: only for trying things out without a public name |

Most switches are `true` or `false`. `MOOSE_CALLS_ON_443` is `yes` or `no`.

`MOOSE_MARKS_KEY` is in that file too, and isn't one to change: the install makes
it, and it belongs to the database. With it the server makes
[the marks](what-the-server-knows.md#the-key-to-the-marks) that stand there for a
person. The server doesn't start on a database that was made with another key.
It is in each backup, with the other settings, and `restore` and `import` put it
back together with the database. So put a database back with them, and not by hand.

`MOOSE_SOURCE` takes one of these:

| Value | Where versions come from |
|---|---|
| nothing | the newest release on Moose's page at GitHub |
| `https://…` | the files of one release at that address, [to stay with it](#pinning-a-release), or a page of your own with the same files |
| `/a/folder` | the files of a release in that folder, for [a machine that can't download](#a-machine-that-cant-download) |
| `built:/a/folder` | a server [you built yourself](#building-it-yourself) |

All but the last have to be signed with Moose's release key.

## More

### Where things are

`moose` is `/usr/local/bin/moose`, which leads to `/opt/moose/bin/moose-host`.
Everything else of the server is in `/opt/moose` too, and in Docker:

| In `/opt/moose` | What it is |
|---|---|
| `.env` | your settings, the database's password, the call server's key and [the key that belongs to the database](#every-setting). Only root can read it |
| `bin` | the program `moose-host`, and `age`, which encrypts backups |
| `current` | the files the server runs with now: `compose.yaml`, `Caddyfile`, `livekit.yaml` and its settings. It leads to one of the folders in `sets` |
| `backups` | the [backups](#backups) |
| `host` | what `moose` notes for itself: which version runs, which change is under way, what it did (`log`), and with what it locks backups (`backup-key`) |
| `state`, `asked`, `page` | what the machine tells the server, what the app's two buttons ask, and the page people see while the server is away |

| Docker volume | What is in it |
|---|---|
| `moose_postgres` | the database. After [a restore over a damaged one](#if-the-database-itself-is-damaged) it has a date behind its name |
| `moose_media` | the files members attach |
| `moose_caddy_data`, `moose_caddy_config` | the HTTPS certificates, and Caddy's configuration |

Messages and files are end-to-end encrypted: the server can't read them.

Two jobs of systemd look after it: `moose-tick.timer` each minute, and
`moose-work@…` for what takes longer, such as a backup.
`journalctl -u 'moose-*'` shows what they said.

Change nothing in `sets` or `current`: each change makes a new folder there, from
the release. To add something of your own, put it in another Compose file in
`/opt/moose` and name that in `COMPOSE_FILE`, as
[below](#calls-on-restricted-networks).

### Checking what you run

**The first install trusts GitHub.** You run, as root, the script that its
page gives you at that moment. The key that releases are checked against is
in that script, so a changed script could bring a key of its own. To check
it before you run it, take the key from somewhere else than that page: from
someone who checked it before, or a copy of the repository you've had for a while
([deploy/release-signers](../deploy/release-signers)). Write it on one line
to a file called `signers`, as here:

```
releases@moose ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIN8+Jg/CYpprK1fN+DpYk7j0f6tQ25aHpBWLiE3JAdbv
```

Then, in the folder with `install.sh`:

```sh
curl -fLO https://github.com/commvnist/Moose/releases/latest/download/SHA256SUMS
curl -fLO https://github.com/commvnist/Moose/releases/latest/download/SHA256SUMS.sig
ssh-keygen -Y verify -f signers -I releases@moose -n moose-release -s SHA256SUMS.sig < SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
```

It is the released script if this prints `Good "moose-release" signature` and
`install.sh: OK`.

**Updates trust the key, not GitHub.** An installed server takes only what is
signed with a key that its `moose-host` holds, and nothing older than has run on it.
Someone who takes over the repository or its page of releases can't have
your server run their code. They can keep a new version from you:
`moose update` then says you have the newest. It names that version's date,
so if that is long ago, look at the changelog or ask others. Whoever has the
release key itself, or root on your machine, can have the server run
anything.

[releases.md](releases.md) says how to check that a release is built from
the published source, and compares what your server runs with it. The other
four images are named by digest in the signed `compose.yaml`.

### Building it yourself

This takes Git 2.29 or later, about 10 GB of disk and half an hour or more,
on the machine the server runs on:

```sh
git clone https://github.com/commvnist/Moose
cd Moose
sudo docker build -f deploy/Dockerfile -t moose .
sudo docker build -f deploy/Dockerfile --target built -o deploy .
sudo MOOSE_SOURCE="built:$PWD/deploy" sh deploy/install.sh chat.example.org
```

Keep the folder. To update, in the same folder:

```sh
git pull
sudo docker build -f deploy/Dockerfile -t moose .
sudo docker build -f deploy/Dockerfile --target built -o deploy .
sudo deploy/moose-host-linux-amd64 update
```

`built:` says that you want your own build, which nothing can check but you. The
server keeps that as its setting `MOOSE_SOURCE`, so no update puts a release in
place of your build by itself. To go over to the releases, set it to nothing:
`sudo moose set MOOSE_SOURCE=`, then `sudo moose update`.

The build takes its base images by digest and its dependencies by lockfile,
so they change only when the source does. To build a particular version, name
its tag or commit before: `git switch --detach <commit>`. Read
[CHANGELOG.md](../CHANGELOG.md) before moving back to an earlier one.

### A machine that can't download

Download all files of a release elsewhere, copy them to the machine in one
folder, and name it: `sudo moose set MOOSE_SOURCE=/root/moose-release`, then
`sudo moose update`, or for a new server
`sudo MOOSE_SOURCE=/root/moose-release sh install.sh chat.example.org`.
They are checked all the same. The other four images, named in the release's
`compose.yaml`, come with `docker save` and `docker load`. The machine then
needs Docker's containerd image store, the default on new installs since
Docker 29: `docker info` shows `driver-type: io.containerd.snapshotter.v1`.
The older store doesn't know loaded images by their digest, and the
installer tries to download them.

### Pinning a release

New versions install themselves only where that [is on](#new-versions-at-night).
To install or update to a particular release
rather than the newest, name where it is:

```sh
sudo moose set MOOSE_SOURCE=https://github.com/commvnist/Moose/releases/download/v0.19.0
sudo moose update
```

It must be signed like any other, and no older than what has run. The
server stays with that address until you set it to nothing. To go back, use `sudo moose rollback`.

### What the server keeps about people

[What the server knows](what-the-server-knows.md) lists all that is in its
database. In short: by default the server keeps as little as it can about who
uses it. It writes
no client's network address to its logs or its database, and when someone
deletes a friend request or invite from their inbox, it forgets who sent it.
Caddy keeps no log of visits. It notes a request only when it fails on the
way, as while the server restarts: when, which method, and what went wrong,
never who asked or the address asked for. Its rate limits
by network address live in memory only and reset when it restarts. For each
account it keeps the last 10 places its owner signed in from, each for 100
days, so that others guessing the password can't keep them out there. They
are kept as a hash and with the day, not as addresses. A key for that hash is
in a file beside members' files (`.places-key.part`), which backups leave out:
from the database or a backup alone nobody can work out the addresses. Someone
with the whole disk has the key too, and can find the IPv4 ones by trying them
all. Backups made by 0.13 or earlier hold hashes made without that key, so
they still tell the addresses until they are deleted. A server put back on
another machine has a new key, and learns the places again as people sign in
there.

Of each sign-in the server keeps when it was made and on which day (UTC) it
was last used, not at what time. One that wasn't used for 180 days is
deleted. While a friend request or invite waits in
someone's inbox, their server can see who sent it, as the item itself says so.
It also keeps, readable, whose answers and invites each account takes: its
friends, and for 44 days those it asked. Only by that can it refuse them from
strangers while the person's apps are closed. For a week it keeps whose device
sent each change to a channel's encryption, which happens as people and devices
come and go, for its log, and for the apps of everybody who reads the channel.
Moose names nobody to them, as that can point at the wrong person.

Who wrote a community's message it normally doesn't know (README.md, "Who
wrote a message"). It keeps the sender of a bot's
post, and not who pinned or reported a message. Of a library it keeps which files form one release, and not who published
them. Of any text sent signed in,
in slow mode or where its writer agreed to it, it sees the sender as it arrives
and doesn't keep it. In slow mode it notes until when a member can't write
again in that channel, under a hash, and deletes that once the time is over.
It also keeps which messages
change how a post or item is listed, and, for each device with notifications
for the closed app on, numbers it is woken by, which don't say for what. Backups
hold what the server held when they were taken: up to 4 weeks of it here
(`MOOSE_BACKUP_WEEKS`), and as long as you keep the copies you make.

A ban holds the banned person's identity. To also hold, for 30 days, the
network they last connected from, so that joining from it needs an invite
made after the ban, run `sudo moose set MOOSE_NETWORK_BANS=true`. The
server then keeps each member's last network address for 30 days. Carrier
networks share addresses between many people, so this can catch others too.
Turning it off again deletes every address it kept, the next time the server
starts.

An app checks that its server gave it the newest copy of the account's saved
lists, such as friends and blocked people.

### Suspending or deleting an account

`sudo moose accounts` lists the accounts whose home is this server, with the
day each was made and last used. One whose person has since made another
server their home says so.

`sudo moose accounts suspend ada` signs the account `ada` out of this server
on every device, within seconds, and keeps it from signing in here until
`sudo moose accounts resume ada`. Nothing is deleted. It ends at this server:
the account keeps its place in communities, on this server and others, and
what its devices hold. It is also taken out of calls this server holds,
sends no friend requests to people here. A bot it added goes on, as an account of its own.

What a changed app prepared before, to send to this server's community without
a name or to open its files, is refused from that moment too. Files of
conversations whose links it kept still open. That works six times an hour: where you
suspend accounts at more than six different times within an hour, it may take
up to an hour for the seventh. Banning the person from the community always
works at once.

Whoever may ban somebody from this server's community can suspend their
account in the same step, which the app suggests. Unbanning them lets the
account in again, unless you suspended it here yourself.

Changes to a community or conversation that the person signs while suspended
aren't taken from other members' apps either. Those apps keep offering them,
so one may still go in after `resume`. The server goes by the date in the
change, so take away the person's roles too if they manage a community here.

To take the person out of your community, remove or ban them there as well.
Do so above all with someone who was a member before they made this server
their home: they take part under a key of their own, made for this server.
Suspending or deleting the account covers the key they showed when they moved
here, but no other they may have here, nor the one of somebody who moved here
before version 0.9.0, which didn't note it.

`sudo moose accounts delete ada` asks first, and can't be undone. It deletes
the account's ways to sign in, its saved lists and what waited for it. Nobody
can have the name afterwards, so no one can pass for that person, and that
person's keys can't make an account here again: the server keeps a hash of
them for that. They could still come back as someone new, with an invite or
by open sign-up. The owner of a community on this server is refused, since
nobody could manage it afterwards; `--owner` after the name deletes them all
the same. Where the list says that the person moved, only what they left here
goes: they stay a member of communities here. These stay, since they belong to
others too:

- what the account wrote and sent, where it did, and the conversations it
  started;
- its entries in communities' logs, with its public identity, and its place
  on their member lists until someone removes it; what its person signs
  afterwards isn't taken, as while suspended;
- friend requests it sent and reports about it, until whoever has them
  deletes them;
- bots it made in communities, until someone removes them there;
- what its own devices keep. For a device with remote wipe on, the server
  goes on holding the part it needs to open that, without a name or a key,
  for good: nobody can tell when the device is done with it. Ten wrong PINs
  delete it, as before;
- for 180 days, an order to erase a device that the person had given before,
  with that device's public key, so that a stolen phone still gets it the next
  time it's online.

Backups made before still hold the account, and putting one back brings it
back: delete it again then, once members' apps have connected ([Putting a
backup back](#putting-a-backup-back) says why).

Members can delete their own account under Settings › Account, with their
recovery key. The app then leaves their communities and groups first, and
their devices delete what they kept, also those from before a change of keys.
For that the server remembers the public keys of those devices for 180 days,
and it deletes what devices with remote wipe on need to open what they kept.
Someone who owns a community with other
members hands it over first. The owner of this server's own community can't
delete their account in the app even with nobody else in it: use the command
above with `--owner`.

### Notifications

Members turn notifications on in the app's Settings. With the app closed,
your server wakes their devices with standard Web Push (RFC 8030, 8291 and
8292): a browser's own push service (Google's for Chrome and Android's
Chrome, Mozilla's for Firefox, Apple's for Safari) or a UnifiedPush
distributor such as ntfy delivers it. The Android app fetches it from your
server itself, over a connection it keeps open
([record 0018](adr/0018-the-android-app-s-own-line.md)), unless the
person chooses such an app. With all of these there is nothing to set up,
and no account with anyone: the server makes its own push key (VAPID) on first
start and keeps it in the database.

If your members use an ntfy server of their own, it needs HTTPS and a public
address. Your server sends pushes to no other, as anyone with an account could
otherwise aim it at machines in your network. An ntfy your server finds no
public address for is refused, and the app says so in its settings. That goes
by the DNS your server asks: one of your own that gives such a name an address
in your network, or blocks it, has the same effect. A name that doesn't exist
gets the same answer after the same time, so nobody learns by it which names
your network has; your server looks up ten names for each person, then one a
minute.

A push carries no message: only which of the numbers its device left woke it
and whether it was a message or a mention, encrypted to the device and
padded to one size. The push service sees when a device is woken and which
server sent the push. It also sees the device's network address, as the
device stays connected to it, and which accounts, on whichever servers, share
one device. It sees nothing else. The server isn't told whom a message mentions: a
message wakes devices by numbers that they left and that say nothing by
themselves. It does see which devices they are
([what the server knows](what-the-server-knows.md#notifications)). In a
community's channels it isn't told who sent the message (README.md, "Who
wrote a message"). So that nobody can wake others without end that way, each
member may send up to 40 messages an hour that mention somebody without their
name, and a new member 12, and wake for 1,200 messages of any kind.

Each member may also send 300 texts an hour in one channel and 2,400 in a
community, whichever of their devices they use. A new member, one who joined less
than 24 hours ago and has no role, may send 100 and 1,200. A text counts as
one for each 4 KiB begun, and one that changes how a post is listed as four
more. It is counted as the app fetches what it sends with, and every app fetches
9 for each channel as it starts and each hour, so somebody can send a little less
than that. One over the limit waits in the app and goes by itself in the next
hour. Bots, deletions and conversations are not counted. This and the other hourly limits
are counted in the database, so a restart gives nobody more. What is kept of
each is only how much was used this hour or when it will be whole again, for an
hour at most (a day for invites), under a hash that the database alone can't tie to a member, and
backups leave it out.

A device that is connected gets messages directly and isn't woken. When one
vanishes without closing its connection, as a phone that is switched off or
loses its network does, the server notices after the next message for it and
wakes it within about half a minute. It takes up to two minutes when the
device still answers but the app sleeps. What waits for this is kept in
memory only, so a restart of the server drops it.

**On Android** a proxy or load balancer in front of your server that ends
quiet connections should allow at least five minutes: your server writes
something on such a line every four, or oftener once the app finds that lines
went dead. A push the app can't fetch waits for a day. Members who chose ntfy or the like get pushes again, after
that app's data were cleared, once they have opened Moose.

Pushes to browsers and through ntfy need outbound HTTPS from the server to
the push services, which a default install has. The desktop app shows notifications only while it runs.

### Calls on restricted networks

Call media goes straight to your server: over UDP 7882, or over TCP 7881
where UDP is blocked. Some offices and hotels let out only web pages (port
443), which blocks both. For them, calls can use port 443 too:

```sh
sudo moose set MOOSE_CALLS_ON_443=yes
```

The install turns this on. Turning it on or off later changes the way in for
everyone: the site is away for a few seconds, and if HTTPS doesn't work
afterwards, the change is taken back by itself. `no` turns it off again. Leave 7881 and 7882 open
either way: calls there are better, and apps use 443 only where nothing else
connects.

With it on, a small part of the server called `front` holds port 443. It looks
at the first bytes of a connection, which show whether it is a call or a web
page, and passes it on unread to the call server or to Caddy. It holds no key
or certificate, and leads nowhere else. Caddy then has port 14443 instead, for
this machine alone. A program on the server itself could reach Caddy there, or
at its container, and claim to come from another address; that address counts
for limits on how often something may be tried. If you have changed Caddy's
ports in a Compose file of your own, leave this off.

`front` holds up to 12,000 connections at once; an open app uses one or two.
There is always room for one more, so nobody shuts others out by keeping many
open: when it is full, or two thirds of its 384 MB of memory are in use, it
closes connections that said nothing for 5 seconds, then those of the network
(an IPv4 address or IPv6 /56) that has the most. One network may thus have all
the room that nobody else needs. Where Docker has no IPv6, everyone who comes
over it seems to be one address, which may have 16 times as many as another
before its connections go first. `sudo moose doctor` says when it was full in
the last day. It also lets go of a connection that takes in nothing of what is
sent to it for 5 minutes.

Each update replaces `front`, so with this on, port 443 refuses connections
for about half a second then, and calls that go through it connect again. Apps
try again by themselves; someone who opens the site at that moment has to load
it again.

It doesn't help on networks that force everything through a web proxy, or that
look into port 443 and drop what isn't HTTPS. The app says there that the
network seems to block calls. Nor does it help if the address in
`MOOSE_PUBLIC_IP` is a private one: browsers refuse those at port 443.

LiveKit has a TURN server built in that can carry calls over more ports,
off by default. To turn it on for UDP port 3478, which some networks
allow when they block 7882, write `/opt/moose/compose.turn.yaml`:

```yaml
services:
  livekit:
    environment:
      LIVEKIT_TURN_ENABLED: "true"
      LIVEKIT_TURN_DOMAIN: ${MOOSE_DOMAIN}
      LIVEKIT_TURN_UDP_PORT: "3478"
    ports:
      - "3478:3478/udp"
```

then add this line to `/opt/moose/.env`, open UDP 3478 in any
firewall in front of the machine, and run `sudo moose start`:

```sh
COMPOSE_FILE=compose.yaml:compose.turn.yaml
```

Updates bring a `compose.yaml`, `Caddyfile` and `livekit.yaml` of their own, but leave
this file and `.env` alone, so the setting stays. Once it runs,
`sudo moose logs calls | grep 'Starting TURN server'`
shows LiveKit's TURN server started.
Clients reach TURN at your domain, so its DNS record must point at this
machine, not at a proxy. To turn it off, delete the `COMPOSE_FILE` line
and run `sudo moose start`.

TURN over TLS on port 443, which looks like HTTPS also to a network that
checks, isn't available in this stack: it needs a name and a certificate of
its own, and it is a relay, which anyone in a call could have send to other
addresses.

### Limits per network

A server holds at most 256 signed-in connections of its community's
members from one network (an IPv4 address or IPv6 /64) and 512 from one
IPv6 /56, and 8 and 16 for people who are neither members nor have an
account on the server that an invite made (an open sign-up doesn't
count until it joins). Someone who joins counts as a member at once, so
a class that opens one invite link gets in a few at a time, within a
minute or so. A larger crowd
behind one address, such as a big school on one carrier NAT, sees some
devices refused with "too many requests" until others close.

Each server process works on at most 5,000 requests at once, and 2,000 from
one IPv4 address or IPv6 /56, uploads included. Past that the request that
has been moving the fewest bytes lately ends, so unfinished requests kept
open on purpose make room for new ones. Requests the server itself is still
working on don't end, so those that can wait for long have limits of their
own: at most 100 from one IPv4 address or IPv6 /56, and 1,000 in all, wait
for the card of a server that no community or group here has anything to
do with; more are told to try again in a moment. Changes over 1 MiB that
members send through their own servers share 64.5 MiB of memory, and
further ones end what servers unknown here are sending first. At most 20
people from one server, and 200 in all, wait to join a call that way.
`/healthz` and people's connections are answered in any case. A
request other than an upload has a minute to arrive, and longer if it is
large. The log says when requests start being ended.

### Limits on a community's log

Changes to a community or group (who is in it, its channels, roles and
invites, names, deleted messages) go in a log every member's app reads and
which is never pruned. Limits make filling it take days, not minutes:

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
met. For a limit people share, `most` names those who wrote the
most, by the first 8 characters of their keys.
If it is about people who joined within the last day, close the invites
they came by and remove them: until then other newcomers may have to wait,
but nobody else does. If it is about members without a role that manages,
look at those it names, and remove the ones that mean to fill the log.

Act on these warnings. The limits slow a flood down; they don't end it.
Accounts made a day ahead can still hold up what members who manage nothing
change, such as a nickname, an invite or a new or removed device, until you
remove them and the room comes back. A flood that goes on without pause
from both groups fills the log in about two days.

"Joined" is when this server stored it. After restoring an old backup, people whose joining the backup didn't hold count as
newcomers for a day.

### More capacity

One server process serves a server. A second one started on the same
database stops at once and says so.

If you run the database yourself, the server lets go of one that stops
answering within about a minute. With a pooler such as PgBouncer between them,
the server sees only the pooler: set there how long a query may take
(`query_timeout`) and that it looks after its own connections
(`tcp_keepalive`), or requests wait for a database that hangs behind it.

Each open app or browser tab keeps a connection, and each connection holds
an open file in the server process. As it starts, the server raises its
limit to the most Docker allows and logs it ("open files"). Where that is
low, the log warns "nearly out of open files" at four fifths of it; beyond
it nobody else can connect. Where it is high, as Docker usually has it,
other limits come first and the log doesn't warn of them: the server takes
about 28,000 connections through Caddy, and a machine with little memory
fewer.

Channels whose readers are the same people share one encryption group, so
someone joining is added once rather than once per channel. Should that ever
need turning off, run `sudo moose set MOOSE_GROUP_MODE=per-channel`;
apps then give each channel a group of its own again. Switch while your
members are online. Where Read Message History is off, a device that is away
during the switch can't read what was written after somebody last joined or
left while it was away, unless Read Message History is turned on later.

### Bots

A community's admins can add bots (members with keys of their own, run by
whoever set them up with `moose-bot`); see [bots.md](bots.md). Servers take
none until you turn them on: `sudo moose set MOOSE_BOTS=true`.

While they are off, the server refuses adding a bot. Removing a bot always
works, so turning the switch off again stops new ones without stranding the
ones that exist. The limit on bot messages (1 a second, bursts of 10) is
counted per server process.

If you put another proxy in front of the server, keep it from logging the
`access_token` in `/livekit/` paths.

