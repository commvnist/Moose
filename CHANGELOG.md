# Changelog

Notable changes to Moose, newest first. Versions follow
[Semantic Versioning](https://semver.org/). A published release has the tag
`v<version>` and the server image `ghcr.io/commvnist/moose:v<version>`.
Not every version below was published, so a heading may link to a page that
doesn't exist.

## [Unreleased]

**If you run a server:** update the server and the apps together. An older app
can't open files or older messages with the new server. One server process now
serves a server, and Valkey is gone: `MOOSE_PROCESSES` and `MOOSE_VALKEY_URL`
do nothing any more.

**The server's own program is new.** `moose-host` takes the place of the long
install script: `install.sh` only checks the release's signature, fetches it and
starts it. You still type `sudo moose`. It needs systemd, and a server of 0.19.0
or before isn't carried over by it: install anew.

### Removed

- **Servers on machines without systemd,** backups that aren't encrypted, and
  `moose restored`. Backups by hand, with `pg_restore` or a copy of the disk,
  have no command any more: use `moose backup` and `moose restore`.
- `MOOSE_RELEASE`, `MOOSE_IMAGE` and `MOOSE_PULL`: the setting `MOOSE_SOURCE`
  names where releases come from, and `built:` before a folder a server that you
  build yourself.
- **Webhooks are gone:** they were the one feature where the server read what
  was posted. Their addresses answer no more, and posts still waiting are
  dropped. Post with `moose-bot post` instead ([docs/bots.md](docs/bots.md)).
  What they posted before shows as a message of the member whose app passed it
  on.
- **Passkeys.** You sign in with your name, password and account code, or with
  your recovery key. If yours has only a passkey, set a password before you
  update: after that only the recovery key signs it in. A device that a passkey locks
  doesn't open after the update: lock it with a PIN or password first.
- **Getting an account back through friends.** You get back in with another
  device that is signed in, your password or your recovery key. If you chose
  friends for this, they can't help any more: make sure you have your
  recovery key.
- **A new password from a signed-in device alone,** which counted after three
  days. A new password needs the one before or your recovery key: keep the
  password, its account code and the recovery key outside your devices.
- **"Change keys".** Every removal of a device, new password and new recovery
  key now gives your account new keys.
- **Signed sending for a while.** Use slow mode where a channel is misused.
- **Calls on another server.** A call runs on the server its conversation is on,
  always. `MOOSE_FEDERATED_CALLS` does nothing any more.
- **Conversations and communities stay on their server.** They can't be moved to
  another one, no server keeps copies of another's conversations, and none takes
  them over when their server is gone. Networks of servers are gone too. While a
  server is away, people read what their devices kept and can't send. What is on
  your server is as safe as its backups: have them copied to another machine
  with `sudo moose backup-copy`. `MOOSE_HUB_MOVES`, `MOOSE_REPLICAS`,
  `MOOSE_FAILOVER`, `MOOSE_HOST_FOR_MEMBERS`, `MOOSE_ACCOUNTS_FOR_HOSTED`,
  `MOOSE_NETWORK_SERVERS` and `MOOSE_NETWORK` do nothing any more.
- **The update deletes the copies** your server kept of other servers'
  conversations. A conversation that once moved to your server can't be opened
  any more: start a new one.
- **One account on several servers.** An account now belongs to the server it was
  made on. To take part on another one, open an invite of its: you make an
  account of its own there, with its own password and recovery key. The
  desktop and Android apps list your servers side by side.
- **Friends on other servers.** Two people write to each other where both have an
  account. Your friends from elsewhere, and the communities you joined there,
  are no longer in the app: ask for an invite of their server.
- **Members known by a key of their own.** Who joined a community from another
  server before this version isn't in it any more, and no name has "(may be
  someone else)" or "(not confirmed yet)" beside it: a name is always the
  account's own. Somebody without one shows as "someone unnamed".
- **Other websites can't read from the server,** but for its public card with its
  name and version, which the apps ask for when you add a server.
- **Moving an account** to another server, and following a friend who moved.
- **What only served several servers at once:** the page `/join`, "Keep direct
  messages on my server", and `MOOSE_RELAY`, which does nothing any more. The
  server process sends requests to push services and its own call server alone.
- **What the app kept of more than one server.** An app that did says that it
  can't go on from it: delete what it kept there and sign in again.

### Added

- **A server can move to another address.** The owner names it in the
  community's settings and signs with their password or recovery key, and the
  server moves with `moose export` and `moose import --new-address`. Everybody's
  app then finds the new address by itself, and goes only where the owner signed
  and the same server answers. Each device signs in there once more, so have your
  password and account code, or your recovery key, at hand
  ([docs/self-hosting.md](docs/self-hosting.md#move-to-another-address)).
- **The server is backed up each hour,** always encrypted. An install shows the
  key that opens the backups and asks for it back before anything starts.
- **A change that is cut off is finished or undone by itself,** at whatever
  moment the power went: installing, updating, restoring, moving.
- `moose export` and `moose import` take a server to another machine in one line,
  and close the old one.
- **`moose restore` works where the database is damaged:** it puts the damaged one
  aside, deletes nothing of it, and goes on with the backup.
- `moose-bot post` sends one message, a line or a file's text, as a bot and
  ends: for scripts and monitoring tools.
- Each release has the bot program for Linux on x86-64 ready to download.
- **The app says when your server keeps a removal from somebody:** if a
  member's app goes on without knowing that a person, a device or a right was
  taken away, others' apps send it that. Where it still doesn't know some minutes
  later, you read "Your server keeps changes from some members", with their
  names, until it does.
- **A ban can suspend the account too,** on the server whose own community it
  is. The box is ticked when you ban somebody. Unbanning lets them in again.
- **Ban who they brought:** when you ban somebody, the app offers to ban
  everybody who joined by their invites.
- **An account code** belongs to your password. Without it nobody can try
  passwords against a copy of the server's data, however weak yours is. You
  need it where you sign in with your password and none of your devices lets
  the new one in: a signed-in device shows it under **Settings › Privacy and
  security**. It changes with the password. The recovery key works without it.
- **Your servers side by side** in the desktop and Android apps: the list at the
  left also shows the other servers you are signed in to, and a press opens one.
  On Android a dot marks a server that notified you since you last opened it, if
  notifications are on there. On a computer it marks one where something was
  unread when you left it. Only the app knows this list, and it tells no server.
- **An invite to another server opens that server's own page,** where you make
  an account of its own. Your name is filled in, and you can change it. The
  other server isn't told of the account you have. You can still join with that
  one instead.
- [What the server knows](docs/what-the-server-knows.md) lists everything the
  server stores, what it tells of whom, and for how long.
- **The app asks now and then whether you still have your recovery key:** 30
  days after you saved it, 90 days after that, then twice a year.
- **A deputy.** The owner can name one member who may say how the community goes
  on after its server went back to an older state, and nothing else: in the
  member list, under Ownership. Everybody sees who it is.
- **Each release names all releases before it,** in the new file `RELEASES`. The
  desktop and Android apps remember what they saw and refuse a version that hides
  another, as one made for you alone would. They also tell you if the version
  you run isn't among those everybody gets. Keep a copy of the list and compare it
  with others: [docs/releases.md](docs/releases.md#the-list-of-all-releases).
- **Anybody can check the apps against the source:** built again with the same
  tools, the Windows, Linux and Android apps come out as the same files,
  Android's but for its signature. `scripts/verify-release.sh --rebuild` now
  builds and compares them too, and `--rebuild-server` only the server and web
  app, as `--rebuild` did
  ([docs/releases.md](docs/releases.md#rebuilding-the-apps)).
- The Android app no longer holds a list of its libraries that only Google
  could read.

- **New settings for whoever runs a server:** `MOOSE_BACKUP_EVERY` (every how
  many hours it is backed up) and `MOOSE_UPDATE_TIME` (when new versions are
  installed at night) take the place of `MOOSE_BACKUP_TIME`, and
  `MOOSE_COPY_EVERY` says how often backups are copied to your other machine.

- **Your list of devices says which are browsers,** and when a browser was last
  signed in or given your password. Its page comes from your server, which could
  have read there what you typed. Change your password in the app, and that is
  over. A device signed in by one that has left since says so too, and the
  desktop and Android apps name themselves in the list, not the browser inside
  them.

### Changed

- **Older messages open at once on a new device and for a new member,** though
  nobody else is online: the keys to them wait on the server, each sealed under
  the next, and no other member's app is asked. Only a device that signs in
  while none that could let it in is online still waits for one. This has a price: who has one
  present key of a channel and a copy of the server's database can open the
  channel's whole past. A member without Read Message History could do it
  together with whoever runs the server, and nobody would notice
  ([what one key opens](docs/what-the-server-knows.md#what-one-key-opens)).
- **Nothing goes with your name unless you say so.** Where the server gives the
  app no way to send without it, the app asks: *Send* or *Wait*. That goes for
  messages, files and deletions. What waits goes by itself once it can. Before,
  messages and files went with your name without a word. In slow mode nothing is
  asked, as the channel says that the server sees who writes.
- **Preparing to send no longer tells the server who is about to write.** Every
  app asks for what it sends with in the same amounts at the same kind of
  moments, for every channel. What still shows is who writes much in a channel.
- **The sending limits are 300 messages an hour in a channel and 2,400 in a
  community,** 100 and 1,200 for new members, for all of a person's devices
  together. They were 600 and 200 in a community. Up to 40 messages an hour may
  mention people, 12 of a new member.
- **The server can't read what people are called any more.** When you sign up you
  choose two names: what people call you, which members and friends see and the
  server doesn't, and what you sign in with, which only you and whoever runs the
  server see. The name you sign in with stays as it is; the other you can change
  under **Settings › Profile**, and it changes everywhere.
- **You have one name in each community,** not a name and a nickname. Who may
  change nicknames may change names.
- **A hidden channel's name is hidden too.** The server gives the names of
  channels and categories, topics, and the reasons of bans, kicks and time-outs
  only to members who may see them. Before, every member's app was given all of
  them and left them out. The audit log says of a channel you can't see only that
  it changed. What this doesn't cover is in
  [What the server knows](docs/what-the-server-knows.md).
- **The server can't read automod's words and links any more.** Apps go by them
  as before.
- **Friends are added by a friend link,** or from a community or group you are
  both in. Nobody can be looked up by a name or an address. Your friend link is
  in your profile. Two people of one name are told apart by the start of
  their account's id.
- **An invite link also holds the key to the community's names,** so that who
  joins can read them.
- **The server isn't told any more who your friends are,** whom you asked or whom
  you blocked. A friend request is sealed for whoever it is for, and the server
  keeps only a mark of the two and the day, for 30 days. An invitation to a group
  goes as a message in your conversation with each friend.
- **You can ask the same person once in 30 days** to be friends, also when they
  declined or you took it back. If they ask you, you can answer at once.
  Requests from somebody you blocked are dropped, and they aren't told.
- **"No friend requests"** takes the place of "No friend requests from
  strangers": the server turns away everybody but those you asked yourself.
- **The server isn't told any more who reads which channel of your community.** Apps
  ask for messages without signing in, with a pass that says only that its holder
  may read there. What the server can still see is in
  [What the server knows](docs/what-the-server-knows.md#reading). If your device's
  clock is more than 5 minutes off, older messages may not load: the app says so.
- **An update tries the new version on a copy of the database,** and goes back to
  the one before if it doesn't work. It needs room for that copy.
- **An install asks whether new versions may install themselves at night.**
- **Back up now** in the app works once an hour, not once in 6 hours.
- The app tells the owner when nothing looks after the server any more, when a
  part of it isn't well, and when a change is half done.
- `sudo moose private new-link` has no `--now` any more: make the new link, and end
  the old one with `forget-old` once your people have opened the app.
- `sudo moose set` takes only `true` or `false` for switches, but `yes` or `no` for
  `MOOSE_CALLS_ON_443`.
- `sudo moose uninstall --delete-data` deletes no Docker volume but the server's
  own, also where another of your Docker projects is called `moose`.
- **Giving power asks for your password or recovery key:** making somebody an
  administrator or letting them manage the server or roles, offering the
  community, naming a deputy, and starting over after a restore. Every app checks
  it, so nobody who only has your device can do these. Handing a community over
  takes either of the two now, not the recovery key alone.
- **A removed device is shut out for good.** Removing one asks for your
  password or your recovery key, and gives your account new keys in the same
  step: whoever holds that device can open nothing your account keeps from then
  on, not with your password and account code either.
- **Your devices are listed each time you choose a new password or recovery key
  or sign in with the recovery key.** Tick what isn't yours, and it is off your
  account with that one step.
- **Each of your devices has a key of its own, and none that they share.** What
  you do counts only from a device that is on your account at that moment, for
  the server and for everybody's app alike. A device that was taken off can't
  come back, sign anything or let another one in, whatever it kept. What you
  wrote with it before stays yours, and everybody can still read it.
- **You stay the same person for good.** A new password, a new recovery key or a
  removed device changes nothing for your friends: nobody has to check you
  again, and your safety numbers stay.
- **Signing in by a link hands over nothing secret.** The new device says whose
  account it joins, you press **Sign in** there, and the other device lets it in.
  Neither a code that somebody photographs nor the server can be used to get in.
- **"That wasn't me"** on a new sign-in asks for your password or recovery key at
  once and takes off that device with every one it let in.
- Signing out takes the device off your account at once.
- Your account code changes with each of these, also where the password stays.
  The app shows the new one; the one you wrote down before is void.
- A new recovery key is shown, and you say that you saved it, before the old one
  ends. Until you saved yours, the app asks for your password to show it again.
- After you sign a device out on that device, your others offer to make new
  keys.
- **The server no longer sees which lists your account keeps on it,** such as
  friends, blocked people and communities, or how long each one is. They lie
  there in sealed pieces of one size without a name.
- **You can replace a recovery key you lost.** With the old one a new key counts
  at once. With your password alone it counts after 7 days, and until then the
  old one does. All your devices tell of it meanwhile and name the device that
  asked. If that wasn't you, lock that device out there: that ends the wait.
- If the app closes before it has kept the recovery key of a new account, it
  says so the next time and offers to make a new one.
- What the recovery key opens changes only with the recovery key or with new
  keys. A device that is merely signed in can't change it any more.
- A second `moose-bot run` from one bot's folder is refused: the two spoiled
  each other's saved state.
- One server process serves a server. A second one started on the same
  database stops at once and says that another serves it.
- How many megabytes of files each person sent lately is now kept in the
  database, under a mark that doesn't name them, so a restart gives nobody
  more room. Backups leave it out.
- In a new community, members no longer make invites unless you let them. In
  one you have already, nothing changes: take **Create invites** from
  everyone under **Roles** if you want the same.
- By one member's invites at most ten people join in a day. There is no such
  limit for whoever holds **Manage community**. An account made with an invite
  counts too, whether or not it joins.
- The invites of somebody you kick stop working, as those of somebody banned
  did already.
- To open files one now has to be a member still, of the community or of the
  conversation they are in. Who was removed, banned or suspended, or deleted
  their account, gets no more of them from the server, though they once read
  the message. One person can open about 200 GB of the community's files an
  hour, or more where the files are very large.
- Backups no longer hold who used how much of their hourly limits.
- **The server no longer keeps who wrote a community's text,** also where it was
  sent signed in: in slow mode, over the hourly limit, or for want of another
  way. It kept that for 7 days before, and in slow mode as long as the message.
  Bots are as they were.
- **The server isn't told any more who pins or reports a message, or whose
  profile you look at.** The app does all three without your name. By the time
  and the network address somebody who controls the server can still guess:
  [What the server knows](docs/what-the-server-knows.md#reports) says how.
- **Pictures and descriptions are for members of the community alone.** Friends
  and people in a conversation who aren't in it see your name without them.
- **A moderator sees who really signed a reported message,** and is told where
  the message claims to be somebody else's.
- **The server no longer knows who publishes in a library.** Releases are opened,
  uploaded and published without saying who does it, and the server keeps no
  name with them. By the time and the network address whoever runs it can often
  still guess: [what the server knows](docs/what-the-server-knows.md) says how.
  The limits stay as they are. If you have uploaded a lot within an hour, the
  rest waits and goes on by itself. A library file can be 45,000 MB at most.
- **The server isn't told any more whom a message mentions,** nor which channels
  and threads you hear of while the app is closed. Your device leaves numbers
  that say nothing by themselves, and is woken by those. The server still sees
  which devices a message wakes:
  [what the server knows](docs/what-the-server-knows.md#notifications).
- **A device that isn't opened for weeks** is asked with a notification to be
  opened before its numbers run out, after four to eight weeks. Without that it
  would hear of nothing any more while the app is closed.
- What you muted for a while still arrives with the app closed, without a sound.
- The server isn't told any more which library items you made or published in.
  To hear of new versions of those while the app is closed, turn that on in the
  item's own notifications.
- In slow mode the app says that the server sees who writes there while it is
  on. Deleting a message doesn't let you write again sooner.
- Where a server wants to see who writes in a channel without slow mode, your
  message waits until you choose **Send** or **Keep as draft**.
- Whoever moderates is still told when many messages can't be opened, and can
  remove them. The app no longer says whom the server names as their sender.
- **After a backup was put back, the owner decides once for everybody** how a
  community goes on that lacks changes: their app lists what is missing, with
  whoever was removed or banned first, does again what they leave ticked, and
  starts over. Everybody else reads who decides, and their app follows by
  itself. Until now every member was asked. In a conversation of two either one
  decides. A group whose owner isn't in it there can only be read, and the app
  offers to start a new one with the same people.
- **After a backup was put back, the app marks what is gone:** under a message
  that your device has and the server lost stands "No longer on the server".

### Fixed

- What was deleted after a backup was made no longer stays on the server once
  that backup is put back: the app of whoever deleted it deletes it again.
- A changed app could get more mentions in one go than an hour allows. The
  server now gives nobody more at once than their whole limit.
- Sending limits no longer start anew when the server restarts.
- A suspended account's app can't send to the server's own community or open its
  files from that moment, also while nobody who manages the community is
  online. A changed app could go on for up to an hour before. Where more than
  six accounts are suspended in an hour without a ban, the later ones can still
  take that long.
- Only a device that reads a voice channel gets into its call.

## [0.19.0] - 2027-01-02

**If you run a server:** run `sudo moose update`, then update the apps.
Libraries, the notification choices for a closed app, sending limits and
signed sending need both.

- Libraries keep every version until someone deletes it, so they take room,
  also in your backups. They may fill half of `MOOSE_MEDIA_MAX_GB`, and
  **Settings › Your server** shows how much they use.
- Two new settings, neither of which you need to set:
  `MOOSE_MAX_LIBRARY_FILE_MB` (2,000), the largest file in a library, and
  `MOOSE_MAX_RELEASE_FILES` (100), how many files one release may have.
- Your server now learns more where your members use these:
  [README.md](README.md#security-model) says what.

### Added

- **Library channels,** for releases and documents. A release has a version
  name, notes and many files, and files can be added to it later. A document
  gets its next number with each upload, and two made at once are both kept.
  Every file shows its SHA-256, and is published as it is: hidden data in a
  photo or document stays in it. A version can be withdrawn, and the
  withdrawal undone later, or deleted. Whoever made an item can change its
  name and description. Search finds items and versions, and you can follow an
  item to hear of its new versions. Somebody else's version or item can be
  reported to the moderators. Only the roles picked when the library is made,
  and administrators, publish there; making one takes Manage Roles too. What
  you publish is sealed, but the server can tell that you published.
- **Polls,** in channels, threads and conversations: a question with 2 to 10
  options, one choice or several, and an end if you like. Everyone there sees
  who voted for what. The server can read neither the poll nor the votes.
- **A forum post can be closed and marked solved** by whoever wrote it, or with
  Manage Messages. The list says so. In a closed post only moderators write, and
  what others write after it was closed is folded away.
- **Forum posts can have tags,** up to five of the twenty a forum may have,
  made in its settings. The list shows them and can be filtered by one. Like
  other names, the server can't read them.
- **The title of a forum post can be changed** by whoever wrote it, as they edit
  the post. The list shows the new title to everyone, also to those who haven't
  opened the post, and search finds the post by it.
- **Pinned posts show at the top of a forum,** whatever is answered below them.
- **A forum can be sorted by newest posts** instead of by latest activity. Each
  device remembers the choice for each forum.
- **Signed sending for a while,** for when a channel is misused. Somebody with
  Manage Messages can require it in one channel for 1, 8 or 24 hours. Until
  then the server sees who writes there. Everybody who reads the channel sees
  that it is on, and what was written before asks before it goes. Moderators
  are also told when many messages there can't be opened, and can then remove
  them and time out whom the server says sent them.

### Changed

- **A channel's notification level, a mute and the threads you follow now count
  while the app is closed too.** For that, where you have such notifications
  on, the community's server is told which channels you chose a level for and
  which threads you chose to follow or turned off. It isn't told which threads
  you write in, except in a library: to hear of replies elsewhere with the app
  closed, turn on **Also while the app is closed** in the thread's
  notifications.
- **A large file is uploaded piece by piece.** One cut off goes on where it
  stood, and one that changes on your device meanwhile isn't sent.
- **A file over 50 MB is saved straight to the disk,** without being held in
  memory first, with its progress shown and a button to cancel.
- **A member may send 600 texts an hour in a community, and a new one 200:**
  one who joined less than a day ago and has no role. A long text counts as
  several, and one that changes how a post or item is listed as five. A new
  member may send 5 messages with mentions an hour beyond the first few. A text
  over the limit waits and goes by itself. Bots, webhooks and conversations
  have no such limit.
- **The server forgets after 7 days who sent a text that had to go signed in,**
  as one over the limit does. Before, it kept the sender for good. Copies on
  other servers never get it. In channels with slow mode and in libraries the
  sender is kept, as before for slow mode.
- **A server that keeps a copy of a conversation takes large files piece by
  piece.** A copy cut off goes on where it stopped. A slow server takes turns
  with the others, so that it doesn't hold them up.

### Fixed

- **A backup taken just after the server's clock was put back no longer ends up
  inside the one before it,** where it wasn't found again, and stayed readable
  after you had backups encrypted.
- **A message written while its sender was cut off can now be read by those who
  were away,** also after everybody else has restarted the app. In a channel
  where newcomers can't read the past, it could stay unreadable to them for good.
- **An Android link can no longer open a stranger's page inside the app.** One
  with a server's address written in an unusual way could do that. The app now
  never shows a page that comes from the network.
- **Somebody removed has less chance to take a conversation or community with
  them.** A server that followed one takeover moves on to another only once the
  server it followed gave way to it, and after a restore a move waits like any
  other change.
- **A removed member's takeover no longer stands where the other side had
  removed them,** when two servers take over at once: a server taking over now
  tells the others what it did since.
- **A role taken away during a takeover now really goes.** Where it was kept
  because a channel still denied it something, the member held on to it, and to
  all it allows, after that was lifted. It is now taken then, also if the
  community has since moved on purpose.
- **A ban made after a takeover now stays.** Where somebody banned during the
  takeover was banned again since, an unban from the other side, brought over
  later, lifted the new ban too.
- **Two takeovers at once no longer leave a conversation that no server takes
  messages for.**
- **A server that takes over now gives way only to the server the
  conversation's own record names,** not to whatever another server answers.
- **After a restore, an invite that was used up is named among what is
  missing,** once everybody who came by one since is back. Where the server
  still had it open, it let somebody new in, and nothing said so.
- **A copy kept by a server of several processes is up to date at all of them
  at once.** For up to five seconds after a change, some could show it as it
  was before and refuse to take over for a server that fails.
- **A long list of reports no longer fails to load.** With many reports of long
  messages it was too large to send. The newest open ones are now listed, and
  older ones follow as those are closed.
- **A file waiting to be uploaded is no longer mixed up with the next one you
  attach** when a conversation or community goes on at another server in
  between.
- **A photo taken back can no longer look as if it will go with its hidden
  data.** Where only the server still has it, without that data, unticking
  "Remove hidden data" now says under the photo that it is already removed.
- **Signing out with a full disk no longer removes your account from the
  device at the next start** when your home server refused the sign-out and the
  app closed.
- **Tab no longer throws you out of a long list,** such as its banned people:
  going through it quickly, on a slow device or after scrolling away, the next
  press could land at the other end of the list.

## [0.18.0] - 2026-12-28

**Everybody should update all their devices at once:** the website comes with
the server, the apps for computers and Android have to be updated too. The way
an app says who wrote a message has changed. One of 0.17.2 can't tell who
somebody new is, and whoever still writes with one can show to newcomers as in
doubt. An updated app doesn't show what one of 0.17.2 sends as it arrives, only
once it is opened anew, and what is sent from February 2027 on not at all.

**Before you update a server,** see that it has about 2 GB of free space.

### Added

- **You see when a member's keys changed,** also if your app was closed then.
  Until it has read something they wrote since, it says that it doesn't know
  yet who they are.
- **Moose notices when a member's key is used under another name.** What was
  written so is marked, and the member's card says what to do. If it is your
  own key, Moose tells you. Changing your keys, for which you need your
  recovery key, ends it for everyone and keeps your roles. Where that can't
  replace the key, Moose says to leave and join again; your roles then have to
  be given again.
- **A message waits for its files by itself.** Press Enter while they are
  uploading: the message stands below everything sent since and goes when they
  are there. Meanwhile you can write on, change channels, or take it back, and
  its files come back with it.
- **Messages written during slow mode** wait and go when it is over, in each
  channel at its own time.
- **A new password can be shown** while you choose it, and is hidden again once
  you submit it or leave the page.
- **After a server failed,** what somebody had taken away at the old one, but
  may no longer take away here, is listed for those who may. They can do it
  from there, and Moose first says exactly what is taken from whom. A ban
  lifted or a role given back before an earlier takeover, and undone by it, can
  be lifted or given again with one press.
- **When a server was put back to a backup and lacks something,** the app names
  what, and what was done there since by whoever may not, and goes on once you
  say so, where it can read the server's state. What weighs most stands first.
  Before, it could stand still for good.
- **Choosing one person among more than 200** has a search.

### Changed

- **Very large pictures,** of more than about 52 megapixels, or 4 where they
  move, aren't painted. Moose says so, and they can still be downloaded. Large
  ones show in a conversation by a small copy, and a phone paints fewer of them
  at once.
- **Very long messages** show their beginning and "Show more". Search shows the
  part where the word is.
- **A name that nothing confirms yet says so,** and the member's card says what
  confirms it. Members who haven't written since the update keep their names.
- **A text that is too long** says by how much, and stays in the field.
- **Mentions of two members of one name** say which of them you picked. Such a
  name typed by hand no longer notifies the wrong one, and one made to look like
  another member's address shows its own.

### Fixed

Messages and history

- **Messages written while a device was apart from its channel's encryption,**
  or before a server was put back to a backup, can be read by everyone who was
  there once somebody who has the key opens the app, also if yours was closed
  or offline in between.
- **When somebody else's change to a channel's encryption is refused,** waiting
  messages go within seconds, not after a minute.
- **A message nobody can open** no longer has every device in the channel ask
  for its key.
- **A message counted as invalid** for what the server hadn't answered yet no
  longer is, and one whose sender's entry comes late is read once it is there.
- **After a server failed,** who was removed, banned or let in again at the old
  one counts as it stood there in the end.
- **Messages sent again after that** show when they were first written, and
  what was lost with the server is told of until you've read it. Edits and
  reactions no longer go again by themselves.
- **After a community moved twice in a row,** messages the server in between
  never had come back.
- **After a restore,** what somebody changed with keys newer than the backup
  comes back too, and joining a community again keeps the keys of its older
  messages.
- **Forums show all their posts,** by last activity, and open much faster. Long
  threads load their older replies, and a search or a pin goes to any reply in
  them. Both say in the list where something is missing or still loading, and
  go on by themselves once the connection is back.
- **A message that waits for slow mode** goes by itself when its time comes,
  with its files, also after the app was closed. A wrong clock no longer makes
  the wait longer than it is set to, nor one that was set right since, on your
  device or the server.
- **"Try again" sends a message's files** as you chose them, also one that the
  server refused at the last moment. If they can't be had any more, Moose says
  so and doesn't send the message without them.
- **Going to an older reply in a thread** no longer leaves out replies that
  arrive at that moment.
- **Whoever you block in a community stays blocked** when they change their
  keys, until they join again under a new one.
- **Mentions work in every script.** A name with accents or vowel signs no
  longer notifies somebody with a similar name.
- **Somebody let into a channel** just as something else changes there comes in
  within seconds. Before, it could take up to a minute.
- **Removing or restricting somebody while you had no connection** is no longer
  dropped if they renamed themselves, left and came back or changed keys
  meanwhile.
- **An invite to a conversation that has since moved** to another server works.
  Before, it waited for ever.
- **In Safari,** Moose should no longer stay at "Loading…" after a reload,
  notifications don't end while it is open, and urgent notices aren't hidden
  behind the one about what Safari deletes. Where the browser's storage doesn't
  answer, Moose says so after 20 seconds, and what helps.
- **On Android, Enter on a connected keyboard** sends the message also while a
  word is underlined.
- **What you wrote for a channel that was deleted** is there to copy, and an
  edit under way outlives a restart of the app.
- **If a message can't be sent** because the disk is full or you were removed,
  Moose says so. You can copy its text, also where you were removed.
- **The countdown of slow mode** no longer jumps back.
- **A draft open in two tabs** is sent once.
- **Typing with an input method,** as for Japanese or Chinese, sends nothing
  and triggers no shortcut before a word is chosen, also in Safari.
- **A press counts** where a member's row was just drawn anew, and none counts
  that fell on something before you could see it.
- **An invite link that was cut short** says so, and an old one leads to where
  its community moved.

A full or damaged device

- **On a computer or Android, what a full disk leaves of Moose's storage is
  mended** before the app opens it. The app says so where more than an
  unfinished write is gone. The desktop app keeps a copy first, which you can
  delete in the settings; the Android app keeps none, and what it cuts is gone.
- **Where the device is too full to mend it,** you can free some room, open the
  app as it is or, on a computer, delete an older copy.
- **The warning that the device is full** goes once there is room again. On a
  phone, whoever is typing reads at once that nothing is sent.
- **Making an account or signing in** stops before the server is asked if the
  device can't store it, and says how much to free. A browser that doesn't take
  what an account needs is told of too.
- **An account that is damaged** says so and lets you sign in again. Nothing of
  it is deleted unless you choose that.
- **When Moose starts anew after a full disk,** it waits while a field has text
  that isn't saved, and never interrupts a call.
- **Signing out, removing a device and deleting an account** also work on a
  full disk. If something can't be deleted yet, Moose says what and why, and
  goes on at the next start.
- **An account that signed out** no longer opens again on that device. Signing in
  with another one, a second tab, or a sign-out the server refuses no longer
  deletes one that should stay: where it isn't clear, Moose asks.
- **After a forgotten PIN,** a device can be erased while another tab is open,
  also where the account's server is gone for good.

Calls

- **When the network changes several times,** a call connects again as soon as
  its server answers. It no longer waits up to 30 seconds for a connection that
  is gone.
- **A call starts** though its code couldn't be loaded the first time.
- **After a phone call or another app took the sound,** a call goes on.
- **One member with a changed app can't take the sound from the others.** Each
  device gives its key to each other one directly.

Servers and bots

- **A database that hangs** is let go within about a minute. Behind a pooler of
  your own, set a time limit there. One that refuses settings it doesn't know
  works now.
- **After its clock jumped ahead,** a server waits an hour before it deletes
  messages that disappear or are past their community's limit, and up to three
  days before it deletes anything else by its age, so that you can set the
  clock right. Once it is, what waited goes at once.
- **When many people come or go at once,** nobody's connection is closed for
  it.
- **An update** whose new index finds no room on the disk starts all the same
  and tells the owner.
- **Another server's absurd numbers** can't keep yours from starting, and
  taking a conversation over holds up nobody else's sending.
- **Webhook posts** to a community that moved here are taken. They aren't shown
  as a member's own words, also once the webhook is removed.
- **Going back to an older version with its data** gives no message number
  twice.
- **Copies of conversations from other servers** get new messages sooner after
  a restart, however many there are, and however many of those servers no
  longer answer.
- **Long logs of many conversations** are read piece by piece, so that they
  don't fill the server's memory at once.
- **A server put back to a backup** from before a conversation moved away lets
  it go again within minutes, if that was less than a week ago.
- **A bot** goes on after its disk was full for a while, and its program ends
  when it can't go on, so that whatever watches it can start it again.

### Faster

- Bans, new members, invite links and the member list open and update quickly in
  communities with thousands of people.

### Security

- The community's log ties each member key to one person, so nobody can put
  another name behind it unseen. Changing your keys replaces it, except where
  Moose tells you to leave and join again.
- A message that arrives must name the key it was sealed with outside and
  inside its signature, or it is refused. Older ones in the history are still
  read.
- The server keeps no key package that holds another device's keys, and deletes
  those it had.
- In channels of more than 40 devices too, the server bounds how often one
  person can have the encryption start anew.
- Every message is sealed with the same room for who wrote it, so that its size
  doesn't show the server what kind of member that is. Each takes at least
  about 2 KB for it.
- A file's name can't be turned around to hide what it is, and a link whose
  letters pass for others shows its real address.
- However long a message is, it doesn't hold up the app, and pictures are
  painted only up to a bounded size.

### Known

- **In a call,** somebody who comes in may be heard a few seconds later while
  others with changed apps disturb it
  ([SECURITY.md](SECURITY.md#known-limits)), or where many come at once on a
  slow line. "You can't hear Ada yet" then stands there until it is over.
- **"Some older messages here can't be read yet"** can show too early where
  somebody's device takes over a minute to answer. The app goes on asking.
- **Where newcomers can't read what was written before they came,** a message
  written while its sender's device was cut off from the others can stay
  unreadable for somebody who was away then, once all who could read it have
  closed and opened their apps. Ask its sender to write it again.
- **After a restore,** joining, or getting in with a recovery key, can be
  refused for minutes, at most for a day. It helps if another member opens the
  app.
- **Around a restore or a takeover,** somebody who was removed may still be able
  to send a conversation elsewhere for a while, as with earlier versions
  ([SECURITY.md](SECURITY.md#known-limits)).
- **If a conversation was moved by hand and its old server is then put back to
  before that,** what somebody writes there in the first minutes may not reach
  the others. Write it again.
- **If the new server is put back to before the move,** neither has the
  conversation, and everybody keeps only what their app holds. Look for what
  was moved there before you restore.
- **After a server failed,** somebody who changed their keys on it shortly
  before can be in a community twice. Remove or ban both.
- **A message whose files were still uploading** when the app closed comes back
  as not sent, and its files have to be chosen again.
- **In Safari and on iPhones,** the changes above were tried in the browser's
  engine only, not on a device.
- **On the website,** a browser can still delete what Moose stored when the disk
  runs completely full. Keep a few GB free and your recovery key at hand.

## [0.17.2] - 2026-12-28

**Before you update a server,** see that it has about 2 GB of free space.

### Added

- **`sudo moose stop`** stops the server until `sudo moose start`. Nothing else
  starts it again meanwhile, not even a restart of the machine.
- **A recovery key says which account it is for,** so signing in with it alone
  can't end in another account. The app says where a key can't tell yet.
- **The owner is told** when the server's certificate wasn't renewed, and
  `sudo moose doctor` tells of a clock that jumped.
- **The desktop app tries a new version once** beside the old one before it
  takes its place, and asks you about one that didn't start.

### Fixed

Messages and history

- **A connection that died without a word** holds nothing up for ever: the app
  notices and connects again.
- **The account opens** also where its kept messages or search index don't, and
  damaged messages are repaired when you ask for it.
- **Edits and answers stay where they belong.** An edit under way waits for you
  while you look at another channel, and what you write in a thread never lands
  in the channel.
- **A second press** on a button that moved doesn't answer, delete or send
  something else, and a change is made once however often you press.
- **A closed tab's unsent messages** are sent by one that stays open.
- **What can't be shown** takes only its own part of the page with it, and can be
  tried again.
- **When the storage never answers or a file is too large** for the device's
  memory, the app says so.
- **Downloads that break off** go on where they stopped.
- **If a channel's encryption keeps breaking,** it goes on within seconds each
  time, and one member can no longer change it without pause.

Calls

- **You hear each other sooner:** within about a second of joining or coming
  back, also while more people come.
- **A call says what is wrong:** a microphone or camera that is gone or taken by
  another program, a connection that is too weak, and within some three seconds
  that nothing comes through any more.
- **Your chosen microphone, speaker and camera** are used whenever they are
  there, and none is opened once the call is over.
- **A call goes on** when another of your devices declines it, and when the
  phone's language or text size changes.

Desktop and Android

- **Desktop:** settings and updates survive a power cut, a page that hangs can be
  opened again, a window whose screen is gone comes back, and a file that
  couldn't be saved is said.
- **Android:** new messages show also with fifty others unread, a page that hangs
  can be opened again, more than 32 files of one name can be saved, and the
  three buttons stay in sight.

Servers

- **A message once stored reaches everyone,** also if its sender's connection or
  the database went away at that moment.
- **After a restore,** new changes wait until members' apps gave back what the
  backup lacks.
- **A clock that jumped** deletes nothing by its age, and no backup from a wrong
  clock counts as the newest.
- **A power cut or full disk** during an update, restore, install or stop leaves
  a server that comes back.
- **A part that hangs** is started again by itself, and a database that no longer
  answers is noticed within about a minute.
- **Thousands who sign in at once** after a restart are let in without closing
  connections.

### Faster

- Forums, long member lists, channel permissions and thousands of reactions
  open without a wait, and each connection takes about a third less memory on
  the server.

### Security

- A notification never shows the words of a message that disappears.
- A stolen session alone can no longer overwrite what opens the account's vault.
- Suspending somebody ends what they could still send within seconds, once the
  app of somebody who manages the community is online.
- An invite or new conversation can't take the place of one your device has.
- A restore takes only plain files and folders that no other account can change,
  and with a key only an encrypted backup.
- More hidden data is taken out of HEIC, AVIF, WebP, WebM, MKV and MP3 files, and
  a JPEG XL with hidden data is refused.
- Requests relayed in parts, waiting webhook posts and keys made without end are
  bounded, and more kinds of private network address are refused.

### Known

- **A device whose disk runs completely full** can lose what Moose stored on it,
  as with earlier versions. Keep a few GB free and your recovery key at hand. A
  repair is being tested for the next version.
- **After a community moved to another server twice in a row** because servers
  failed, up to a week of messages the server in between never had can be
  missing on the second. The first server, once back, still has them.
- **A server you connected to a database through a pooler of your own** may not
  start, if the pooler refuses settings it doesn't know. The installed setup has
  none.
- **In a call,** when the network changes several times within half a minute, it
  can take up to 30 seconds to notice a connection that is gone.

## [0.17.1] - 2026-12-26

### Fixed

- **Android: the strips behind the phone's bars follow Moose's theme.** With
  the phone dark and Moose light, or the other way round, they had the phone's
  colour. The app's own windows and the picture shown as it starts follow too.
- **One member's changed app can't stop a channel any more.** Keys nothing can
  be encrypted to no longer keep others from joining, leaving or changing keys,
  and a group that keeps failing is started anew ever less often.
- **Someone who may only read a channel gets back in by themselves** when their
  device couldn't follow a change of its encryption. The server and somebody
  who may write there need this version.
- **In a call,** an app that couldn't follow a change of the encryption joins the
  group another app has started, instead of starting one more.
- **Names and statuses are held up for an hour at most at a time** by a member
  who makes keys and tells nobody, and new names after a lost key only once per
  member.
- **A suspended account can send for about an hour at most,** no longer two. The
  same goes for a device removed from an account with very many removed.
- **Nobody can list a device that is signed in to somebody else's account** on
  the same server.
- **What you asked for and failed is said,** everywhere, and the control goes
  back to what is so.
- **The app opens by itself** once a part of it that didn't load can be had, or
  the release that replaced it. A tab that opens during an update keeps its
  files.
- **With large text** the list of members no longer cuts the name at the top of
  a conversation.
- **A damaged file no longer holds up your messages.** Hidden data is taken out
  beside everything else, and for a limited time. A file that takes longer counts
  as one that can't be cleaned.
- **An update never ends a call,** also one that begins while the update is being
  installed. If you ask for an update during a call, the app asks again after it.
- **Less stays in what you send.** The colour profile of a HEIC, AVIF, TIFF, GIF
  or film no longer names what it was made for, and notes between MP3s that were
  joined are mostly found.
- **In Safari on a phone or tablet,** a tap on a message opens its tools, and a
  tap on Send sends.
- **On a phone,** a conversation's buttons stay within reach while you type below
  a notice.
- **When the browser deletes or closes what the app stored,** the app says so,
  even if it was only reading at that moment.
- **The conversation you press opens,** though a new message moves the list at
  that moment.
- **A server's copy of a community** lets members in as soon as it is complete.
- **Files sent while the server adds up someone's storage** are counted.
- **"Share again" after a dropped call** shares the screen and its sound every
  time, or says that it couldn't.

## [0.17.0] - 2026-12-26

This version adds nothing new. It mends what broke, stalled or got lost on the
way, and makes large communities quick. To update a server from 0.9.0 or later,
run `sudo moose update`. The website comes with the server; the apps for
computers and Android have fixes of their own.

### Changed

- **Large communities are much quicker.** With hundreds of members and channels,
  a message, a reaction, a status or an upload no longer has the app draw every
  row again. Each now takes a third to a half of the time it did.
- **Whom you're talking to stays readable on a phone.** The name at the top of a
  conversation comes first, at every text size. The rest gives way, and the
  lock that said the same in every conversation isn't shown on phones.
- **On a phone** a message's tools fit on one line, a friend's buttons stand
  under a long name, and choices, role colours and a call's buttons are large
  enough for a finger.
- **The server does less for the same work.** Slow mode in a long channel and
  clearing up after removed devices take a fraction of the time.
- Explanations under settings are set in the size they were meant to have.
- "Finish setting up" no longer offers what is still going on.

### Fixed

#### Messages and connection

- A connection that died without a word is noticed, and the app connects at once
  when the network is back.
- What you choose shows once your device has kept it: a friend marked as
  verified, someone blocked, a stricter setting, a status, a community left.
  Before, closing the app right after could lose it.
- One device that can't be added to a channel's encryption no longer keeps
  everyone else out of it.
- A device whose keys can't be used is asked again after a while, not without
  end.
- New messages are counted by the server's clock, so a device whose clock is
  wrong counts them right.
- A file lost on its way is sent again.
- Notifications go on though the server can't be reached as the app opens.
- If the app's engine doesn't load, Moose tries again before it says that it
  couldn't start, and then says what to do.
- The notice about a change that wasn't saved stays away once you've read it.
- Leaving a community that can't be reached says so.
- A call leaves nothing running once it has ended.
- Editing your last message on a phone shows **Save** and **Cancel** whole.

#### Computers

- A click on a notification brings the window back from the tray.
- If the page ends unexpectedly, the app loads it again instead of showing an
  empty window, or getting no notifications in the tray.
- The title bar and the menus follow the theme chosen in Moose.
- The window never opens larger than the screen.
- Messages go on while the window for saving a file is open.
- An update may take its time on a slow connection, says before it downloads
  when there is no room for it, and installs when you ask for it.
- The number of unread messages on the app's icon no longer stays behind when
  you sign out or the page has to be loaded again.

#### Android

- **Back closes what is open:** a dialog, a thread or a channel. Before, it left
  the app.
- The strips behind the system's bars have the app's colour.
- The app starts again if Android ended its page, and says so if that ended a
  call.

#### Servers and bots

- An app that is asleep no longer holds a connection on the server.
- Answers through port 443 arrive whole though a server was just replaced.
- A conversation that moved between servers opens though the database failed for
  a moment, and a failover that was taken isn't answered with an error.
- A bot in a quiet channel stays connected, notices a dead connection, and saves
  only when something changed. A program that ends early no longer takes its bot
  along.

### For developers

- The tests run in minutes instead of hours: each Rust test in a process of its
  own, the browser tests in independent parts, the install check on several
  machines at once. [docs/testing.md](docs/testing.md) says which to run when.

## [0.16.0] - 2026-12-26

Moose now asks for less and protects more. To update a server from 0.9.0 or
later, run `sudo moose update`. Before you update:

- **Update the server and the apps.** The website comes with the server. Apps up
  to 0.15.2 go on working, but ask for your password within 30 days of the
  server's update, and can't link another device or move your account. An app of 0.16 on an older server lacks what
  the server has to do as well: staying signed in, a forgotten password, friends
  who get you back in, managing passkeys, one answer for all your devices, and
  the Android app's own notifications and passkeys.
- **Verify again the people you verified on their card in a community.** Those
  numbers never matched between two people, so the marks are gone. Friends you
  verified under Friends keep theirs.
- **A forgotten password can't be set anew from a signed-in device for the
  first 30 days** if your account ever had a device removed or signed out. Your
  recovery key works meanwhile.
- **Your server keeps its settings.** New versions at night and calls on port
  443 stay off on servers you already have, unless you turned them on.
- **After a `rollback` to 0.15.2,** devices that weren't opened for 30 days have
  to sign in again.

### Added

#### Getting back in

- **Forgot your password?** A device that has been signed in for 30 days can set
  a new one, which counts after three days. All your devices are told, and any
  can cancel it.
- **Friends can get you back in** when you have lost your password, your devices
  and your recovery key. Under **Settings › Privacy and security** you choose 4
  or 5 friends whose safety number you checked, or 3 if the server is yours
  alone. If most of them agree, on a call or in person, you get your account
  back after 7 days. All your devices are told, and any of them can stop it in
  that time. Most of these friends could also take your account: after 7 days
  if you don't stop it, or at once together with whoever runs your server. So
  choose nobody who runs it. If you need your account back, ask from the app
  for a computer or Android: a website can show you a false code.
- **"Suggest a password"** fills in a few random words.
- **Passkeys** can be added and removed in Settings. In the Android app you sign
  in with one from Android 14 on, unless your server is private. There, on older
  phones and in the desktop app, your browser signs you in with it.

#### Privacy and security

- **Settings have a page "Privacy and security".** Its first line says that
  you're protected, or names the one thing to do. Below it stand the ways back
  in, this device, where you're signed in, who can reach you and what others
  learn. "Devices", "Blocked" and "Messages" are part of it now.
- **"Make this stricter"** lists what people at higher risk can hold tighter,
  each choice with its cost: hide text and sender in notifications, take no
  friend requests from strangers, lock Moose when you're away, strip songs
  completely, start new direct chats with disappearing messages, hold messages
  after any friend's key change, or while nobody in charge is around, and more.
  They hold on all your devices.
- **Friend links.** Under Friends, "Your friend link" holds your key: whoever
  adds you by it gets you, and nobody posing as you, as long as nobody changed
  the link on its way.
- **Swapped keys are found.** Apps hold the key a server gives for someone
  against what your friends, direct chats and communities show already, all on
  your device. You are asked only about a difference that the person's own
  recovery key doesn't explain.

#### Apps and calls

- **The Android app brings notifications by itself** while it is closed, with
  nothing else to install. Turn them on in Settings. Android then shows a
  notification for the connection, which you can hide. It uses some battery, and
  your server sees the phone's network address all day, and so roughly where it
  is. If you use ntfy, it stays, and you can switch.
- **Open the locked Android app with your fingerprint or face.** Your PIN or
  password works beside it.
- **The apps can get their own updates,** if you say yes, once a version has
  been out for three days. The Android app and the AppImage install them while
  you aren't using Moose. On Windows, Moose downloads them and asks you when to
  install. The .deb and the macOS app only tell you, as before.
- **Calls work on networks that allow only web pages,** as in some offices and
  hotels: where nothing else connects, a call goes through port 443. New servers
  have this on. On one that you run already, type
  `sudo moose set MOOSE_CALLS_ON_443=yes`
  ([more](docs/self-hosting.md#calls-on-restricted-networks)). With it on, an
  update refuses connections for about half a second.
- **"Less data" for calls,** in Settings, Voice and video: your voice then takes
  others about 19 MB an hour instead of 60, once everyone in the call has 0.16.

#### For whoever runs a server

- **"Your server" in Settings** shows how the machine stands: the last backup,
  where backups are, calls, the disk, the version and what comes next, each with
  the command that changes it.
- **Two buttons there** have the server back up now, or install the waiting
  version tonight. `sudo systemctl disable --now moose-asked.timer` turns both
  off.
- **New servers install new versions at night by themselves,** unless you say no
  when you install. A version waits 3 days from when your server first saw it,
  or 1 day if it is urgent, and is installed only if it is still offered
  unchanged. Newer ones no longer start that wait again. Calls put it off for 3 nights at most.
- **Choose** when backups are made, how long they are kept and how long new
  versions wait: `sudo moose set MOOSE_BACKUP_TIME=05:00`,
  `MOOSE_BACKUP_WEEKS=12`, `MOOSE_UPDATE_DAYS=7`.
- **Your server can tell an address of yours,** such as an ntfy topic, when
  something is wrong with it: `sudo moose set MOOSE_NOTICE_URL=https://…`. After
  a week of trouble, the other administrators are told that you are needed.

### Changed

- **A device you use stays signed in,** without asking for your password every
  90 days. One you don't open for 180 days, or remove, is signed out.
- **One notice at a time,** the most serious first. The others wait on the page
  "Privacy and security". An owner who was away for a day, or where a chat is
  hosted, no longer stands over your messages: "Conversation details", where the
  hourglass was, and Settings say it.
- **"Was this you?"** about a new sign-in is answered once for all your devices,
  with two answers. "No" signs the stranger out and leads on to new keys, or
  says plainly what is left to do without your recovery key.
- **Removing a device** asks whether you still have it, and offers new keys
  where you don't. It can also remove the devices that one signed in.
- **Moving your account** to another server asks for your password, passkey or
  recovery key first, and the code for linking a device has six digits.
- **The recovery key is asked for after your first message,** not before it. You
  can copy it, save it as a file or print it, and type its last group,
  after the last dash, to show that you have it. "Later" puts it off, longer each
  time, and never for good.
- **A group or a private channel goes on without its owner.** When neither the
  owner nor two other moderators were seen for a week, you are asked whether to
  send anyway, instead of having to wait, and again after each further week.
- **Inviting is safe by default.** "Invite people" offers a link that works for
  7 days. The one that never expires is under **Options**.
- **"Create channel" has a Private switch.** Nobody but you, the owner and
  administrators sees the channel until you add them.
- **The invite page offers the app** for the visitor's system, and opens the
  invite in it. Invites to servers in private mode open in the apps too.
- **Notifications are offered once,** when you have a first conversation.
- **Each file decides for itself.** A photo, video or recording whose hidden
  data can't be removed has "Send as it is" and "Remove" on its own chip. Every
  other file in the message is still cleaned.
- **Songs keep their names.** An MP3 or FLAC with both a title and an artist
  keeps its title, artist, album, track number and cover. Everything else in its
  notes still goes.
- **In Safari, Moose says first** to add it to your Home Screen or Dock, as
  Safari otherwise deletes everything after 7 days without a visit.
- **On Android and Linux the system keeps the key to what Moose stores** sooner:
  once the app has seen that your password opens it too, no longer only after you
  saved the recovery key. A copy of the app's files then opens nothing.
- **A call that your network blocks says so,** and what to try. People you
  verified carry their mark in a call too.
- **Someone from another server who hasn't written yet** shows as "New here, no
  name yet", with a short mark of their key.
- **A server that seems to hide changes** is named, with what that may mean and
  what to do. Messages that weren't sent have a **Copy** button.
- "Approval" says that newcomers can already read every channel that isn't
  private.
- The hardest texts are rewritten in plain words, and waiting says what to do.

### Fixed

- Verifying someone on their card in a community and as a friend compares the
  same number, and a check made in one place counts in the other.
- A file sent again after its message failed keeps the plain name it was first
  sent under. A recording that isn't a song no longer keeps its own file name
  when hidden data is removed.
- Photos lose the words in their colour profile, which could name a screen.
- A file larger than the server takes is refused at once, and several are named
  together.
- On a phone, the first tap on "Try again" counts.
- One server that never answers no longer keeps back other people's friend
  requests.
- Linking a device says so when the server stops answering. Before, both devices
  could wait without end.
- An app's sign-in link that didn't open in the browser can be tried again.
- An invite, setup, friend or device link opened in a tab that shows an earlier
  one takes its place. Before, nothing happened.
- If the connection breaks as you turn on your microphone in a call, it comes back
  by itself. Before, you stayed muted, as if the microphone were broken. A screen
  or camera stopped like this has "Share again".
- A file you chose stays in its message while the connection is away, and goes
  once it is back.
- If a server can't look for new versions for 3 days, its owner is told.

### Security

- **Sign-ins end when they should.**
- **Your voice in a call leaves at a steady beat.** Before, the moment each packet
  left differed slightly with sound and silence, by less than a tenth of a
  millisecond on average ([what was measured](SECURITY.md#known-limits)). It adds
  at most 20 ms.

## [0.15.2] - 2026-12-25

### Fixed

- **The app opens where the browser's storage stalls.** Opening or reloading it
  could wait for minutes on a file the browser had kept, with a new release
  waiting behind it. After 2 seconds it asks the server instead.
- **"Remove hidden data" leaves no notes at the end of a sound that was cut.**
  They could pass for its last piece. The last piece of an MP3 or AAC, mostly
  less than a tenth of a second, is now always silent. So is the one before
  room or notes in the middle, where an MP3 was put together from several; an
  AAC like that is refused, and an MP3 with room in more than 20 places. An Ogg's last page goes when it
  isn't whole. A WAV shorter than it says is refused, unless it
  was recorded with its length unknown: then the notes after it go, or it is
  refused where their end can't be told.
- A WebM keeps no words after what says how its Opus sound is played.
- "Remove hidden data" has limits now, far above what real files reach, against
  photos, films and sounds made to take up all the memory or minutes of time.
  All such files known are refused, or cleaned in seconds.
- Cleaned instead of refused: Ogg files joined one after another, Opus sound
  for all directions, and WAV files that don't say how much they tell of
  themselves.

## [0.15.1] - 2026-12-25

### Fixed

- **"Remove hidden data" keeps only the sound of an MP3, AAC or FLAC,** and
  takes out whatever stands after it, and the notes before it. It used to look
  for the kinds of notes it knew, so a note of another kind, or one with stray
  bytes after it, could stay in a file taken for clean. Where the sound isn't
  seen to end, as before a note of a kind it doesn't know, its last piece goes
  too: mostly less than a tenth of a second, in a FLAC at a low rate up to half
  a second. Refused are files with something unknown before the sound or
  anything within it, as some joined ones have, and the rare MP3 that doesn't
  say its bit rate.
- **What such files say of how they are played is looked at too,** in FLAC, WAV
  and Ogg: only as much stays as that kind of sound needs. A FLAC loses its list
  of places to jump to and the sum of its sound, which players do without.
- A sound file made to take up all the memory, or hours of time, no longer can.
  "Remove hidden data" says that it can't clean it, or cleans it.

## [0.15.0] - 2026-12-25

To update a server from 0.9.0 or later, run `sudo moose update`. To move an
account in the Android app, update the app and both servers.

### Added

- **"Move home" works in the Android app.** Take your account to another server
  you're a member of without a browser or the desktop app. The new server's page
  opens over the app, and once you have chosen how to sign in there, the app goes
  on at your new home. Notifications go along if you had them on.

### Changed

- **A community's server no longer writes down whose device asked for a
  channel's keys, or whose answered.** When someone joins, or adds a
  device, their app asks the others for the keys to older messages. The server
  used to note both devices for as long as it kept those messages. It now notes
  neither, and clears what it noted before when it next starts. The running
  server can still tell. A copy of its database no longer says who answered,
  but it still shows when people joined, so it often lets one guess who asked.
  Backups made before this version keep the names until they are replaced, and
  copies on other servers until those servers update.
- **A copy of a community takes over from its old server a little less often.**
  The old server no longer keeps whose app sent such a message. So if one
  reached it while it was thought to be out of reach, it may refuse the
  takeover, whoever sent the message.
- **If the new server's last answer is lost, "Move home" now says that your
  account may have been made there,** and which name to sign in with. So does
  that server's sign-in page on the same device, for up to 30 days. Also on the
  website and in the desktop app.

### Fixed

- Notifications you turn off stay off on that device, also when your server
  doesn't answer and you close the app, on the website and in both apps.
- **"Remove hidden data" no longer takes some films from the 1990s for clean.**
  A QuickTime film with sound compressed as was usual then (IMA 4:1, MACE)
  can say its sound is longer than it is, and what a camera or a program wrote
  after it stayed in the file. The app now says it can't clean such a film.
- **"Remove hidden data" takes out the notes at the end of a FLAC,** also where
  they aren't the very last thing in the file. MP3 and AAC files with empty room
  after such notes are cleaned too. Until now the app mostly said it couldn't
  clean them, but it took some for clean, and some files that were joined from
  several, with the title and the artist still in them.
- A command for a bot that can't read the channel yet, as while its program has
  never connected, is refused, and the app says so. It used to show as sent, but
  the bot never got it.
- A device that signs in by a device that is still signed in is always named in
  the notice your other devices show, also when the server stopped just then.
- After you move home, a friend whose home is the server you left keeps one
  conversation with you, instead of getting a second beside it. And no friend's
  invite can close a group, or your conversation with somebody else.

## [0.14.0] - 2026-12-24

To update a server from 0.9.0 or later, run `sudo moose update`. Files and
mentions go without their sender once both the server and the sender's app have
this version; until then they go as before.

### Added

- **Sign in to the desktop and Android apps by your server's name.** Type
  `chat.example` on the first page, then your name and password. Until now the
  page took only an invite or a setup link, which nobody who already had an
  account was likely to have.
- **Come back by a device that is still signed in.** Signed out in an app, with
  only a passkey? "Sign in again" now offers "Use a signed-in device", and keeps
  what this device has. The apps also remind you to set a password, which you can
  add beside your passkey.
- **"Use another server"** is on every page of the apps before sign-in, and
  servers can be taken off the first page's list.
- **"Move home" works in the desktop app.** The Android app says where to do it
  instead.

### Changed

- **In a community's channels, the server isn't told who sent a file, or who
  mentioned someone.** Plain messages went so already. It still learns whom a
  message mentions, to notify them. A channel with slow mode is the exception.
- **Calls don't give away when you speak.** Your app sends the same number of
  packets of the same size in silence as in speech, no longer tells the call
  server how loud you are, and with push to talk sends silence while the key
  isn't held. A call uses more data for it: about 60 MB an hour for each person
  you hear, and as much for what you send.
- **Voice is sent at 96 kbps, or 128 with "High".** The 64 kbps setting is gone:
  below about 80 kbps the way speech is coded shows in each packet.
- **Strangers' servers don't see your network address.** Someone who asks to be
  your friend, or is in a community with you, may be on a server of their own.
  Your server now looks them up and fetches their picture, instead of your
  device, once it has this version too. To suggest a nearer server for a conversation or a call, your device
  contacts only friends' servers and those you are connected to. To add someone
  whose server your own can't reach, as one at a home network's address, add
  that server first.
- **Calls no longer contact Google and Twilio.** Your browser asked their public
  servers for its own address as each call began. Calls don't need it.
- **Your devices' names are hidden.** Anyone could read which browsers and
  systems you use, and the second you signed in on each. A device you sign in
  on from now on shows them to your own devices alone. The first of your devices
  to open this version takes the names of those already there out of what your
  server gives anyone who asks. Channels and conversations such a device is in
  already keep its old name in their records, where the server and members' apps
  can still read it. Until your other devices have this version, they show
  "Unnamed device".
- **Camera files that can't be cleaned lose their name** when "Remove hidden
  data" is ticked, as it often is the time they were made.
- **The server writes down less.** It keeps the day, not the time, of a
  session's last use and of the last sign-in from a place, so Settings shows only
  the day too. The places an account signed in from are kept 100 days instead of
  180, and no new backup holds what it takes to read them. Backups made before
  0.14 can still give away IPv4 addresses: delete old copies you no longer need.
- **The server's log names nobody** in calls, no network anyone connects from,
  and other servers only where you may have to talk to their owner. The
  database's log no longer shows the values of rows it refuses. The self-hosting
  guide says how long logs last and how to clear them.
- The apps remember a server only once you are signed in there. The desktop
  menu's "Open Invite Link…" is now "Open a Server or Link…".
- **A member can send some 30 messages an hour that notify others without the
  server knowing the sender.** More than that are sent with it.

### Fixed

- An invite that no longer works still lets you sign in to the account you have
  there.
- After an account moved, "Sign in there" stays in the app.
- "Add a server" takes links without `https://` and explains a server's bare
  address. An e-mail address typed as a Moose address is explained too.
- Clearer words when you link a device at the wrong server, open an invite in a
  browser while signed in only in the app, or open a private server on another
  device.

## [0.13.0] - 2026-12-24

To update a server from 0.9.0 or later, run `sudo moose update`. What is new is
in the apps, so the Android and desktop apps need this version too.

### Added

- **"Remove hidden data", a box to tick for each message.** It shows when you
  attach a photo, a video or a recording, and is ticked unless you untick it.
  Ticked, your device takes out where and when the file was made, with what,
  and other notes, before the file is encrypted. The picture and sound aren't
  compressed again. Unticked, the file goes exactly as it is, under its own
  name.
- **Videos and sound are covered too:** MP4, MOV, WebM and MKV; MP3, M4A, AAC,
  WAV, FLAC and Ogg (Opus, Vorbis, Theora). The tracks in which phones, action cameras and drones
  write their position are removed, and with them subtitles inside the file. A
  WebM or MKV with subtitles can't be cleaned, and Moose tells you so.
  Music loses its title, artist and cover.
- **TIFF and JPEG XL photos are covered too,** and a HEIC or AVIF photo loses
  its small preview and depth picture, which can show it as it was before you
  cut it.
- **File names say less.** With the box ticked, photos are sent as `photo.jpg`,
  videos as `video.mp4` and so on, as cameras write the time into names. MP3
  and FLAC files keep their names, unless they look like a recording's.
- **A note on files Moose can't clean:** PDF and Office files, which may name
  their author, and raw camera files and other kinds of video
  and sound.

### Changed

- **A server no longer sees the exact size of new files.** They are padded
  before they are encrypted, which takes up to 12% more room. What you save is
  the same file, byte for byte.
- **Link previews in the desktop app are off until you turn them on** under
  Settings, Messages. To make one, your device visits the site, which then sees
  your address. If you had set this yourself before, your choice stays.
- **A file that can't be read well enough to clean it stays in your message**
  and says so, so that you can untick the box or remove it.

## [0.12.0] - 2026-12-24

To update a server from 0.9.0 or later, run `sudo moose update`. The Android
and desktop apps need this version too before they remove hidden data from
photos.

### Added

- **Photos are sent without their hidden data:** where and when they were
  taken, with which camera, and what other apps wrote into them. It is removed
  on your device before the photo is encrypted. The picture itself isn't
  compressed again. This covers JPEG, PNG, WebP, GIF, HEIC and AVIF. A photo
  that can't be read well enough for that isn't sent, and the app says so. What
  a phone adds to a photo, such as a short film or extra brightness for HDR
  screens, is removed too. Videos and other files are still sent as they are.

### Fixed

- **You are listed as online as soon as the member list shows.** Before, your
  own name stood under "Offline" for a few seconds after a start, though its
  mark was already green.

## [0.11.0] - 2026-12-24

**Update the server first, then the apps:** most of what is new is in the apps.
To update a server from 0.9.0 or later, run `sudo moose update`. It backs up
first and goes back by itself if the new version doesn't start. From 0.8.1,
run `sudo moose update --newest --releases` once.

If the server of a community still runs 0.9, up-to-date apps can warn there of
something a moderator may do: letting people into a channel they can't see
themselves. So have that server updated before the apps.

What Moose can't do now stands in one place, in the
[README](README.md#what-moose-cant-do).

### Added

- **The Android app notifies you of messages,** also while it is closed. For
  that, install an app that delivers pushes, such as ntfy, open it once, then
  turn on Settings › Notifications in Moose. A push says only that there is a
  message or a mention, never what it says. Without such an app Moose notifies
  you only while it is open. No Google service is used.
- **Scan a new device's code in the Android app,** under Settings › Devices ›
  "Link a device".
- **A recovery key you never saved isn't lost after 30 days.** After that, the
  device keeps a copy that only your password or passkey opens, under
  Settings › Account, also after you change your password or keys on it. Once
  the device can't show the key any more, a card says so. The copy doesn't help
  if you forget the password, so save the key.
- **Forgot your password on a device that is signed in?** "Change password…"
  takes your recovery key too.
- **The app says which name you sign in with** as you make an account, beside
  your recovery key and as you sign out. Accounts made with a passkey are told
  how to sign in in the apps.
- **Signing out says how many messages were never sent** and would be deleted.
- **Names that nobody can read any more can be replaced,** also in a group or
  a conversation of two. After three days, any member who may change their own
  nickname can press "Start names anew…". Everyone is shown who did it. Whoever
  manages the community can then give new names.
- **Communities can keep copies on other servers, and move there.** Where a
  community's server is in a network, members with "Manage community" find
  "Copies on other servers" in its settings. Nothing is copied until one of
  them chooses it. With copies on, a community whose server can't be reached
  for 15 minutes moves to one of them by itself, for a week at least. **Its
  webhooks and bots don't follow, and don't work again after it moved back.**
  See [Your server and other servers](https://github.com/commvnist/Moose/blob/v0.18.0/docs/other-servers.md).
- **Owners are asked to make someone they trust an administrator** once others
  have joined, so that the community can go on if they lose their account.
  Private channels pause a week after the owner was last there, until two
  moderators besides whoever writes have been there. The app says so, and an
  administrator can make people moderators.
- **After you move your account, a device that was locked offers its lock
  again,** where the old server runs 0.11 too. The lock doesn't move along.
- The desktop app says when the computer's disk is nearly full.

### Changed

- **The app starts sooner,** most in big communities and on slow phones: your
  messages show first. The first visit to the website loads less.
- **The first message after opening the app goes out sooner** in communities
  with many channels. With 200 channels it took about a minute.
- **Pictures are kept on the device,** encrypted as they came, up to 100 MB.
  They show without loading again, also offline, and go with their message.
- **A new device gets into a channel sooner** when only your other devices can
  let it in: within about 12 seconds instead of up to a minute. Meanwhile it
  says whom it waits for.
- "Finish setting up" says what the recovery key is for, and comes back in the
  key's last 7 days whatever "Later" said.
- Names are taken as people type them: `mary-jane` and `mary_jane` stay as
  they are. Accounts made before go on working.
- If you moved your account again, or back, a device still signed in at the
  server in between asks whether to follow, if the account came there with
  0.11.
- On a phone, one notice at a time stands over the messages.

### Fixed

- **A change to a community isn't lost when the connection drops** or the app
  is closed. The app makes it once if it still fits. Otherwise a notice says
  what wasn't saved, until you have read it. Until now such a change could also
  overwrite what someone else had just changed.
- **When a server refuses one change, the others waiting behind it are still
  made.** Until now a message could seem deleted that wasn't.
- **Messages sent while your device was away open in more cases,** in
  channels where Read Message History is off. Until now some stayed unreadable
  on that device for good.
- **A phone or browser that loses its connection without a word is notified of
  what it missed.** Until now a device that was switched off, lost its network
  or was put to sleep counted as connected for up to two minutes, and nothing
  told it of messages from that time. It is now woken within about half a
  minute, or within about two minutes if only the app sleeps. This holds for
  servers the device is connected to directly. Conversations on another server
  that it reaches through yours stay as they were.
- **A new device shows the names of channels at once,** also where nobody has
  written yet.
- **A message no longer waits without end** when a server leaves out what is
  needed to send it without your name. After about 30 seconds it goes out with
  it, as in a direct conversation.
- In the Android app:
  - "Scan their code" in "Verify" no longer closes the app, and a call with it.
  - "Leave" in the notification of a call ends the call and frees the
    microphone even if the app hangs.
  - Where Android System WebView is too old, the app says what to update,
    instead of closing or staying white.
  - The name you typed at an invite stays when you look at another app for a
    moment, for a day at most. Your password isn't kept.
- If a change of your password or keys leaves no copy of your recovery key on
  the device, the app says so and shows the key for saving. Settings says what
  to do when the key is lost.
- Messages that came while an older version of the app was open, and should
  disappear, now do, where their server still has them. A long channel opens at
  once after that.
- Leaving a community counts also where the connection dropped before the
  server's answer.
- A status shows again after a server was restored from a backup.
- An empty channel no longer says "Say hello!" before its messages are there.
- A join refused because this device's clock was wrong goes on by itself once
  the clock is right.
- A channel says why it waits when someone else lists your device as theirs:
  who that is, and what ends it.

### For whoever runs a server

- **Before you update:** nothing has to be set.
- **The app tells you when something is wrong with your server,** and nobody
  else: a backup that failed or is long due, a disk that is nearly full, an
  update or a copy that didn't work, and a new version. It is one line, with
  what to do ([What the app tells you](docs/self-hosting.md#what-the-app-tells-you)).
  To know of new versions, the server asks GitHub each night which is the
  newest, as `sudo moose update` does.
- **Backups can go to another machine each night:** `sudo moose backup-copy
  backup@nas.example.net:moose-backups`. The key it uses can only add files to
  that one folder. A line of your own in `sudo crontab -e` goes on working;
  delete it once `backup-copy` works.
- **New versions can be installed at night:** `sudo moose auto-update on`. They
  come 3 days after they are out, wait while people are in a call, and are
  taken back if they don't start. It is off unless you turn it on.
- **After a power cut in the middle of an update, a restore or another
  change,** the server goes back by itself to what ran, once the machine is on
  again.
- When the machine was off for more than a day and a half, or its disk was put
  back to an earlier state, the app asks you which it was.
- **A takeover is final after a week.** If a server took a community over and
  the old one comes back later than that, both go on, as before. The owner of
  the new server is now told in the app, and
  [the guide](https://github.com/commvnist/Moose/blob/v0.18.0/docs/other-servers.md#when-a-server-is-gone) says what the two
  owners can do. Within the week, an old server restored from a backup made
  before copies were turned on is told of the takeover until it takes it.
- **Channels in which nobody could send after
  `sudo moose set MOOSE_GROUP_MODE=per-channel` work again** once the server is
  updated.
- A backup that another account had copied can be put back. Until now the
  server didn't start after it.
- With a full disk, commands say so. `sudo moose doctor` says when nightly
  backups are off, and how to turn them on.
- Notifications need an ntfy server with a public address. Where your server
  finds none, as with one only in your own network, the app now says so
  ([Notifications](docs/self-hosting.md#notifications)).

### Security

- **The server learns less about who wrote a message:** the app is stricter
  about what it accepts from a server for sending without your name. A device
  whose clock is off by an hour or more sends with it.
- **If a server lets someone let people into a channel they can't see
  themselves,** which the community's rules don't allow, the app says who did
  it. What you write there waits until you send it anyway, or until someone who
  may put it right does so. In a voice channel you leave the
  call, and can join anyway. Whoever was let in gets no keys to older messages
  from your app. A bot's posts wait there too, and nobody is told of those.
- **A device that was signed out leaves the groups at once, for every app,**
  also where it was somebody's only one.
- **An older status is never shown as the current one,** also after the app
  was closed and opened.
- **On computers, traces of the key from before a device was locked are
  cleared** from the app's files after the next two starts, where there is
  room. On Android and in browsers they can still stay for a while.
- All apps agree on whose a device is and on who reads a channel, whenever
  they joined.
- One member's messages can't push out the keys to names that others sent.
- A tab of an older version, left open while you signed out and in again, no
  longer brings the old account back.

### Going back to 0.10

- **To go back,** run `sudo moose rollback`: 0.10 runs again with your
  messages, files and settings as they are now, and
  `sudo moose update --newest` brings 0.11 back.
- The app doesn't tell you any more how the server is doing, nor of an old
  server that comes back after a takeover; `sudo moose doctor` says the first.
  Backups and their copies go on. Nothing new is installed at night until you
  updated again.
- A community that keeps copies goes on working. In the web app nobody can stop
  its copies or move it until the server runs 0.11 again; desktop and Android
  apps of 0.11 still can.
- An app of 0.10 forgets changes that the server hadn't taken yet, without a
  word, and sends what waited in a channel somebody was let into against the
  rules. In the Android app, notifications stop while Moose is closed. They
  come again once 0.11 was opened.

## [0.10.0] - 2026-12-23

To update a server from 0.9.0 or later, run `sudo moose update`. It backs up
first and goes back by itself if the new version doesn't start. From 0.8.1,
run `sudo moose update --newest --releases` once. Then update the apps: most
of what is new needs both. **On an Android phone with less than about 3 GB
free, update the app soon,** and link a second device or have your password
and recovery key at hand: the app can only protect messages that are still
there.

"For whoever runs a server" and "Apps from before 0.10" below say what to
know first.

### Fixed

- **Calls from the Android app have a microphone and camera again.** Since
  0.8.1 you could only listen there. The app asks when you first use them,
  and says where to allow them if Android no longer asks.
- **The Android app stops before a full phone can cost you your messages.**
  When a phone runs low on space, Android's browser part can delete all that
  an app stored. Moose now warns before that. If space still runs out, it
  closes, says how much to free, and opens by itself once there is room. With
  less than about 6 GB free it also closes when you leave it, and takes a few
  seconds longer to open.
- **A change to a community that can't be made now says so,** as while its
  server can't be reached, and what you chose stays there to save again. It
  looked done before, and was lost.
- **Changing your keys is safe with several tabs open.** Messages, drafts and
  unsent messages stay, also where Moose was just saving. If the device can't
  save at that moment, your communities stay too, and a further change waits
  until the last one has reached all of them, and says for what.
- **Signing out, or in again, in one tab holds for the others.** A tab left
  open from before loads again and changes nothing.
- **Channel names stay readable after "Change keys"** in a community where
  nobody has written yet, instead of "Loading…". A community in that state
  opens again by itself if this device made an invite link to it, or when you
  open one. Otherwise Moose says what brings the names back.
- **A device without room says so,** and how much to free where it can tell,
  instead of "You're offline". A message it can't store is marked "Not sent"
  and keeps its words, and Moose goes on by itself once there is room. A full
  device no longer loses some of its oldest messages.
- When the browser or the system deleted what Moose stored, Moose says so and
  offers the ways to sign in again, instead of the page a new person sees. If
  it happens while Moose is open, what you typed stays there to copy. Safari
  can delete the note this needs as well.
- In a community that moved to another server, or was read from a copy, new
  messages are there again at the next start, mentions are marked, and
  threads and pins work.
- A message sent just as another community opened could go there. It now goes
  to the one you wrote it in, and a change asked for in one community, such as
  a ban, is never made in another.
- A message that failed to send and was removed is no longer sent if the app
  closes right after.
- Search no longer misses a message that arrived while it was searching.
- A device closed right after it was let into a community is less likely to
  miss what others write until it is opened again.
- After moving your home to another server, reloading at the wrong moment no
  longer shows the community there as if you weren't in it.
- In very rare cases, new messages in a conversation that had just moved to
  another server could fail to send once, or not show as new.
- On phones with an older Android System WebView, "Join" in the Android app did
  nothing. It works there now, and the app never takes its own files from a
  server.
- Some Android WebViews and browsers older than version 114 showed a white
  page. They work now; much older ones still don't.

### Added

- **Messages can disappear.** Choose 1, 7, 30 or 90 days, or 1 year: in a
  community whoever may manage it, in its settings; in a group its owner, in
  the group's details; in a direct conversation either of you, with the
  hourglass at the top. It holds for messages sent from then on. A line above
  the message box says how long they stay. When their time is over they go
  from every device, with their edits, reactions, files and notifications,
  and from search; servers delete their copies within about an hour, in a
  channel with slow mode after 6 hours at the earliest. It can't stop anyone
  from keeping a message with a screenshot, a saved file or a changed app,
  and backups can keep it longer. A message someone reported stays on the
  server until the report is closed. A device whose clock is behind hides
  them, and deletes them once its clock is right; no server can have them
  deleted from your devices early.
- **Set your status.** Press your name at the foot of the list (on a phone,
  your picture beside the servers) and choose Online, Away, Do not disturb or
  Appear offline, on all your devices at once. A status message with an
  emoji, such as "🌴 On holiday", is end-to-end encrypted and clears by itself
  after the time you choose: today, unless you say otherwise.
  - **Do not disturb** stops notifications, sounds, ringing and the number on
    the app's icon, for a time you choose or until you change it. A call
    still shows, without a sound. "New sign-in" and "Your password was
    changed" still come. Where your account's server is older than 0.10,
    a closed phone can stay silent after you end it on another device, until
    you open the app there.
  - **Appear offline** shows you as offline to members everywhere, on their
    older apps too. The servers your conversations are on still know. Where a
    server is older than 0.10 you still show as online, and Moose names it.
  - You show as away once none of your devices was used for ten minutes, but
    not in communities of more than 1,000 members. The desktop app goes by
    the whole computer; under Linux with Wayland, and on the website, it goes
    by the use of Moose. A phone with Android 15 or newer shows as offline a
    few seconds after you leave the app, unless you are in a call.
  - People you blocked don't see your status or message in a community or
    group you share, unless you choose so. Someone who takes part under a key
    your app hasn't learnt can't be recognised.
- **On Android and Linux, the system keeps the key to what the app stores on
  the device:** Android itself, or your keyring on Linux. A copy of the app's
  files can't be opened without it, once traces of the old key are gone from
  them, which can take a while; a copy made earlier can still be opened. It
  asks for nothing and starts by itself, from the second start after you sign
  in with a password. On a device that was signed in before, or was linked by
  QR code, turn it on in Settings › Devices with "Use it…". On Windows and on
  a Mac, nothing changes yet.
- **Your password stays another way in there.** If the system can't open the
  device one day, such as after the keyring was reset, your account password
  does. If you forgot that too, the screen says how to set a new one with
  your recovery key. Such a device can also have a password of its own, which
  works while your server can't be reached, and "Ask each time the app opens"
  for a password or a PIN. If you forget either, your account password opens
  the device, and nothing has to be erased.
- **Moose notices when your server hands out an older copy of your saved
  lists,** such as friends, blocked people and servers, or leaves one out. A
  device you already use puts the newer ones back and tells you once; this is
  normal after a server was restored from a backup. A new device checks them
  before it opens any community, and says what is missing. If a new device
  was given an older copy all the same, your other device tells you, and so
  does the new one. "Change keys" and "Move home" ask first when something
  would be lost. If no device has the newest copy any more, "Use what this
  device has" goes on with yours.
- **Check a server's website,** in the desktop app under File. It compares
  the code a server sends to browsers with the code that was released and
  signed, and names what differs. It says what the server sent to your
  computer at that moment, not what it sends to others. The server needs
  0.10 too.
- **On the website, Moose asks the browser to keep what it stores.** Settings
  › Devices says where the browser didn't agree and what helps. Safari
  deletes what a site stored after 7 days without a visit; adding Moose to
  the Home Screen or Dock prevents that.
- **Where names of channels, categories or roles can't be read on your
  device,** the list says so and what brings them back, instead of staying at
  "Loading…". If nothing does, whoever manages the community can give them
  new names from there.
- **Every app works with a private server** (see below for whoever runs
  one). Opening the server's link, an invite or a setup link lets you in, and
  the app keeps the link for next time. In the desktop and Android apps you
  can also paste it, share it to the app, or open it as a `moose://` link.
  When the owner makes a new link, apps opened since learn it by themselves
  before the old one ends. One that is shut out says what to do, keeps
  showing what it had, and goes on once it has the new link: paste it under
  "Add a server".
- **Settings › Devices › Open on another device** shows a private server's
  link, also as a code to scan. A new device needs it before you can sign in
  there. Invites to a private server contain its link, and the app says so
  where you copy them. If you open such an invite in a browser but your
  account is on another server, copy the whole link and paste it in your own
  app under "Add a server".
- **Friends on other servers reach someone on a private one.** Your app gives
  theirs the link, encrypted for them alone, and tells them when it changes.
  Someone on another server who wants to add you first needs the link, or you
  add them.
- Bots run at a private server with `moose-bot run --door <file>`.

### Changed

- **Your server no longer keeps who wrote each message in direct and group
  conversations.** It still sees the sender as a message arrives, to check
  that they may send, but the stored message, new backups and the copies on
  other updated servers don't say who it was. Messages already stored are
  cleared after the update, while the server runs. Whoever controls the
  server while you write can still see it, and so can a server older than
  0.10. In a channel with slow mode, and for apps older than 0.7, the sender
  is still kept.
- **Someone who left, was removed or was banned can't read names written
  after they went:** of channels, roles and categories, topics, nicknames,
  and the reason for their ban. Names from their time there stay readable to
  them. One of the apps online makes a new key for names within a few minutes
  after someone leaves, and the audit list shows who made each. A community
  without a text channel goes on under its first key. This needs 0.10 for
  everyone in the community.
- **To let people into a channel or category you must be able to see it
  yourself.** The owner and administrators see everything, as before, and
  hiding a channel from more people still works.
- What you sent in direct and group conversations counts against your share
  of a server's space for files for 30 to 60 days, or until you delete it, as
  stored files no longer say who sent them.
- If a conversation moved because its server seemed to be gone, but people
  could still write there, it now stays where it was. Texts written on the
  other server meanwhile are sent again without their files, reactions and
  edits: the newest 200 from each device.
- You join a community on another server only once your own server has saved
  the key you take part there under. If it can't, Moose tries again, says so
  and keeps the invite open.
- The device lock asks for a "PIN or password". A new password needs at least
  12 characters and mustn't be a common one. Those set before still work.
- The "Status" in your profile is now your status message. The old one shows
  until you first change your status.
- How long a server keeps messages is set for communities only; direct and
  group conversations have their own setting for disappearing messages.

### For whoever runs a server

- **Before you update:** nothing has to be set. The update makes a backup
  first, as each one does. That one is still of the old version, so it can be
  read and says who wrote in conversations, as older ones do until they are
  replaced.
- **To go back,** run `sudo moose rollback`: the version before runs again
  with your messages, files and settings as they are now, and
  `sudo moose update --newest` brings 0.10 back. While the older one runs,
  people who appear offline show as online, "Do not disturb" holds back
  nothing on devices whose app is closed, and the server keeps senders and
  deletes no disappearing messages. The next update puts that right. If
  private mode is on, the rollback asks for `--visible` first, since
  strangers would see the server.
- **Before an app goes back to 0.9.2** on a device whose key the system
  keeps, choose "Stop using it…" in its Settings › Devices. Otherwise 0.9.2
  can't open what is stored there; it deletes nothing, and 0.10 opens it
  again.
- **Backups can be encrypted.** `sudo moose backup-key` makes a key that only
  you keep, and encrypts the backups already there. An install or update at a
  terminal offers it. Nightly backups, updates and rollbacks don't need the
  key; putting a backup back does. **If you lose the key, nobody can open
  those backups:** save it somewhere other than the server, and read
  [Encrypted backups](docs/self-hosting.md#encrypted-backups) first. Copies
  you made elsewhere before stay readable. `sudo moose doctor` says whether
  backups are encrypted.
- **Private mode** hides that your server is there: `sudo moose private on`
  shows an empty page to anyone without its link. It is off unless you turn
  it on. Update first, let people open their apps for some days, then turn it
  on: it says how many devices would be shut out. Webhooks, bots and open
  invites need the new address. It doesn't hide the server's name, its
  address or that something runs there; read
  [Private mode](docs/self-hosting.md#private-mode) for that, and for what to
  do when the link gets out. Someone banned whose account is on another
  server can still be given a new link by others.
- **A full disk or an interrupted change leaves the settings whole.** An
  update or a change of settings stops with what there was, and
  `sudo moose start` goes on once there is room. Pressing Ctrl-C several
  times no longer stops the server halfway.
- `sudo moose restore` on a new machine says whether strangers will see the
  server.
- A server that leaves a network, or that a conversation's last member there
  has left, deletes its copies within about 70 minutes also while the servers
  hosting those conversations can't be reached.
- If the server's clock jumps ahead, or it was off for more than an hour, no
  disappearing message is deleted for the next hour, and the log says so.
- When a request to another server fails, the log names that server and the
  path, not the whole address.
- The server image also holds [age](https://age-encryption.org) 1.4.0
  (BSD-3-Clause), which encrypts backups. A release lists, signed, every file
  of the web app and the headers it is sent with.

### Apps from before 0.10

They go on working with an updated server, and beside newer apps. Until they
are updated:

- they show "…" for names of channels, roles and categories written after
  someone left, and no nickname where one was set since. Names they write can
  still be read by people who left, and the reason for a ban made with one by
  the person banned. Someone who joins with one through a link made by a newer
  app sees "…" for every name until the first message;
- they can read but not write where messages disappear, and are told to
  update. Once the setting is off, they can write again as soon as no
  disappearing message is left there. A message that disappears may stay on a
  device that got it while it ran an older app;
- they show no statuses, and no status message of people who changed theirs
  in 0.10;
- they can't get into a server in private mode.

## [0.9.2] - 2026-12-22

### Fixed

- **A voice is no longer heard in one ear only.** With a microphone on one
  input of an audio interface, such as a Focusrite Scarlett, someone calling
  from Firefox or a browser built on it was heard on that input's side
  alone. The microphone is now captured in mono. Who speaks needs the new
  version, not who listens.

## [0.9.1] - 2026-12-22

### Fixed

- **After a server was started over, an old account no longer stands in the
  way.** A browser or app that had been on the server before said "You're no
  longer in" the old community, and hid even the setup link of the new one.
  Now it says that the server was started over, and "Start fresh" deletes the
  old account from that device and goes on with the setup or invite link.
  Nothing is deleted before you press it, and "Look at the old one" still
  opens the old messages. A server put back from a backup, and someone
  removed from a community, are told as before. A device that last ran 0.9.0
  or older, and joined less than an hour before the server was started over,
  can't tell the two apart: there, only the setup link brings up the choice.
- An account its server lost can be made again also where the app shows that
  you're out of the community: the button was missing there.

## [0.9.0] - 2026-12-22

To update a server from 0.8.1, run `sudo moose update --newest --releases`
once. This one step still runs the new install script unchecked, as every
update did until now; docs/self-hosting.md, "Updating", says how to check it
by hand.

### Added

- **Owners are told when another server's key changed.** Servers know each
  other by a key each publishes under its own name. When a server yours
  deals with has another key than before, `sudo moose doctor` says so for
  14 days, and the server's log names it once a day with what to do.
- **A release holds all that a server is installed from:** the server image
  as a file and the install files, signed with the rest. `RELEASE` in it
  names the version, the day and each file's size, in a form other programs
  can read (docs/releases.md).
- **A signed Android app.** Releases have the Android app as an APK signed
  with one kept key, so each installs over the one before.
  **If you have a debug build, or one you built yourself, link a second
  device or have your password and recovery key at hand before you change
  to it:** Android makes you uninstall the old app first, and that deletes
  its data, your keys and the messages kept on the phone included
  ([android/README.md](android/README.md#install-and-update)).
- **The desktop app to download.** Releases have it for Windows and Linux.
  Windows warns that the maker is unknown, as the installer has no
  certificate; [docs/releases.md](docs/releases.md#checking-an-app-you-downloaded)
  says how to check it. For macOS, build it from source.
- **The desktop and Android apps say when a newer version is out**, once for
  each version, and open the page to get it from. The desktop app's menus keep
  an entry for it. They download nothing by themselves. To know, they ask
  GitHub once a day, the desktop app also at each start, and GitHub so sees
  your IP address and that you use Moose
  ([desktop/README.md](desktop/README.md#when-a-newer-version-is-out)).
- **A community's owner can hand it over to another member.** Open them in
  the member list, choose "Hand over…" and enter your recovery key, so that
  nobody who only got into your account can give the community away. It is
  theirs once they accept; until then you can take the offer back, and after
  that only they can give it back to you. You stay a member with the roles
  you have, and can leave, which an owner still can't. The audit log shows
  both steps. From then on, desktop and Android apps, bots and servers from
  before 0.9 can't follow that community until they are updated. They keep
  what they have, say that it has a new owner and that they need an update,
  may mark newer messages "sent with an invalid community state", and in
  time can't read or send there. A server can't go back to a version before
  0.9 with its data either once its community was handed over.
- **See where your account is signed in, and end a sign-in you don't
  know.** Settings › Devices says when each device was last used, and lists
  apart from them every sign-in that hasn't shown that it is one of your
  devices. "End" signs it out.
- **A new sign-in is told on your other devices** at once, and by a
  notification where those are on, until each has answered "It was me".
- **Your recovery key erases a lost device** that was on your account before
  the one you're using. Without it, such a device is only signed out, as
  before. Both the server and the app need this version.
- **Your recovery key gets you back in.** With no device, passkey or
  password left, "Use your recovery key" on the sign-in page signs you in
  and sets a new password. Older messages come from a device that has them,
  as on any new device.
- **Delete your account** under Settings › Account, with your recovery key.
  The app leaves your communities and groups, the server forgets the
  account, and your devices delete what they kept. What you sent stays with
  the people you sent it to.
- **For whoever runs a server:** `moose accounts` lists the accounts on it,
  and suspends, resumes or deletes one. A suspended account is signed out
  and taken out of calls on the server within seconds. A deleted one can't
  be made again with the same keys or name. After `moose rollback` to 0.8.1,
  suspended people can sign in, and deleted names can be used to sign up,
  until you update again.

### Changed

- **Conversations no longer wait for each other on the server.** A large
  change in one, such as adding hundreds of devices, held up messages in
  every other until it was stored. Now it holds up only its own
  conversation, or the community where it is in the community.
- **Installing takes two commands and no build:** download `install.sh` from
  the newest release and run it. The server comes with the release (about
  50 MB) and needs no registry. `ssh-keygen` must be there, from OpenSSH 8.1
  or later.
- **Running your own build has to be said each time,** with `MOOSE_IMAGE` and
  `MOOSE_SOURCE` (docs/self-hosting.md, "Building it yourself").
  `MOOSE_SOURCE` now only takes a folder. Without them a server that runs an
  image you built stops its update and says so.
- `MOOSE_RELEASE` names another place to take a release from, such as a
  folder on a machine that can't download.
- Whoever makes a release needs wine and the Android key too
  ([docs/releases.md](docs/releases.md#making-a-release-maintainers)).
- **A message that mentions someone tells the server who sent it.** In a
  community's channels the app sends plain texts without their sender, so a
  member could notify many people and not even the server could say who it
  was. A message that mentions a member, a role, @everyone or @here now goes
  with its sender, as one with files does; the server keeps that with the
  message. Texts that mention nobody go as before. With an app from before
  0.9 on an updated server, a text that mentions a member, or a role anyone
  may mention, still arrives and shows, but no longer notifies them while
  their app is closed, unless they asked for every message: update the apps
  too.

### Fixed

- **Other people's wrong passwords no longer keep you out at home.** Someone
  who guessed at your password from five or more networks together could
  hold up signing in with it for up to an hour at a time. Places you signed
  in from before now keep tries of their own: the last 10, each for 180
  days, counted from your first sign-in after the update. The server stores
  them as a keyed hash, not as addresses, though whoever has its database
  or a backup can work out the IPv4 ones. Signing in with the password from
  a new place can still be refused while someone guesses, and your home is
  one once your provider gives it another IPv4 address. A passkey still
  signs in there, and devices already signed in stay so.
- **A profile you just saved stays as you saved it.** For up to ten minutes
  the app could show it, and its form, as they were before.
- **The Android app opens again.** It closed at once whenever it was started.
- **An edit made offline shows at once, and isn't lost.** The message kept
  its old text until the server was back, and an edit the server then
  refused was gone, with only a notice. It now shows its new text, marked as
  waiting or being sent; if it is refused, its editor opens again with what
  was written and why, also after a restart, to save again or cancel. The
  same goes for one still waiting as its tab closes while another is open,
  or as your account gets new keys.
- **A deleted message's edits are deleted with it.** An edit still waiting
  to be sent went out although its message had been deleted meanwhile, here,
  in another tab, on another device or by a moderator, so others received
  its words and the server kept it, sealed. It is no longer sent, and one
  already on its way is deleted with the message; where the app can't be
  sure of that, it says that the server may keep a copy. If the message
  can't be deleted, you get the words of its edit back.
- **A device hears of every deletion made while it was closed** that it has
  the keys to read. After a restart it could miss some, and went on showing
  those messages. The first start of this version asks for all of them again,
  so those missed before go too; in a channel with ten thousand deletions
  that takes some seconds. In a channel whose earlier messages you can't
  read, each start asks for about a thousand of them again.

### Security

- **Servers install and update only signed releases.** `moose update` used to
  run whatever was in the repository, as root. Now nothing of a new version
  is used or run unless the release key signed it, and an older version than
  has run there is refused. A message says what was wrong and what to do,
  and the server runs on as it was.
- The desktop app runs on Electron 45.8.2, with the latest fixes to the
  Chromium inside it.

## [0.8.1] - 2026-12-21

First look under Settings › Devices, and remove any device you don't know:
every device still listed when the server is updated counts as one of your
oldest. Then update the server, and the apps soon after.

### Changed

- **Private channels stay open on the word of the owner or two moderators.**
  Apps warn after a day, and pause sending in private channels after a
  week, without a sign of the owner or of two other moderators. One
  moderator was enough before. A moderator's own app doesn't count its
  own sign: with the owner away for a week, each of only two moderators
  pauses in private channels. Where fewer than three moderators are
  active, the owner needs to open the app at least once a week.
- **A channel says when it waits for someone.** Where only someone else
  who is online can let your device into a channel, it says so instead of
  "Setting up encryption".

### Fixed

- **The build command in the guides makes a server image again.** It built
  a release's bare files instead, and that image couldn't start.
- **Calls work again in conversations hosted on another server** when your
  own server passes them on, which it does for most. Joining stayed on
  "Connecting…", and leaving and missed calls weren't told either.
- A call the server doesn't answer ends after 30 seconds and says so,
  instead of staying on "Connecting…".
- Copies on the servers in a network can be turned on and off again for a
  conversation your own server passes on.
- New friends get their conversation again after this device's storage was
  full for a moment. Until now none started until the app was reloaded.
- A conversation started while the app was still loading a lot opens a
  moment later. It could stay on "Setting up the conversation…".
- **Your messages open when your server takes connections but doesn't
  answer.** The app stayed on "Loading…" until the browser gave up. It now
  waits a moment, shows what this device keeps, and connects as soon as it
  knows that your account's keys are still the same.
- **What you wrote stays when it can't be handed over.** An edit, a bot's
  command or a report that failed at once was gone without a word. The app
  now says why and keeps the text to send again. A reaction or a pin that
  fails is said too.
- An error in one part of the app no longer makes everything else under
  way fail with "The app couldn't start".
- A setup link that was used, replaced or copied wrong is said as soon as
  it is opened, with what to do, instead of after the form is filled in.
- "Mark as verified" can't be pressed after a scanned code that didn't
  match.
- A device back on your account after it was signed out is listed once. It
  could also show as signed out, with "Erase it", until the app was
  opened again.
- On Android, notifications show while the app is open in the background.
- **The guides say what there is to download today, which is nothing yet:**
  no signed release, server image or app is published. They now show how to
  build the server and install and update it from that. What they and the
  installer still held for servers from before 0.8.0 is gone, and
  `moose restore` says in plain words that it can't read a backup from 0.7.0
  or earlier.
- **The server's parts run with fewer rights and a limit on memory.** The
  database can be reached only by the server, and each part starts with
  only the rights it needs. No part may take more than a fifth of the
  machine's memory (`MOOSE_MEMORY_MB`, set at the next update). PostgreSQL,
  Valkey, LiveKit and Caddy are now the exact images a version was tested
  with, so they change only with an update of Moose.
- **Deleted files no longer pile up in the nightly backups** until the
  server's disk is full. The oldest backups now lose their files, and keep
  the database, when files that members deleted take more than a quarter of
  `MOOSE_MEDIA_MAX_GB` or the disk is nearly full. The newest backup and
  the one `moose rollback` uses stay whole. `moose doctor` shows how much
  room it is, and `moose restore` says when a backup has no files any more.
- **On Android, an invite link in a message asks before it opens.** It used
  to leave the page you were on, and end a call, at once.
- **A link pasted into a message can't hold up the desktop app any more.**
  Some pages took it a long time to read for a preview, and windows and
  calls stood still meanwhile. Pages are now read quickly, apart from the
  rest of the app, and a preview that takes too long is left out.
- **The install test (`scripts/install-test.sh`) stops on a machine that
  has a Moose server,** before it changes anything. It used to delete that
  server's data when it cleaned up after itself.
- **Joining while everyone else is away takes seconds.** People who join
  when nobody who could let them in is online can read and write after a
  few seconds, also in large communities. A new device of someone who is
  already a member still waits up to a minute, and in a community of more
  than 64 devices until someone else is online.
- **A time-out holds until it ends,** whether or not the person stays.
  Someone timed out can't make invites, and a moderator who is timed out
  can't moderate meanwhile. The owner still can.
- **The rule against links reads the address a link really opens.**
- **A moderator's sign of activity counts only up to now,** in the warning
  about missing moderators and the pause that follows it.
- **An app no longer takes a server's honest refusal for hiding changes.**
  Where a server refused a change by its own rules or settings, the app
  could warn that the server may be hiding changes, and stop sending.
  Servers need this version too, for the apps that aren't updated yet.
- **A message is shown only from someone who was a member when it was
  sent.** What people who have left wrote while they were here stays.
- **A bot in JavaScript whose program can't start can be closed:**
  `close()` answers `null` then, where it never answered before.
- **A call goes on after its server is restored from a backup.** Some of
  the people in it could stay silent to the others for minutes.
- A server starts even when the stored history of one conversation can't be
  read. That conversation is answered as unavailable, the log names it, and
  `moosed status` says when entries are missing. Nothing of it is deleted.
- A copy of a conversation hosted on another server no longer loses entries
  after a failed write or a wrong answer from that server. A copy that lost
  some before is read again from there.
- A conversation that moved to a new server just before its old one went away
  for good is opened by the new server with what it copied. A copy that may
  be the only one left is kept for 90 days, not a week, and no longer stops
  its member from moving other conversations.
- A conversation that moved to a server isn't written there before that
  server has taken over from the old one, and a new message never gets the
  number of an earlier one while a conversation is moving in.
- A long conversation being loaded or copied no longer slows down the
  others on its server.
- A device removed from an account stops getting conversations through its
  home server at once, not only on its own connection.
- A device whose change to a conversation's encryption was refused lets the
  other devices go first, so messages wait less for a change that works.
- One conversation, call or server that fails no longer stops the server's
  regular clean-up of the others, its failover notices or its network copies,
  and the log says when a network server's conversations reach the 500 copies
  kept for one server.
- A server a conversation left while it was out of reach tells more reliably
  whether it was still reached meanwhile, before it lets the new one take over.
- **A direct message notifies you though another community did a moment
  before.** One notification held back those of every other place for 30
  seconds; now each place waits for its own only.

### Security

- **Moving your home asks first.** Before your account goes to another
  server, the app names it and says what the people who run it could then
  do. The new server's page names the address the account comes from, and
  takes nothing until you say you started the move there.
- **A device told to delete what it keeps leaves nothing.** Signing out
  cleared everything. Removing the device from another one that may have
  it erased (see below), or erasing it at its lock, left this browser's
  own settings, its subscription to notifications or the names they show.
  All three now leave nothing.
- **Another server's answer about notifications is read only as far as
  such an answer goes,** so a server someone runs can't use up this one's
  memory.
- **A notification that fails no longer writes the device's push address
  to the server's log.** The push service's host is still named.
- **Removing a device takes another device of yours, not only your
  password.** A device now shows its server that it holds its own key.
  Apps from before this can't remove a device, or tell your other devices
  that your account moved, until they are updated.
- **Only a device that was on your account before another can make that
  one delete its messages, or move your account.** A newer one signs it
  out, and the app says that it keeps its messages, which it still opens
  with remote wipe on. If you lost your oldest device, change your keys:
  that leaves it behind for good.
- **Someone who only knows your password can no longer push your devices
  off your account by signing in over and over.** A device that showed its
  server it holds its own key stays signed in, unless they add a device of
  their own: remove any you don't know under Settings › Devices.
- **Changing your password signs out everyone who got in with the old one,
  except on devices they added to your account.** Look under Settings ›
  Devices first and remove any you don't know; if you find one, change your
  keys too. Your own devices stay signed in once their app is updated; one
  that isn't asks you to sign in again.
- **One network that keeps guessing your password can no longer keep you
  from signing in with it.** It gets 20 wrong tries an hour on a name.
- **A connection with many IPv6 networks gets no more tries than a few of
  them would** at signing in, linking devices, unlocking with remote wipe,
  call tickets, notifications and anonymous messages.
- **Your device deletes its messages only on the word of a server your
  account lives on,** not of one that is merely said to be its next home.
- **Releases are signed with a new key,** the one in deploy/release-signers.
  No release was signed with the key listed there before: don't trust it.

## [0.8.0] - 2026-12-21

This release finishes the change of name: everything that still carried
the old name now says Moose, down to the keys, the protocol and the names
of what is stored. Nothing made by 0.7.0 or earlier carries over, and
0.8.0 doesn't talk to them. Install the server anew, make your account
again and install the new apps.

### Changed

- **Breaking: accounts, messages and devices from 0.7.0 and earlier don't
  carry over.** Make your account again on a server installed with 0.8.0,
  and link your other devices to it again. Everything the apps sign,
  derive keys from or seal is now bound to the name Moose, so what was made
  before can't be read or checked. Safety numbers and verification codes
  are new too: compare them again with the people you checked.
- **Breaking: 0.8.0 doesn't talk to 0.7.0 and earlier.** Servers, apps and
  bots of 0.8.0 only work with others of 0.8.0 or later. The addresses
  servers publish (`/.well-known/moose/…`), the headers servers sign their
  requests with (`Moose-Peer`, `Moose-Grant`), network invites
  (`moose-network:…`) and the header webhooks are signed with
  (`X-Moose-Signature`) all changed. A program that checks webhooks reads
  `X-Moose-Signature` now.
- **Breaking: the browser keeps nothing of 0.7.0.** The app opens empty in
  a browser that ran 0.7.0, and its settings (sounds, voice, appearance and
  the rest) start from their defaults. To free the space the old data takes,
  clear the site's data in the browser.
- **Breaking: the Android app is a new app,** `io.github.commvnist.moose`.
  It installs beside the old one and doesn't take its servers. Uninstall the
  old app.
- **Breaking: the desktop app is a new app,** called Moose everywhere, with
  its own data. On Windows, uninstall the old app by hand (and delete its
  folder in `%APPDATA%` if you like), then install Moose.
- **Breaking: links open the apps as `moose://` only.** A link with the old
  scheme no longer opens them; use its `https://` form.
- **Breaking: a server's settings are named `MOOSE_…`** (`MOOSE_DOMAIN`,
  `MOOSE_IMAGE`, `MOOSE_SOURCE`, `MOOSE_PULL` and the rest), and the web
  app's build settings `VITE_MOOSE_…`. Settings under the old prefix aren't
  read.
- **Breaking: a server lives in `/opt/moose`,** as the Compose project
  `moose`, with the volumes `moose_postgres`, `moose_media`,
  `moose_caddy_data` and `moose_caddy_config`, and a database and role
  named `moose`. The server program is `moosed` and its image
  `ghcr.io/commvnist/moose`.
- **Breaking: the bot program is `moose-bot`,** with its keys in
  `./moose-bot`, and the JavaScript package `@moose/bot`. Set your bot up
  again with `moose-bot init`, and add it again by its new card.
- **Releases are signed under the name Moose:** `SHA256SUMS` with the
  namespace `moose-release` and the principal `releases@moose`, and
  `scripts/release.sh` looks for its key in `~/.ssh/moose-release`.

### Fixed

- **Opening the app is quicker again,** by one round trip to your server:
  it asked two things one after the other before connecting, and now asks
  them together.

### Removed

- **Links with the old scheme**, and the step that moved the desktop app's
  login entry on Windows from the name it had up to 0.6.0.

### Upgrade and operation notes

- **There is no update from 0.7.0.** `sudo moose update` on a 0.7.0 server
  keeps its own script, finds that 0.8.0 can't run with its settings, and
  stops before changing anything: 0.7.0 runs on. To move a server to 0.8.0:
  1. Make a backup and copy it off the machine: `sudo moose backup`, then
     copy the server's folder in `/opt`, with its `backups` folder,
     elsewhere. It is your way back: put the folder back where it was
     and run, as root, the `install.sh` it holds with `restore latest`,
     with its source setting (0.7.0's hosting guide, "Pinning a
     release") naming that same folder. The `curl` command in 0.7.0's
     guide fetches the newest script, which can't put a 0.7.0 backup
     back.
  2. Take the old server down: stop its nightly backup
     (`moose-backup.timer`, or `/etc/cron.d/moose-backup`), run
     `docker compose down --volumes --remove-orphans` in its folder, remove
     its images (the server's, and those its backups and updates kept) and
     `/usr/local/bin/moose`, then delete its folder. This deletes the
     server's data on the machine: only the copy from step 1 keeps it.
  3. Install 0.8.0 as on a new machine ("Install a server" in the README).
     Caddy asks for a new HTTPS certificate.
  4. Claim the server with the link the installer prints, and tell your
     members to make their accounts again.
- **A backup made by 0.7.0 can't be put back on 0.8.0.**
- **If a crontab line copies backups elsewhere,** point it at
  `/opt/moose/backups`.

## [0.7.0] - 2026-12-21

### Security

- **It is much harder for one person or server to use up what a server
  has for everyone.** There are limits now on space for files, requests,
  sign-ups, notifications and copies from other servers. In normal use you
  won't meet them. If you do, this is what happens:
  - **Files in direct and group conversations.** Nobody takes more than a
    share of the space there, and the share gets smaller as the space
    fills up. Past it the app says "You've used your share of this
    server's space for files. Delete some files you sent on it, or ask its
    owner for more room." Part of the space is kept for the community's
    channels, so a file refused in a conversation with "This server is out
    of space for files. Ask its owner for more room." may still be taken
    in a channel. Messages go on in both cases.
  - **Many files at once.** You can start 1 GB of uploads an hour, as
    before, and less when the space is nearly full. The app says when to
    try again.
  - **Uploads on a slow connection** may take as long as they need while
    they keep moving. Any other request has a minute to arrive, and longer
    if it is large. Then the app says "This took too long to arrive. Check
    the connection and try again."
  - **A very busy network.** One network may have 2,000 requests under way
    on a server. Past that nobody new is turned away. The slowest request
    ends instead, with "The server is busy. Try again in a
    moment.", and can be tried again at once.
  - **Making an account without an invite,** where a server allows it,
    works three times an hour from one home network. After that the app
    says when to try again. An invite always works.
  - **Moving a conversation to another server** can take longer while that
    server copies others. It is refused if its files don't fit there, and
    nothing is lost: it stays where it was.
  - **Large changes to a conversation on another server,** such as adding
    many people at once, go through your own server. Where too many arrive
    together there, one may be refused and can be sent again in a moment.
  - **Joining a call on another server** can be refused for a moment with
    "Too many people are joining calls at once. Try again in a moment."
  - **Joining a call that is held on another server** asks that server
    about you only once your app has shown who you are. Each person may
    have ten new servers asked, then one more a minute.
- **An account stays signed in on at most 50 devices and browsers.** Past
  that, the one unused longest is signed out, first among those that
  aren't in your list of devices.
- **Nobody can shut a member out of a channel for good.** A member with a
  changed app could do so, and only leaving and joining again helped. The
  app now finds its own way back in within seconds, in channels that at
  most 64 devices read and where its owner may write.
- **Someone without an account on a server can no longer use up another
  member's allowance for copies there.** The app also gets a file from the
  conversation it belongs to now, even when another one lists the same
  file.
- **Moving your account to another server takes a device that is signed in
  to it.** If your app hears of a move that your server has no word of from
  such a device, it asks "Did you move your account?" and changes nothing
  until you answer. If it wasn't you, it keeps your account and its devices
  as they were and offers to change your keys. After a move made with version
  0.6, your other devices ask too.
- **A device deletes what it kept only when you remove it with "Remove".**
  Removed that way on another device, it deletes everything once it
  reaches your server. Anything else that takes it off your account only
  signs it out: it keeps its messages and asks "Did you remove this device
  from your account?". Settings lists a device that one of your devices
  signed out this way as "Signed out. It may still hold messages." with
  "Erase it", which asks first.
  - **Removing a device with version 0.6 of the app no longer wipes a
    device on this version: it signs it out instead.** It keeps what it
    has and asks, and whoever holds it answers. Erase it from a device on
    this version. A device locked with a PIN and remote wipe still shuts:
    the removal drops its share on your server. Reloading a page left
    open on version 0.6 gets this version.
  - The same holds for a removal made before your server was updated, and
    with version 0.6 on your server a removed device asks instead of
    deleting. A device that still runs version 0.6 deletes what it kept
    as before.
- **New keys delete what your other devices kept only when you changed them
  while signed in.** If a device hears of new keys that your server has no
  word of, it keeps everything and asks "Did you change your account's
  keys?".
- **If your account was moved without you,** "Your account moved" now has
  "I didn't move it", which brings it back, with its name and every device
  signed in to it. A device whose sign-in had ended is signed out, keeps its
  messages, and asks: answering "I didn't remove it" there brings it back.
- **Accounts are better protected when someone signs up with an invite.**

### Added

- **A new name and mark: Moose,** with the animal's head and antlers as
  its icon. The app, its windows and its notifications carry them. You
  don't have to do anything: your account, messages, settings, address and
  links are as they were, and links that begin with `comvoip://` still open
  the apps, beside new ones with `moose://`. Someone who runs a server has
  nothing to change either.
- **Sharper icons when small.** The smallest sizes, in browser tabs and
  Windows' tray, have drawings of their own.
- **Appearance.** Settings › Appearance chooses light, dark or what your
  device uses, and the size of text. The size your browser is set to counts
  too.
- **A missed call leaves a line in its conversation** and counts as
  unread, with a button to call back. People on 0.6.0 see it as a message
  that says "Missed call". It is encrypted like any message. The server
  isn't told what it is, though it can guess from its timing, since it
  sees who joins and leaves a call.
- **The caller is told when a call is declined or not answered.** A direct
  call ends by itself about a minute after it started, if nobody answers.
- **The microphone, speaker, camera and shared screen's quality can be
  changed from the call's own controls.** A new quality applies to the
  screen already being shared.
- **A picture in a call can be made large, hidden, or fill the window.**
- **Pictures open over the window,** with arrows to the ones before and
  after, pinch or wheel to come closer, copy and save. Sound and video play
  in place, and nothing of them is fetched before you press play.
- **A whole emoji picker,** with search, the ones you last used and skin
  tones.
- **A message that couldn't be sent stays where it is,** with all its words,
  "Try again" and "Remove", and so does a forum post. Both, and what still
  waits for a connection, are there after a restart too. "Try again" says
  why when the message can't go.
- **Files to send show what they are,** and can be dropped anywhere on the
  conversation. Of more than 10 the first 10 are kept.
- **Search, pins and quoted messages go to the message,** however far back
  this device keeps it. Pinned messages it keeps can be read offline, and
  each is unpinned from the list of them.
- **`moose set` lists a server's settings, says what each does, and
  changes one.** A value that can't work is refused before anything changes.
- **`moose uninstall`** stops a server and keeps its data.
  `--delete-data` deletes it too, once you type the server's name.
- **Backups each night, and whenever you type `moose backup`.** They hold
  everything the server needs, members' files included, and are read back
  once written. The [hosting guide](docs/self-hosting.md#backups) has the
  line that copies them to another machine.
- **`moose restore` puts a backup back** on the same machine, or sets the
  server up again from it on a new one. It says what would be lost before it
  asks, backs up what there is first, and goes back by itself if the server
  doesn't start.
- **`moose logs` shows what the server wrote,** or its calls, database or
  HTTPS part, and `moose start` starts what stopped.
- **The server logs trouble before members meet it:** a disk 80% and 90%
  full, and calls that don't work, once when it starts and once when it ends.
  `/healthz` still says only whether the server can serve.
- **`moose doctor` says how your server is doing,** one line for each part:
  its name and certificate, database, calls, disk, memory, clock, backups and
  settings, with what to do where one needs it. It says so when every backup
  is on the server's own disk, and gives the line that copies them elsewhere.
  It prints no secrets and no members' addresses, so you can show it to
  someone who helps.
- **`moose`, a command for whoever runs a server:** `sudo moose update`,
  `rollback`, `set` and `uninstall`. It runs the script in `/opt/comvoip`,
  whose own commands (`install.sh --update`) work as before. Where another
  program is called `moose`, that one is left alone, and yours is
  `sudo /opt/comvoip/moose`.
- **You can delete your own messages**, in channels, threads, forums, direct
  messages and groups. "Delete for everyone" takes the message, its edits
  and its files off the server, and off everyone's devices once they
  connect. What someone read, copied or saved before stays theirs. Apps
  from before this release show "This message was deleted." in its place.
  Offline, the deletion waits and goes out when you are back. A reported
  message stays with the moderators until they close the report. Where
  deleting would tell the server that you wrote a message it doesn't know
  the sender of, the app asks first.
- **"Remove from this device"** takes any message out of view on one device
  alone. Nobody else is told.
- **Block someone,** from their card, a message, a friend request or your
  friends list. What they write, their reactions and their profile are
  hidden, their calls don't ring and you don't hear them in shared ones.
  They aren't told. Your other devices take it up when their app is next
  open. While the app is closed, a notification can still come from what
  they write or mention you in, in places you share; it doesn't name them.
  The list is under Settings › Blocked, which also says what blocking can't
  do.
- **Mute a channel, conversation or community,** for 1 hour, 8 hours or
  until you unmute it, and choose what a channel or group notifies you of.
  Right-click it, press and hold it, press Shift F10 on it, or use the bell
  at the top. It holds on all your devices, as the level of each community
  under Settings › Notifications now does; one whose app is closed takes it
  up when it is next opened. While the app is closed, a channel notifies as
  its community does, and until a timed mute ends what arrives is listed
  without a sound.
- **Answers in your threads notify you:** those you started or wrote in.
  The bell in a thread turns it on or off there.
- **Write to a fellow member from their card:** "Message" for a friend, else
  "Add friend". Their picture and name beside a message open the card.
- **It opens where you left it:** the same channel or conversation, which
  your device keeps sealed. The browser's back and forward move between the
  places you were in; on a phone, back leads from a channel to the list.
- **Search says how far it looked:** back to the oldest message this device
  keeps, and that another of your devices may have older ones. "Look in all
  your places" searches every community and conversation at once, and more
  than 50 matches can be shown.
- **Sign out of this device,** under Settings › Account or Devices. It says
  what is deleted here and what stays, offers to save a recovery key only
  this device has, and takes the device off your account's list.
- **Change your password,** under Settings › Account, with the one you have
  now. Your other devices stay signed in, and each one still signed in is
  told when it was changed and what the device that did it calls itself, by
  a notification and in the app, until you answer there. If it wasn't you,
  change your keys from that notice, which needs your recovery key; without
  it, remove every device you don't know under Settings › Devices. It needs
  a home server of this version, and a device on an older one isn't told.
- **Remove or ban someone with what they leave behind.** One dialog cancels
  their invite links, deletes their webhooks and their messages of the last
  hour, day or week, and says what each does. When the connection is lost
  halfway it says what isn't done yet, and trying again does the rest.
  Bans and the audit log have "Clean up…" for what someone banned or
  removed left, later on.
- **Invite links have a list** under Community settings › Invites: who made
  each, who came by it, and "Cancel link". One made by an older version is
  marked: its code can be read by members once someone joined by it, so a
  banned person could come back with it under a new account. Cancel it and
  make a new one.
- **The audit log says who did what to whom, and why,** and can be narrowed
  to a person or a kind of change. People show under the name they have now.
- **A private channel is a switch,** with the roles and members let in below
  it. Roles can be put in order, and "View as this role" shows what one
  sees.

### Changed

- **What you read stays where it is,** whatever arrives, loads or changes
  size around it, and a message you press stays under the pointer until you
  let go. Long conversations scroll smoothly, and the scroll bar stands for
  all of the conversation.
- **Your message shows as you press Enter,** as before, and now with a clock
  if it takes more than a second to reach the server.
- **The messages are one stop of the Tab key.** The arrows go from one to
  the next, Enter goes into one, Escape back to the field. Messages are
  edited in place.
- **A name typed after "@" mentions its person** where only one goes by it.
- **What you were writing is there after a restart or a crash,** with the
  message it answers. It is kept encrypted with your messages on this
  device, and erased when you send it, empty it or sign out.
- **A file chosen just before you press Enter goes with the message.** It
  could be left out.
- **Conversations stand in the order of their last message.**
- **On a phone, what you can do with a message opens below it,** and no
  longer over the words above. "Jump to present" covers no words either.
- **Your devices keep up with each other.** A friend added, a server joined,
  someone blocked or a device removed on one device shows on the others at
  once, not when they are next opened. It needs a server of this version.
- **Notifications on a locked phone name no place** where this device has an
  app lock and "Show message text" is off.
- **An account's first device goes by its real name,** such as "Chrome on
  Windows", where it was called "Browser". Like your other devices' names,
  it is part of your public identity, which anyone who knows your address
  can read. Accounts made before keep that name.
- **Names show at once.** Who joins by a link made from now on sees what the
  channels are called straight away, and a new group shows its own name
  before anyone writes in it. The servers still can't read either.
- **Settings keep still.** Your own settings, a community's and a channel's
  open in one window that stays the same size, with its sections in a list
  at the left. On a phone they fill the screen: the list first, then a
  section. What you typed stays while you look at another section, and
  closing with something unsaved asks first.
- **Everything about your account is in Settings.** Your devices, linking
  one, changing keys, moving home and where direct messages are kept moved
  there from the Friends page, which now holds friends only. On a phone,
  your picture at the top opens Settings from everywhere.
- **Community settings open for every member.** Leaving the community is
  there, and no longer beside its name.
- **What is left to set up waits in one small card** at the foot of the
  list, instead of strips over the conversation: saving the recovery key
  and, for who set the server up, a test call. "Later" puts it off for a
  week. The key is under Settings › Account until you've saved it.
- **The bar over a conversation keeps its place** when the connection is
  lost: that is said under it.
- **Home and each server show one mark:** a count, or a dot where there is
  nothing to count.
- **Questions before something is lost say what follows,** in the app's own
  window, with "Cancel" chosen. "Kick" is now "Remove".
- **Permissions are explained,** each in a line, and named in plain words:
  "Manage Server" is now "Manage community", and "Connect" is "Join calls".
- **Lists in settings begin with what is in them.** "New role…", "New
  webhook…", "New rule…", "Add bot…" and "Add emoji…" at the end open the
  form.
- **A role's colour stands before its name,** in the member list's
  headings and wherever roles are listed, and no longer as a dot beside
  people, where it looked like a sign that they are online.
- **One card for signing in, invites, a locked device and errors,** the
  same in the browser and on the apps' first page.
- **Messages show the hour alone** under a day's divider. The full date is
  in the tooltip.
- **Forms end alike:** "Cancel", then the main button, as wide as each
  other.
- **Easier to hit and to see.** On a touch screen every button can be hit
  on 44 pixels. Fields have a stronger outline, and high contrast modes
  show what is chosen.
- **Calls have a new layout.** A shared screen is large with everyone else
  in a strip, and the conversation stays in view under it. Without a shared
  screen everyone has the same size, and each person is shown once, also
  with their camera off.
- **A call shows its state as soon as it is started or joined**, says in
  plain words how it ended, and offers to call or join again.
- **A call that dropped and came back says that your camera or shared screen
  is off**, and turns it on again with one press.
- **Large calls are lighter.** Only the person who starts or stops speaking
  is drawn again, and cameras are received no larger than they are shown.
- **A failed update goes back by itself.** If the new version doesn't start,
  or HTTPS stops working, the version that ran before is started again and
  you're told why. A change cut off half way, by a power cut say, is taken
  back by the next command.
- **After a rollback, updates stay on that version and say so,** until
  `moose update --newest`. A rollback keeps the database as it is now.
- **A server's name can't change once it is set up.** It used to start under
  a new name, with every account and invite link broken. Now it says so.
- **Settings take `yes`, `no`, `on` and `off`** as well as `true` and
  `false`, and a misspelt setting in `.env` is pointed out.
- **The installer needs root from the start,** names the program that holds
  a port it needs, tells the usual DNS mistakes apart, and refuses a second
  server on the same machine.
- **Backups are kept by day and week:** all of the last 24 hours, the newest
  of each of the last 7 days and 4 weeks, and the newest of an earlier
  version. It used to be the last three.
- **A server whose database is gone doesn't start empty any more.** It says
  so, and which backup to put back.
- **While a server starts, a browser shows "Back in a moment"** and opens the
  app by itself, instead of an empty page.
- **Logs are easier to read:** no colour codes, times you can read in
  Caddy's lines too, and a few lines when the database goes away, where there
  were several each second for as long as it was gone.
- **The [hosting guide](docs/self-hosting.md) goes by task now,** with what
  you need before you start, what to do when something is wrong, and a table
  of every setting. What concerns other servers is on
  [its own page](https://github.com/commvnist/Moose/blob/v0.18.0/docs/other-servers.md).
- **Updates say what they did:** "Updated: 0.6.2 → 0.7.0", or "Already on
  0.7.0. Nothing changed." The server keeps running while the new version is
  downloaded and your settings are checked with it.
- **People notice less of an update.** Caddy gets its new file first and then
  holds requests for the moment the server is away, instead of failing them.
- **People who left or were removed keep their names** on the messages they
  wrote, marked "no longer here", also for those who join later. They were
  shown as "Someone".
- **Permissions say what they let someone do.** Those that do nothing yet
  aren't offered.
- **A ban stops what the person made.** While they are banned, nobody joins
  by their invite links and their webhooks take no posts.
- **A moderator doesn't get the report of their own message,** and reports
  stay listed once closed, with who closed them.
- **Names that look like another member's show their address,** also when
  they imitate it with letters of another alphabet.
- **Your recovery key opens what your server keeps for you.** The app stores
  what it needs for that at your server, sealed so that only the key opens
  it, at each start. "Check…" beside "Recovery key" in Settings tries the key
  you saved. Getting back in with the recovery key alone comes in a later
  version. Open this version once on a device that is signed in, so that it
  will work for you.
- **A recovery key you haven't saved stays for 30 days,** not 7, and the
  banner says until when. Until you say you saved it, anyone using that
  device can see it.
- **If someone may have seen your recovery key, change your keys too,** after
  making a new one: the old one opens older copies of what your server keeps.
- **A message sent before 0.7, or from a 0.6 app, can now be deleted by its
  sender only from the device that sent it,** and not after changing keys.
  Moderators can still remove it.

### Fixed

- A tab left open across a new release can still start a call and open
  the emoji picker: the app keeps the release before's files until the
  release after next. Where one still can't be fetched, the tab offers
  "A new version is ready" and its Reload button.
- A Copy button says "Copied" only when the browser took the text. When
  the browser doesn't allow copying, the button stays as it was and the
  app says to select the link, address or key and copy it by hand.
- Adding a bot or a webhook on a server that doesn't take them keeps the
  form open with what was typed in it, and says how the server's owner
  turns them on: `sudo moose set COMVOIP_BOTS=yes`.
- The call test's advice and the server's setup notes name `sudo moose`
  commands instead of Docker and the .env file.
- A quiet connection no longer drops and reconnects every two minutes.
- A connection that drops and comes back within three seconds no longer
  flashes "You're offline" or "Connecting…". One lost for longer is
  shown after those three seconds, and one not yet made is shown at once,
  as before.
- Moving a conversation says when the server it is moving to can't be
  reached or doesn't answer, and that the app keeps trying. Before, it
  showed only "Moving…" for up to two minutes, then said it didn't move.
- A message sent right after choosing a file could go without the file;
  it now waits for it, and never leaves without a file chosen for it. One
  whose file failed or was removed just before it went is kept as not
  sent, with its words, and says the file is gone.
- Search finds your own messages that are still being sent, or weren't
  sent, marked so. Sent quickly one after another, the newest of them
  could be missing from search for a moment.
- The desktop app opened at login on Linux goes on doing so after an update
  that moves the program, once the new version has been opened.
- A new version of the server reaches open apps at once. It could wait up
  to five minutes, with a reload still showing the old one, when a page
  had been asked for over a connection that had died. Going to this
  version can still take that long, as the one before it decides.
- The app loads itself again as it should when a dialog closes in the same
  moment.
- A dialog no longer leaves the app stuck when its window is narrowed or a
  phone is turned.
- Search, the quick switcher and the dialogs that create something start in
  their first field.
- A panel of emoji, or of a person in a call, no longer opens past the
  window's edge.
- A call left within its first minute no longer rings the person who left.
- An incoming call no longer covers the message box and its "Send" button.
- "Mute" and "Deafen" work at any moment of a call, also while it connects
  or reconnects, and stay on once it is connected.
- If strong noise suppression fails during a call, others still hear you,
  without it, and the app says so.
- A call says "Connected" only once people can hear each other.
- People no longer stay shown in a call after the call server crashed. They
  go once their app has been closed for a few minutes.
- **Everyone in a large community is notified.** In a community of
  thousands, a message for everyone reached only some of those whose app
  was closed.
- **A new conversation or community notifies you from the start.** One you
  began, joined or were added to while the app was open sent nothing to the
  closed app until the app had been opened once more. The same held for a
  conversation or community that had moved to another server, and for a
  device you had just signed in on.
- **A copy of a conversation no longer waits for another server that is
  slow.** Copies from servers that answer go on meanwhile.
- **A conversation that moves while a server is copying it is followed
  there.** The copy stayed with the old server for up to an hour, or for
  good if that server was gone, and showed the conversation as it was when
  it moved.
- **When a server can't do something, the app says what to do next.** In a
  few places it showed only a number, such as "The server answered 429",
  and waits were given in seconds even where they took hours.
- **An app that lost its place in a channel gets back in by itself** after
  about a minute, even with nobody else online: after its data was lost,
  say, or a long time away. The limits are the same.
- **An app whose messages the server can't take for now asks less and
  less often.** It tried hundreds of times a minute, on the app's battery
  and the server's time. It goes on as soon as something changes.
- **An open app rests while it has no connection,** and in a call nobody
  else has joined yet. It could keep the processor busy all the time.
- **What was said while an app was out of a channel is read once it is
  back,** replies in threads too, where its owner may read older messages.
  Someone who has them must be online; until then the app says once that
  they can't be read and asks again now and then, however long it stays
  open. A member who takes such requests on without giving the keys can
  delay a message, by an hour or so while the app stays open, but can't
  keep it from someone for good.
- **A message sent while an app sets up a channel's encryption again is
  shown as soon as it can be opened.** Now and then, mostly when two apps
  did so at once, one of them said that it couldn't be opened and showed it
  only after a reload. Earlier versions did this too.
- The installer no longer swallows the rest of a script that runs it.
- An `.env` in use no longer loses to settings left in the shell.
- Two server processes that start for the first time at the same moment
  both start. Before, one could stop with "deadlock detected" and had to be
  started again; the same could happen to `claim-link` run during the first
  start.
- **A bot no longer skips messages sent while it was stopped.** If it was
  stopped again, or lost its connection, just after it started, it could
  hand on a new message and then never the ones it had missed. With
  `--forward`, a message whose POST was under way when the bot stopped was
  also lost, and without it one that the program reading the bot's output
  hadn't taken yet. Such messages now come again at the next start. (For
  callers of the Rust crate, `run` now gives each `Incoming` in a `Handing`:
  say `done()` once you've dealt with it.)
- **New messages no longer stay unseen after a backup is put back.** The
  server gave them numbers that people's apps had already seen. It also
  handed out one-time keys that were used since the backup. Both are set
  right by `moose restore`, and by the server itself when you put the
  database back by hand. It can't tell then whether anything is missing, so
  `moose doctor` asks, and `moose restored yes` or `no` answers.
- **Apps get over a server that was put back to an older backup.** They
  give it the changes it lost and set the encryption of channels and calls
  up again; before, channels stayed silent.
- **A conversation copied to another server no longer loses files** when
  the copy is interrupted or the server is short of room. Missing files are
  fetched later, and a conversation doesn't move to a copy that still lacks
  some.
- **A conversation moved off a server that was just down is open again
  within seconds.** It could stay closed for up to five minutes, the longer
  the server had been away.
- **Moving a conversation to another server says how it goes.** The app
  shows "Moving", then that it is done or what stopped it, with "Try
  again", also when you have gone on to something else meanwhile. A move
  could also fail after two minutes because the app had closed its
  connection to the new server; it now keeps it.
- **A conversation returns to its server after an outage.** Now and then
  one read from a copy meanwhile stayed with the copy, where nothing can be
  sent, until the app was opened anew.
- A message the app refused (a rule, slow mode, a pause) said "Sending"
  for ever. It says "Not sent" and keeps its words.
- Messages that arrived just before the app was closed, or while the device
  couldn't store them, could be missing on it while their server was out of
  reach, and for good once it was gone. They are there when the app opens
  again, and it says so when storing keeps failing.
- Setting a PIN or passkey lock for the first time could lose drafts and
  messages not sent yet, when something was written in the same moment. With
  the app open in another tab that was just starting, it could also delete
  the messages kept on the device. Neither happens now. Drafts or unsent
  messages that can't be opened are kept rather than written over, and the
  app says so once.
- Setting a PIN or passkey lock no longer ends in an error on a device that
  was removed from an account with a lock and then signed in again.
- Home now shows warnings about your account too. Until now only a
  community did.
- A friend's answer or an invitation to a conversation could be lost when the
  app was closed the moment it came.
- When the app can't store messages because it is still open somewhere on
  the device with another account's, it now keeps those that arrive, and
  deletions of them, until it is opened again. Before, all but the newest 50
  of each channel were missing on the device after that.
- Two messages with the same words are told apart while they are sent.
- **Messages are sent sooner.** The app asked the server a question and
  saved everything it holds before each one. It now sends at once, and
  saves the message first and the rest shortly after. If the app closes
  in between, the message still goes out, once.
- **Many people can join at the same moment.** When several opened one
  invite link together, some were told to try again, and the others
  waited up to half a minute before they could write. Everyone getting in
  costs more traffic: sixteen at once send the server about 2.4 MB in
  all, where it was 0.9 MB with most of them refused.
- **A class or an office can join behind one internet address.** Only
  eight people new to a server could be connected from one address at a
  time, even after they had joined, and the ninth was refused. Now a place
  is free again once someone has joined, and people whose account on the
  server came with an invite don't take one. Where many join at once, the app says so and tries
  again for up to three minutes.
- **Sending no longer gets slower each time the app is opened.** Every
  opening added keys to what a device saves with each message, and none
  were ever removed. Devices that piled them up clear them when next
  opened.
- With the app open in two tabs, a message waiting for a connection could be
  lost when the other tab saved. It stays, and trying it again from either
  tab never sends it twice, also where it had arrived after all.
- Accents stacked over a letter no longer draw over other messages.
- A file's or a person's name can't turn the writing direction to pass for
  another name.
- **You can sign in again on a device that was signed out,** with "Sign in
  again…" where the app says so. There was no way to before, short of
  erasing the device's data.
- **An account lost by putting a server back isn't lost for good.** If it was
  made after the backup, the app offers "Make it again…" on a device that has
  it: the same account, with its friends, servers and conversations, and its
  name unless someone took that meanwhile. Then the app shows the new one.
- **A locked device that can't be opened no longer tells you to erase it.** It
  may hold the only copy of your account. The app first asks your server
  whether it has the account, and offers erasing only then.
- **A new recovery key keeps its power over every community.** Once you
  replaced your recovery key, "Change keys" stopped with "That isn't your
  recovery key." if you had joined a community on another server before. It
  now works, and locks a lost device out there too. If you replaced the key
  with 0.6.2 or older, the change goes through everywhere else, and Settings
  names the communities to leave and join again.

### Upgrade and operation notes

- **Updating from 0.6: run the update twice.** The second run installs the
  moose command and nightly backups. The first update, made by 0.6's
  script, can't go back by itself.
- **Look at the server's log after updating.** If direct and group
  conversations already hold more than their part, their files are still
  taken for 30 days, and the log says each day how many are left. Raise
  the number before then, or they are refused new files. The log also says
  when four fifths of the space are used, and when someone met their
  share.
- **Limits on requests.** Each server process works on 5,000 requests at
  once, and 2,000 from one network (an IPv4 address or IPv6 /56). The log
  says when requests start being ended. These numbers can't be set.
  Changes over 1 MiB that members send through their own servers share
  64.5 MiB of memory. At most 20 people from one server, and 200 in all,
  wait to join a call that way. `docs/design/0013-limits.md` lists every
  limit, what it holds back and what happens when it is full.
- **Limits on open sign-ups,** with `COMVOIP_OPEN_SIGNUP` on: 3 an hour
  from one network, and 500 at once and 250 an hour in all. If the log
  says that more are asked to wait and you don't expect so many, turn it
  off. Invites work either way.
- **Less is kept about people who left.** What the server holds to check
  the sign-in of someone without an account, whom no conversation here
  lists, is deleted 90 days after they last signed in.
- `deploy/Caddyfile` changed. The installer's `--update` puts it in place.
  If you run Compose by hand, take the new file too and start Caddy anew:
  `docker compose up -d --force-recreate caddy`. It only lets apps connect
  to LiveKit. If a program of yours used LiveKit's API through your
  domain, it now gets 405: let it reach LiveKit inside the deployment.
- These limits need no migration and no new setting.
- **After putting a backup back, wait a minute before you change members,
  channels or roles.** People's apps first give the server the changes it
  lost; one made too early can keep them from coming back. `moose restore`
  and the [hosting guide](docs/self-hosting.md#putting-a-backup-back) say
  what to look at.
- **Files are shared out by parts now.** Of `COMVOIP_MEDIA_MAX_GB`, a
  quarter is kept for your community's channels, and a quarter of the rest
  for your members' conversations. If your people mostly write each other
  directly, raise the number: `sudo moose set COMVOIP_MEDIA_MAX_GB=50`, say.
- "Day to day" and "Limits per network" in the
  [hosting guide](docs/self-hosting.md#day-to-day) say more.
- **This release adds migrations 0190 to 0193.** They add columns and two
  indexes to `messages` and a table of messages deleted in the last 90 days
  (a hash, number and time each, not who sent them), so 0.6.0 runs on the
  updated database. After going back to it, a message deleted while reported
  is served again until its report closes.
- **Sending waits while 0190 runs**, about 10 seconds for every 5 million
  stored messages. The index 0192 builds doesn't hold sending up.
- **The server asks its database a little more** per sign-in and per
  message, for expiry, key packages and repeat checks.

## [0.6.2] - 2026-12-20

This release only changes the server and how Caddy passes requests to it.
Please install it soon: it closes a security problem that concerns every
server with accounts. The apps stay as they are.

### Security

- **Accounts are better protected when someone moves to a server or signs
  in.** What was wrong will be described here once servers have had time
  to update. One thing you may notice: if you move back to a server that
  still has an account of yours from before you changed your keys, you may
  get a second one beside it, under another name. "Change keys" and signing
  in work as before.

### Fixed

- **A server no longer stops answering for ten seconds after one failed
  request.** Apps showed no connection, and messages, files and calls
  waited, although the server was running. Caddy passed the server over
  after a single failure, and most servers have only the one to ask.

### Upgrade notes

- `deploy/Caddyfile` changed. The installer's `--update` puts it in place.
  If you run Compose by hand, take the new file too and start Caddy anew:
  `docker compose up -d --force-recreate caddy`.
- There is no migration and no new setting. Going back to 0.6.1 works on
  the same database, and brings both problems back.

## [0.6.1] - 2026-12-20

This release only changes the server and how it is set up. Please install
it soon if people you don't know well can join your communities, or if
your members have conversations with people on other servers. The apps stay
as they are.

### Security

- **Another server can no longer delete a conversation's files.** A member
  of a direct or group conversation who ran a server of their own could
  have the server that hosts it delete its files for good. A server now
  hands files to a copy only when the conversation really moved to the
  server it is copied from. A conversation that moves no longer loses a
  file because a copy of another one on the new server listed the same file
  first. Files already deleted don't come back.
- **Filling a community's log takes days, not minutes.** The log of who is
  in a community and what changed there is never pruned. Someone could grow
  it until no app could read it and it couldn't move to another server. A
  server now takes only so many changes from one person, and from people
  who manage nothing together. Normal use stays well under that, and
  messages don't count. What doesn't fit goes through later, or the app
  says when to try again. People who joined within the last day have a
  share of their own, so a flood of new accounts can't hold up
  longer-standing members or those who manage the community. Names and
  topics longer than apps allow are refused.
- **Members can't shut someone out by listing their device as their own.**
  The next change to a channel's members then took that person's access
  away. The server now goes by what the device itself says. A device isn't
  covered yet before it first connects to the community, nor, after its
  owner was out of the community, until it connects again.
- **Caddy no longer logs who made a request that failed, or its address.**
  Whenever the server was away for a moment, as at each update, or someone
  closed the app during a download, Caddy wrote down that person's network
  address and the whole address they asked for. That could hold a webhook's
  secret or the token that lets someone into a call. The hosting guide said
  that none of this was logged. Only someone with root on the machine, or
  whom you sent a log, could read it. The lines now say only what failed and
  why; messages about certificates stay.

### Fixed

- **Someone back in a community reads on all their devices again.** A
  device left running while its owner was out for over an hour got no
  messages after they joined again from another one, until it was
  restarted.
- **A server no longer stops letting people in at about 1,000
  connections.** Docker may allow a service only 1,024 open files, one for
  each connection. The server now raises that limit as it starts.
- **Messages no longer wait up to 40 ms in the server** for the one before
  to be confirmed.
- **The app opens after a server goes back to an older release.** Browsers
  could keep the newer release's page, whose files that server doesn't
  have. This works when going back from 0.6.1 or later, to 0.6.0 too.

### Upgrade and operation notes

- **Old Caddy logs are deleted by the update,** which starts Caddy in a new
  container. If you changed only the server image instead of running
  `install.sh --update`, take this release's `compose.yaml` and `Caddyfile`
  too, then run this, which also deletes the old log:

  ```sh
  cd /opt/comvoip && sudo docker compose up -d --force-recreate --no-deps caddy
  ```

  Delete any copies of the log you made or sent to someone, and what another
  program collected from Docker.
- **Give each webhook a new address** if it was in use before this release:
  Community settings > Webhooks > New URL, then put the new one where the old
  one was. Call tokens need nothing: they run out by themselves.
- **Going back to 0.6.0 brings the old logging back,** since it also puts the
  old `Caddyfile` back.
- **The server's log warns you** when someone has used up what they may add
  to a community's log, or lists a device that isn't theirs, so you can
  remove them. See "Limits on a community's log" in `docs/self-hosting.md`.
- **If several server processes share a database,** stop all the old ones
  before starting the new: an old one can still delete files as above.
- **After going back to 0.6.0,** files that two conversations on this server
  list alike may be unreadable in one of them until you update again, and a
  conversation that moves on from here meanwhile goes without them.
- **Restoring an older database backup isn't supported yet.** People may be
  unable to write in a community that someone joined or left after the
  backup was made. To go back a version, change the image and keep the
  database: this release changes nothing in it.

### Upgrade and operation notes

- **Update the server before relying on a ban.** Whether a banned person's
  invite links and webhooks work is decided by the server: one of an older
  version goes on accepting them, whatever the app says.
- **Who reports a message needs this version too.** An older app may still
  send its author a copy of the report when they moderate. This version's
  app doesn't show it to them, but an older or changed one can.
- **Going back to 0.6.0 shows closed reports as open again,** as does a
  server process of 0.6.0 running beside one of this version. Nothing is
  lost: they are closed again once this version is back.

## [0.6.0] - 2026-12-20

### Added

- **Groups can be changed after they start.** "Group details", in a
  group's header, lists who is in it and who was invited and hasn't joined
  yet. Anyone in a group can rename it, add their friends, up to 10 people
  in all with those invited, and leave it. Someone added can read the
  messages already there. Leaving deletes the messages your devices kept
  of the group. A group started before this release can be renamed by
  everyone once its owner has opened this version.
- **A group's owner can remove people** and take invites back. The owner
  is whoever started the group; when they leave, whoever has been in it
  longest takes over. Only the owner can add someone they removed again.
- **A removed person keeps what they had.** They can still read and search
  the messages their device received, until they take the group off their
  list. A group you were added to and couldn't join can be taken off too.
- **Messages from people who left a group keep their names.**

### Changed

- **One design throughout, on phones and desktops.** What a thing is
  stands at the left and what can be done about it at the right, deleting
  included. A filled button is the main thing to do. Fields and groups of
  choices are named alike, without boxes, and pills, tick boxes, switches
  and lists are each used for one kind of choice. A dialog that asks for
  something ends in Cancel, then its main button. Some buttons have
  changed places: Decline, for one, is now before Accept. The rules are in
  `docs/design/interface.md`.
- **The apps' own windows look like the rest:** the desktop app's window
  that asks what to share in a call, and the desktop and Android apps'
  first page, which asks for an invite or setup link.
- **The channel list lines up.** "Invite people" and "Reports" are rows
  like the channels, and every icon, name, count and button is on the same
  lines. Creating a channel or category is in the heading "Channels".
- **A channel's or category's settings are saved together.** A channel's
  name, topic, slow mode, category and position, and a category's name and
  position, change when you press the save button; before, some changed at
  once. Position is picked from a list instead of moving one step at a
  time.
- **Settings say what each button does.** Your profile, your recovery key
  and each choice of the device lock have a row with a line of
  explanation. "New recovery key…" is now "Replace…" beside Recovery key.
- **Smaller buttons in a conversation's header.** Call and Verify are
  icons, as is Members on a phone, and the header fits a phone's screen.
- **On a touch screen, tapping a message shows its actions** instead of
  every message showing all of them.
- **"Start a group" always shows,** and says to add a friend first if you
  have none.
- **Deleting an automod rule asks first,** as does removing a server from
  your list, which deletes the messages your devices kept of it.
- **Only a conversation's name can be changed.** Servers and apps refuse
  any other setting for one, such as how long its messages are kept. The
  app never offered these, but a modified one could set them.

### Fixed

- **Someone back in a group or community reads and writes again.** A
  person who was removed or left, and joined again soon after, was listed
  as a member but got no new messages and couldn't send.
- **A device just let in reads what was written while it waited.** What
  others wrote in the moment before a returning or new device was let in
  stayed missing on it. Only that device's app needs this release.
  Messages it missed before stay missing.
- **Leaving your own server's community works.** Before, the page stayed
  as it was after you left, and an invite link didn't let you back in. Now
  it says that you left, were removed or were banned, or only that you're
  out where the app can't know which, and an invite link lets you back in.
  Someone banned is told that no invite link works until the ban is
  lifted.
- **Being removed or banned deletes none of the messages your devices
  kept,** in groups and in communities on any server. Leaving does. If the
  connection drops before a leave reaches the server, the app says that
  you're still in.
- **A join the server refuses ends with the reason** instead of waiting
  without end.
- **Everyone a group is started with gets in.** When several people were
  invited or joined at the same moment, someone could be left out with
  nothing shown to whoever started the group.
- **Saving a channel or category keeps what others changed.** If someone
  changed its name or topic while you had its settings open, saving could
  put the old one back. Now only what you edited is saved.

### Upgrade and operation notes

- **Not published yet.** When this release was merged, v0.6.0 had no tag,
  release page or server image. Until it has, the link on its heading and
  the commands in
  [Pinning a release](docs/self-hosting.md#pinning-a-release) fail.
- **No database changes.** This release adds no migrations, so going back
  to 0.5.1 needs no restore. Use the 0.5.1 image your server ran before;
  if you built it yourself, that is the one you built.
- **Update the server, then the desktop and Android apps.** The web app
  updates with the server; the other two need new versions to get these
  changes. Someone removed from a group and added again gets back in only
  with an app of this release.
- **People who came back and can't read or write.** Updating the server
  fixes most cases from then on. A rarer one, where someone is back before
  any other member's app noticed they had gone, also needs the members'
  apps on this release. Someone already stuck after coming back stays
  stuck: once the server is updated, remove them and have them join again.
- **People left out when a group was started** need nothing of the kind.
  They get in by themselves once they and whoever started the group have
  this release.
- **Going back to 0.5.1 leaves groups less protected.** Once a group's
  owner has opened 0.6.0, every member holds the right to rename it, and
  keeps it. A 0.5.1 server lets a member with a modified app use that
  right to change the group's other settings too, such as how long its
  messages are kept before the server deletes them. People who come back
  soon after leaving can get stuck again as well. Both go for groups on
  other people's servers until those are updated.

### Known limits

- **A reply can be missed while a device is being let in.** A reply in a
  thread or under a forum post, sent in the moment before a returning or
  new device is let in, stays missing on that device. So does any message
  of that moment in a channel whose history you may not read. The app says
  that a message couldn't be opened.
- **A leave can go unrecognised.** If the connection drops while you
  leave a community, a device may say only "You're out of this community"
  and keep its messages.
- **Your other devices' server list lags.** After you join or leave a
  server on one device, the list on another follows once you reload or
  reopen the app there.

## [0.5.1] - 2026-12-19

### Fixed

- **Server notification choices say why they can't be changed.** While
  notifications are off, the choice beside each server in Settings is
  dimmed, and a line says to turn on Show notifications first. Before, it
  looked ready to use and did nothing when clicked.
- **Evener spacing and alignment.** The rows of buttons above the channel
  list are spaced alike; in dialogs each field's name sits above its
  field, and tick boxes and radio buttons sit beside their words; long
  channel names stay on one line; people in a voice channel are indented
  under it; and every screen's header has the same height.
- **Phone screens.** Community settings' tabs scroll instead of pushing
  the dialog wider than the screen, friends' addresses no longer run under
  the buttons beside them, and no stray bar covers the server icons.

### Upgrade and operation notes

- **No database changes.** This release adds no migrations, so pinning
  0.5.0 again needs no restore.

## [0.5.0] - 2026-12-19

### Added

- **The desktop app stays in the tray.** On Windows, closing the window
  keeps the app running in the tray, so calls go on and notifications
  still come; the tray opens the app, mutes or unmutes, and quits.
  File › Keep Running in the Tray When Closed turns it off (and, on Linux,
  where it starts off, on), and File › Open at Login starts the app in
  the tray when you log in.
- **Invite links open the apps.** Links of the form
  `comvoip://chat.example/invite#…` open the desktop or Android app at
  that invite; over a call, the apps ask first.
- **Unread count on the desktop app's icon.** The app shows how many
  mentions and conversation messages are unread on its icon (macOS and
  Linux docks) and in its tray tooltip (Windows).
- **Calls over TURN, opt in.** The self-hosting guide says how to turn on
  LiveKit's built-in TURN server on UDP port 3478, for networks that block
  the usual call ports, in a way updates keep.
- **A private way to report vulnerabilities.** `SECURITY.md` says how to
  report one privately through GitHub, and what happens next.
- **Updates back up first, and can be undone.** `install.sh --update` now
  saves the database, members' files, the stack's settings and the server
  image it replaces in `/opt/comvoip/backups` before changing anything
  (the three newest are kept, and the newest that holds an image), and stops with nothing changed if it can't.
  `install.sh --rollback` goes back to the image that ran before and
  prints how to restore the database and files too; `--rollback <backup>`
  goes back to a backup you name. Updates still take
  their files from `main` and the newest server image without checking a
  signature; the self-hosting guide says so, and how to pin a release.
- **Calls reconnect by themselves.** The call bar says "Reconnecting…"
  while the connection comes back, and a call that drops is joined again
  on its own (up to five tries over about half a minute, at once when the
  network returns), keeping you muted or deafened as you were. After two
  minutes offline the call ends and says so.
- **Your own volume for each person.** Click a name in a call to set how
  loud they play for you, from silent to 200%, or mute them for you alone.
  The choice is kept on your device.
- **Push to talk.** Choose push to talk in Settings › Voice and video and
  set a talk key: you're heard while you hold it, and for a fifth of a
  second after you let go. It works while ComVOIP is in front.
- **Choose your microphone, speaker and camera**, and test your
  microphone with a live level bar. A change applies in a call at once.
- **Better sound and screens.** Voice is sent at 64 kbps by default (it
  was 48), or 96 or 128 kbps if you choose. Screens can be shared at 720p
  or 1080p at 60 frames a second, or at their own size, kept sharp for
  text or smooth for motion.
- **See who's muted and how well they're connected.** Each person in a
  call shows a muted mark and connection bars; your own bars open your
  round trip, jitter and bitrate, and each person's menu shows theirs.
  Your own name lights up as you speak, and "You're muted" shows if you
  talk while muted.
- **Sound a browser held back plays at a click.** When a browser refuses
  to play a call's sound until you click, the call bar says so with a
  button that starts it.
- **Keyboard shortcuts.** Ctrl+K (⌘K on a Mac) jumps to a channel,
  conversation or community by a few letters of its name; Alt+↑ and Alt+↓
  move between channels, with Shift between unread ones; Ctrl+/ lists the
  shortcuts.
- **Unread count outside the app.** The browser tab names what is open and
  starts with the unread count, such as "(3) #general · Book club –
  ComVOIP". The web app can be installed from the browser, and once
  installed shows the count on its icon where the system supports it.

### Changed

- **Opening a channel's history is faster.** Each sender's device
  certificate is checked once rather than with every message, which
  halves the time the app spends decrypting and checking messages from
  the same few people (1,000 messages from one sender: about 55 ms
  rather than 120 ms).
- The Android app is built with Capacitor 9.2.0 (from 9.1.1), whose
  command line no longer uses a version of `tar` with known advisories.
- **Smaller download.** The app's engine downloads almost a third smaller
  (1.21 MB compressed instead of 1.75 MB), so the app opens sooner on a
  slow connection; its cryptography runs as fast as before.
- **Quicker saves.** Saving the app's encrypted state after each change
  spends a fraction of the time it did turning it into text (about 15 ms
  instead of 110 ms per megabyte).

### Fixed

- **Everyone behind one address reconnects together.** After a server
  restart or a network change, up to 256 devices sharing one address (an
  office, school or carrier network) sign in again at once, instead of 20
  and then one every 6 seconds.
- **Clearer "try again" answers.** A rate-limited answer that says how
  long to wait carries `Retry-After`, a request body the server can't read
  gets the usual error (code, message and reference) instead of parser
  text, and the app waits as long as the server asks before reconnecting.
- **A wrong key from one member no longer hides history from a new
  member.** When you join a channel, the older messages' keys come from
  members who already hold them. A member could answer first with wrong
  keys, and the older messages then never opened, even once others sent
  the right ones, and your device passed the wrong keys on to the next
  newcomer. Every answer's keys are now tried, and a key is kept only once
  it opens a message the server stored while that key was in use. A key
  that opens only its own sender's messages is kept beside the others,
  never in their place, and only one such key per member is kept; once
  another member's message confirms a key, only confirmed keys are passed
  on. Each message now names, under its sender's signature, the key it
  was sealed under, and only such a message confirms a key, so a member
  running a modified app can't make a wrong key look confirmed by sealing
  another member's signed message again under it; that message doesn't
  open. Messages from earlier versions still open but confirm no key, so
  for conversations from before this update a device keeps passing on
  every key it holds (up to four a key period), as it does while none is
  confirmed. A key stays unconfirmed when the app
  restarts, when a channel moves between groups and when your account's
  keys change. Keys your device
  already held from an earlier version are checked the same way: until
  messages from two members open with one, a message that fails makes your
  device ask again, and going back to version 0.4.0 still keeps them.
  When the keys you were sent fail, your device asks again, and another
  member answers, never the ones whose keys failed, so a member who
  answers first with wrong keys can't keep the right keys out, even with an
  app changed to claim every request asked again: up to two other members
  then answer it anyway. A member whose app claims a first request and
  never answers it still keeps that request unanswered.
- **A message sent again after a reload is still shown once.** A server
  that sent a message you had already read again under another id could
  make it appear twice once the app had reloaded. The app now remembers
  the last 4,096 messages it opened across reloads.
- **A long chain of changes from one member can't stall the app.** When
  a message names community changes your server doesn't have yet, the
  app asks the sender for them. Each part of the sender's answer is now
  checked once, rather than the whole chain again with every part, and a
  message naming more than 500 changes past your server's is marked as
  sent with an invalid community state rather than followed.
- **Link previews skip more addresses that aren't public sites.** The
  desktop app no longer fetches a preview from benchmarking, documentation,
  reserved or multicast addresses, or from IPv6 addresses that tunnel to a
  private network (6to4, Teredo).
- **The app READMEs no longer call the apps signed.** No signed desktop or
  Android builds are published yet; the READMEs now say so, and that the
  end-to-end guarantee holds for an app built from source.
- **Full screen works in the desktop app.** "Full screen" on a shared
  screen did nothing in the desktop app; it now fills the screen as in a
  browser.
- **Server logs can't fill the disk.** Every container in the stack now
  keeps at most 50 MB of logs (five files of 10 MB); only LiveKit's were
  bounded before. Run `install.sh --update` to apply it.
- **A cut-off install download runs nothing.** The installer runs only
  once it has been downloaded whole, so a connection dropped part way
  through `curl … | sh` can't leave a half-done install.
- **Undeafening puts your microphone back.** Undeafen and you're unmuted
  again if you were before deafening; unmuting while deafened undeafens.
- **No clicks when strong noise suppression starts.** The first moments
  of your voice through the strong noise filter no longer drop two tiny
  slices of sound.
- **One message that can't be shown no longer blanks the app.** It shows
  "This message can't be shown" in its place, and a problem anywhere else
  offers Reload instead of leaving an empty page.
- **Reading back keeps your place.** Earlier messages load by themselves
  as you scroll to the top (Show earlier messages still works), and the
  messages you were reading stay where they were instead of the list
  jumping to the newest. Messages that arrive while you read back no
  longer pull you down: a "Jump to present" bar counts them. Opening a
  channel with unread messages marks where they start with a "New" line,
  and Esc takes you back to the newest.
- **Drafts stay with their channel.** A message you haven't sent stays in
  its channel, thread or conversation while you look at another, and is
  there when you come back. Drafts are kept only in the open tab, never
  written to the device.
- **Notifications open the right place.** Clicking a notification while
  ComVOIP is closed opens the community or conversation it names, not
  just the app.
- **More room on phones.** On narrow screens the setup offers above a
  channel are compact and show one at a time.

### Security

- **Rate limits stay quick under a flood.** A flood of requests from
  many networks at once no longer slows every request on the server or
  restarts anyone's limits, and the memory rate limits use follows the
  networks and accounts they are still counting.
- **A few networks can't keep everyone else from connecting.** Each
  site (an IPv6 /56, or one IPv4 address) may have only 32 connections
  waiting to sign in, and when every place is taken the connection that
  has waited longest makes room, so others still connect at once.
- **Removing a device disconnects it at once.** A device removed from
  your account loses its open connection right away; it used to keep it
  until it next signed in.
- **A removed device's old call keys stop working sooner.** After someone
  is removed from a call, the previous keys of everyone still in it are
  forgotten one second later instead of five, so the removed device can't
  pass off sound or video as another member's in the meantime.
- **Stronger new passwords.** A new password, at sign-up or when changing
  keys, needs at least 12 characters and can't be one of the 10,000 most
  common passwords (digits or symbols added at the end included) or hold
  your name (a name of three letters only as a word of its own), since the server that keeps your account could try guessing
  it. A hint under the field says whether a password will do as you type,
  and where a passkey is on offer the form says it is stronger still.
  Passwords chosen before still sign in.

### Upgrade and operation notes

- **No database changes.** This release adds no migrations, so pinning
  0.4.0 again needs no restore.
- **Update with the new `install.sh`.** Run the `--update` command in
  [docs/self-hosting.md](docs/self-hosting.md#pinning-a-release) so the
  server takes this release's `install.sh` and `compose.yaml`: they bring
  the backups before each update, `--rollback`, and the log limits.
- **Update the desktop and Android apps** for the tray, `comvoip://`
  invite links and the icon's unread count; the web app updates with the
  server.

## [0.4.0] - 2026-12-16

### Added

- `comvoipd help` lists the server's commands, and `comvoipd version`
  prints its version.

### Fixed

- **Profile and settings layout on computers.** Profile pictures, member
  cards and the Settings dialog's voice section were laid out as meant
  only on touch screens; they now are everywhere.
- **Dark theme contrast.** Text on the dark theme's light buttons (the
  main button of each form or banner, and the server you're in) is dark,
  so it reads at the contrast it should; it was white and faint.
- **No chime while deafened.** Messages arriving while you're deafened in
  a call no longer play their sound.
- **Hidden messages don't notify with their text.** A message automod
  hides no longer brings up a notification while the app runs. With the
  app closed it can still bring the usual push ("New message" or "You
  were mentioned"), which holds no text.
- **Search finds as many as it says.** Messages automod hides from you no
  longer take places among a search's 50 results.
- **The last wrong PIN says so.** With remote wipe on, the last wrong try
  goes straight to the screen saying the device's data can't be opened,
  instead of "0 tries left".
- **A failed call no longer ends the next one.** A call that failed to
  start after another was joined meanwhile no longer ends that other call.
- **Tidier screens.** Banners keep their buttons beside their text where
  there is room; a thread names its day once; a conversation's controls
  sit together on the right; a forum's post title comes first in its
  composer; a voice channel's settings button stays beside its name; the
  desktop app's start page shows the current logo and colours, and its
  screen picker the app's own accent.

### Security

- **Servers keep less about people.** By default a server keeps no
  member's network address: bans hold the banned person and no longer
  their network, unless the operator sets `COMVOIP_NETWORK_BANS=true`
  (turning it off deletes the addresses kept before, at the next start).
  No log line names a client's address, and a deleted inbox item no
  longer records who sent it.
- **Servers no longer see what things are called.** Conversation,
  category, channel and role names, channel topics, nicknames and ban
  reasons are sealed under a names key that only members hold; the
  server's log keeps "…" in their place, which apps from before this
  change show. Every message carries the key, so a member's other
  devices and new members get it from the first message they open; the
  devices of whoever made it can always derive it again. A group's invite
  no longer carries its name: the invited see it once the first message
  arrives. A community's own name stays visible to its server for now, since its
  invite page shows it to people who hold no key yet; invite links carry
  the key from the next release. Communities founded before this change
  get a key the next time their owner opens them; names written before
  stay readable to the server.
- **Communities away from home don't learn who you are.** Joining a
  community on a server other than your home makes a member key for it
  alone, kept with your account so all your devices use it: that server
  sees the member key and its devices, never your account, name or
  address. Other members see who you are from a profile your messages
  carry, sealed under the names key; until your first message they see
  "Member" and the start of the key. The key goes with the community
  when it moves to another server or is read from a copy, and a
  community joined at a server that took it in gets one too.
  Conversations on that server keep a separate connection under your
  account. Moving home to such a server works by showing the link there,
  and changing your keys with your recovery key replaces your member keys
  too. Communities joined before this change, and your own home's, keep
  using your account.
- **Servers don't learn who sent a community message.** Texts in
  community channels go without signing in, paid for with anonymous
  tokens the app fetches each hour for every channel it may send in, so
  the server stores them knowing only that some member who may send there
  did. Every limit still holds: a kick, ban, timeout or role change makes
  earlier tokens worthless at once, tokens beyond a few free ones each
  hour come out of the same hourly allowance as signed-in messages, and
  pins, texts in slow-mode channels and texts with files still go signed
  in, as do texts in a community that moved to another server, there
  under its member key where you have one. Moderators check reports of
  such messages by opening the message
  themselves. A server a community failed over from refuses the failover
  once anyone wrote a sealed message to it between the reporter's report
  and the failover, since it can't tell who wrote it. Anyone watching the
  network can still match sends to a device's address; a VPN or Tor hides
  that.
- **Message sizes give less away.** Every message is padded to a power
  of two of at least 512 bytes before it is encrypted, so the server
  sees only a size bucket (each message now stores at least 512 bytes,
  which servers count against the hourly message allowance). Apps now also open files padded to a few
  percent above their size, and servers allow them; apps start padding
  files in the next release, once every app can read them.

### Upgrade and operation notes

- **Update the desktop and Android apps.** The web app updates with the
  server, but desktop and Android apps from 0.3.0 show names sealed by
  this release as "…" and members who joined with a member key by an
  `m-…@member.invalid` address, and the next release writes invite links
  and files they can't open.
- **Back up before updating.** The database gains two changes:
  `0120_privacy_tokens` adds the tables for anonymous send tokens, and
  `0027_forget_deleted_inbox_senders` clears senders as below. A server
  already on 0.3.0 applies 0027 too, though its number is lower than
  0.3.0's last.
- **Updating deletes data this release no longer keeps.** At its
  first start the server deletes the network addresses kept for bans and
  presence (unless `COMVOIP_NETWORK_BANS=true`), and its database update
  clears the sender of inbox items already deleted. Neither can be
  brought back: back up first if they may be needed.

## [0.3.0] - 2026-12-16

### Changed

- **A password first.** Signing up asks for a password, which works in
  every browser and in the desktop and Android apps; **Use a passkey
  instead** makes a passkey where the browser supports one. Signing in
  shows the password form first, with **Sign in with a passkey instead**.

- **A more refined app.** One consistent set of line icons
  ([Lucide](https://lucide.dev), ISC License) replaces the app's
  hand-drawn icons and text symbols. The call controls are round icon
  buttons that show mute, deafen and camera at a glance; the composer is
  one box with attach and send inside it; conversations name each day
  above its first message, and every message's full time shows on hover.
  Colours, spacing, focus rings, switches, dialogs and the logo are
  refreshed, in light and dark themes, and things that appear ease in
  unless the device asks for reduced motion. The desktop and Android
  app icons show the new logo too.

- **A faster app that fits the device.** Typing stays quick in a long
  conversation (on a phone-speed processor, 16 to 32 ms a key where it
  took 70 to 260 ms), the app's script is less than half the size on
  first load since the call library loads only when a call starts, and
  the engine downloads a sixth smaller. On a phone, upright or on its
  side, the channel or conversation list and the chat take turns at the
  screen, with a back button between them, instead of sharing it. On
  touch screens buttons are bigger to tap, text fields no longer make an
  iPhone zoom in, and Chrome on Android fits the page above the keyboard.

### Added

- **Profiles.** Settings › **Edit profile…** sets a picture, a status
  line, a description and your display name. The picture, status and
  description are end-to-end encrypted: your server stores them sealed,
  padded to one size, under a key that travels only inside your encrypted
  messages, so the people who read them (and your own devices) can open
  your profile and no server can. The member list, friends and messages
  show pictures and status lines; a member's card shows their description.
- **A new recovery key.** Settings › **New recovery key…** replaces the
  account's recovery key, signed by the current one, and shows the new
  one for saving. Identity documents carry the signed change, so every
  server and member follows it. Without the current key no one can make
  a new one, so a stolen device can't lock its owner out once the recovery key
  has been saved and is no longer kept on it.
  Servers on releases before this one don't follow the change: until they
  update, they refuse the account's sign-in once its recovery key is
  replaced.
- **Open sign-up.** A server's owner can let anyone make an account
  without an invite (`COMVOIP_OPEN_SIGNUP=true`, off by default), from
  the front page. Such an account joins no community; at most 3 are made
  an hour from one network, per server process.
- **Sound effects.** Soft sounds, drawn by the app as they play (no sound
  files), for a message arriving while you're elsewhere, sending one,
  joining and leaving a call, others joining and leaving it, mute and
  deafen, and a gentler ring for incoming calls. Settings (the gear beside
  your name) turns the effects and the ring off separately, on that
  device.
- **Notifications and push.** Settings turns notifications on (they are
  off until you do): direct messages and groups always notify, and each
  server notifies for mentions only (the default), every message, or
  nothing. While the app runs but isn't looked at, a notification names
  who wrote and where, with the text unless "Show message text" is off.
  With the app closed, the web app is woken by a push that carries no
  message, only "New message" or "You were mentioned" and the server's
  name; the message is fetched and decrypted on the device when opened.
  Pushes use standard Web Push through the browser's own push service or
  a UnifiedPush distributor, with nothing to set up on a server. The
  desktop app shows notifications while it runs.

- **@mentions.** Typing @ offers members, roles and @everyone and @here;
  the person named sees the mention highlighted. A role can let anyone
  mention it ("Let anyone @mention this role"); otherwise only members who
  may mention @everyone can.

- **Unread and mention badges.** Channels with unread messages stand out,
  with a count of mentions; servers in the rail show their mentions,
  conversations their unread messages, and the app's icon the total where
  the system shows badges. Messages that arrived while the device was
  offline count too, and are now fetched as soon as it reconnects.

- **Replies, reactions and edits.** Hover a message to react with an
  emoji, reply to it (the reply quotes it, and selecting the quote jumps
  there), or edit your own (the up arrow edits your newest one). Edited
  messages say so. Each is an encrypted message of its own: the server
  can't read it, and can't move it onto another message, because it names
  its message by a reference only that message's sender could have
  sealed. Only a message's sender can edit it. Servers aren't told which
  messages are reactions or edits, so with push on, one in a direct
  message or group, or on a server set to "All messages", wakes the
  closed app like a new message. For the same reason a reaction or edit
  counts as a message under slow mode, and one on a thread reply counts
  in the thread's reply total, moves the thread up as recent activity,
  and keeps its first post under message retention like a reply. A
  pinned message older than the messages loaded shows as first written
  until its edits load. Automod judges an edit's new text: an edit a
  rule matches hides the message until someone shows it, and a forum
  post's title stays judged whatever an edit says. Reporting an edited
  message reports its new text; a moderator deleting it from the report
  deletes the message too when their device has it loaded, and otherwise
  says so.
- **Formatted messages.** Messages show `**bold**`, `*italic*`,
  `__underline__`, `~~strike~~`, `||spoilers||`, `` `code` ``, code
  blocks, quotes, lists and headings, and web addresses become links that
  always show where they lead.
- **Custom emoji.** Add your own in Settings and write `:name:` to use
  them. Each is redrawn small on your device and travels, encrypted,
  inside every message that uses it, so everyone sees it with nothing
  fetched from anywhere.
- **Link previews, made by the sender.** The desktop app fetches the
  links you write (with no cookies, and never from an address on your
  own network) and sends the title, description and a small image
  encrypted with the message, so people reading never fetch the link.
  Settings turns this off, and where your system sends web traffic
  through a proxy, no preview is made. The website and the Android app can't fetch
  other sites, so they send links without previews.
- GIFs and images sent as files already play and show inline. There is no
  GIF search yet (any GIF service would receive what people search for),
  and a link to an image shows as a small preview on desktop rather than
  the full image.
- **Bots and webhooks.** Admins can add bots: members with keys of their
  own, run with the new `comvoip-bot` program (or the `@comvoip/bot`
  package for JavaScript), that read and post only in the channels they
  are granted, and answer slash commands only they can read. Incoming
  webhooks let other services post into a channel; members' apps or a bot
  encrypt each post. Both are marked in the app and listed in the audit
  log. Servers take them only with `COMVOIP_BOTS=true`: turn it on once
  members' desktop and Android apps are on this release. See
  [docs/bots.md](docs/bots.md).
- **Message search, on your device.** The search button above a channel
  or conversation finds the messages your device has kept, by the words
  they start with (letter case and accents don't matter), and the names
  of the files they carry. Picking a match shows it in its channel, even
  one from long before what the channel shows. The search and its index
  stay on your device, encrypted like the messages themselves, so no
  server learns what you looked for. A message deleted for everyone
  leaves the index too, and nothing from a deleted channel, or one you
  can no longer see, is found. Search covers what this device has received:
  messages sent before it joined, or while it was signed out, are found
  once it has shown them.
- **Screen sharing.** Share a screen, window or tab in a voice channel or a
  conversation's call, with its sound where the system can capture it (a
  tab's in Chrome and Edge, the whole system's on Windows). Like the
  camera, it is end-to-end encrypted with the call's keys and shows only
  while the call's group holds the sharer's device. Members need the
  channel's Share Screen permission. The desktop app has its own picker of
  screens and windows; Android shows others' screens but can't share its
  own yet.
- **Noise suppression.** Settings › Voice chooses Off, Standard (the
  browser's own) or Strong: RNNoise (Jitsi's WebAssembly build), run on
  the device, removes typing, fans and other steady noise before anything
  is sent.
- **Mute key.** An optional key in Settings › Voice mutes and unmutes you
  in a call. In the desktop app it works while the app is in the
  background.
- **Lock this device.** Settings › Lock this device asks for a PIN (6
  digits or more) or a passphrase each time the app opens, on the
  website and in the desktop and Android apps. The keys and messages the
  device keeps are then sealed under a key kept only wrapped under it
  (Argon2id), so a copy of the browser's or app's files opens nothing
  without it. "Forgot your PIN?" erases the device so it can sign in
  again. The lock changes or turns off only with the current PIN, and
  locks again after an hour without use (5 or 15 minutes, or only when
  the app closes, by choice), never during a call.
- **Lock this device with a passkey.** On the website, in a browser
  whose passkeys give the PRF extension, a passkey can lock the device
  instead of a PIN, or with a PIN beside it as the other way in. One
  passkey prompt unlocks; the passkey is made for this device's lock
  alone, and its secret never leaves the browser.
- **Remote wipe.** A device locked with a PIN or passkey can also need
  its home server to unlock (Settings › Lock this device › Turn on
  remote wipe). Removing the device from your account, or changing your
  account's keys on another device, then leaves its data unopenable,
  copies of its files included, and so do 10 wrong tries. From the 5th
  wrong try the unlock screen says how many are left, and the next
  unlock says how many wrong tries were made; while the home has counted
  5 or more, each unlock offers to set the lock again, which starts the
  count again. Offered on your home server's own site; while the home
  can't be reached, the device stays locked.
- **Moderation tools that keep messages end-to-end encrypted.**
  - **Automod:** up to 10 rules in a community's settings, each matching
    words and phrases (with `*` for more letters at either end, and words
    that never match) or links outside allowed domains. Every member's
    app refuses to send a message a rule matches and hides one that
    arrives anyway, with **Show** for moderators to read it. Members who
    manage messages, and the roles and channels a rule exempts, aren't
    held to it.
  - **Slow mode:** a channel can make each member wait from 5 seconds to
    6 hours between messages; the server enforces it and the composer
    counts down. Moderators are exempt.
  - **Verification for new members:** none, a 10-minute wait from
    joining, or a moderator's **Approve**. A member held back can read
    but not send, speak, share video or share their screen; anyone
    holding a role is never held back, and raising the level to approval
    approves everyone already in.
  - **Report a message:** members flag a message to the channel's
    moderators with a reason. The report is sealed to the moderators'
    devices, carrying the message as its author signed it, so moderators
    see exactly what was sent; the server can't read the report and
    keeps no record of who filed it. Moderators open **Reports** to
    delete the message, time its author out, or close the report.
    Reports go after 30 days.
- **Verify a contact.** "Verify" on a direct conversation, beside each
  friend and on any community member's card shows a safety number that
  both people see the same, and a QR code the other can scan (where the
  browser can read QR codes). "Mark as verified" puts a shield beside
  their name on every device of the account. When a friend's or a
  verified person's keys change, their conversation says so; for someone
  verified, the mark goes and sending there waits until the notice is
  read.
- **Calls on a network's servers.** A conversation that keeps copies on
  its server's network (the "Keep copies on …'s network" switch) can run
  its call on one of those servers when it answers its callers sooner
  than the server hosting the conversation, as it can on a member's home
  server. A server runs such calls for a server in its network that
  vouches for the caller, whether or not the caller has an account there.
  Operators can turn calls for other servers off with
  `COMVOIP_FEDERATED_CALLS=false`.
- **History from a network's copies.** While a conversation's server
  can't be reached, a member whose home server keeps no copy of it reads
  its history from a server in its server's network that keeps one, and
  after 15 minutes can move the conversation there, as members already
  could to a copy on their home server.
- **Failover with most members' word.** A member's app reading a
  conversation's copy because its server is out of reach leaves a signed
  report of it with the copy's server; a member moving the conversation
  away gathers those reports from the servers its members' homes and
  copies are on. A move carrying reports from most members may happen
  within a week of the last one.
- **Communities ready to keep copies.** Servers now keep and serve
  copies of a community for the servers in its network that its log
  names, read only by its members. While a community keeps copies, its
  invite links for anyone carry a proof rather than the raw code (see
  Security), so a server keeping a copy can't join through one. Apps
  don't yet turn a community's copies on; the next release does, once
  members' apps read them.
- **Communities that can move.** A member with "Manage server" can move
  a community to a server in its server's network that keeps its copy,
  and everyone's app follows it there; the old server keeps serving its
  history and its accounts, and sends people with an old invite link on
  to the new server, where they can make an account. While a community's
  server can't be reached, members read it from such a copy. Servers
  make accounts for people invited to communities that moved to them,
  unless their operator sets `COMVOIP_ACCOUNTS_FOR_HOSTED=false`. Apps
  read moved communities now; moving one is offered from the next
  release.
- **Communities that outlive their server.** When a community's server
  has been out of reach for 15 minutes, a member with "Manage server"
  reading it from a network server's copy can move it there, and its
  members' apps follow, as a conversation already could. Such a move
  counts against the one-move-a-week limit unless more than half of its
  members (not counting bots) reported the server out of reach.
  Once back, the old server gives way to it, or refuses it where it was
  reached meanwhile, as for conversations. Servers take these moves now
  (`COMVOIP_FAILOVER`); apps make them from the next release.
- **Pinned messages, threads and forum channels.** Hover a message (or
  tap it on a touch screen) to **Reply in thread** or, with Manage
  Messages, **Pin message**. A thread opens in the channel's place, and
  the channel shows how many replies each message has. The pin button in
  a channel's header lists its pinned messages, up to 50. **Create
  channel** offers **Forum** beside Text and Voice: a forum lists posts,
  each with a title and its own thread, newest activity first. Titles,
  replies and pin lists are end-to-end encrypted. The server sees which
  thread a reply belongs to (to list it), how many replies a thread has,
  and when a pin list changes and who changed it; it can't put a reply
  under another message or pin another message, since each names its
  message by a hash of its sealed content. Desktop and Android apps from
  before this release show a reply that arrives while open as an
  ordinary message, and no pins.

### Security

- **An internal security audit** and its fixes: servers now limit what a
  visitor can send before signing in and how many connections one
  network or site holds; wrong passwords, key-package claims, strangers'
  inbox messages and relayed bodies are limited per network; a session
  ends 90 days after it began; servers check a failover notice's
  premises, bound copied message ids and logs, and read a large relayed
  body only once the server its header names is known, one at a time per
  network (the relaying server's signature is still checked with the
  body). The app shows a message only in the channel its sealed envelope
  names, takes no history from a removed device, and refuses malformed
  key material.
- **Invites carry a proof** instead of the raw code (readers first): this
  release reads the new form; apps write it from a later release, so older
  apps keep joining.
- **Signed, reproducible releases.** Each release comes with SHA256SUMS
  signed by the release key in deploy/release-signers and a signed tag.
  scripts/verify-release.sh checks them, and with --rebuild builds the
  same commit and compares it byte for byte (docs/releases.md).

### Upgrade and operation notes

- **Back up before updating.** The server updates its database when it
  starts (new tables for profiles, push, moderation reports, threads,
  device locks, webhook posts and network copies of communities, and a
  `created_at` column on sessions). Each change adds tables, columns or
  indexes, or widens a check, and 0.2.0 skips the ones it doesn't know,
  so pinning 0.2.0 again starts; anything written meanwhile through the
  new features stays unused there.
- **Bots and webhooks are off** unless `COMVOIP_BOTS=true` is set in
  `/opt/comvoip/.env`. Leave them off until members' desktop and Android
  apps are on this release.
- **Sessions made before this release** count their 90 days from the
  update, so nobody is signed out by it.
- **A replaced recovery key** is followed only by servers on this release
  or later: update every server of a network before members replace
  their recovery keys.

## [0.2.0] - 2026-12-14

### Added

- **A conversation outlives its server.** When the server hosting a
  conversation has been out of reach for 15 minutes, the app of a member
  whose home server keeps a copy of it takes the conversation over to
  that copy, and its members can send again there. Other members' apps
  follow, as after a move. If the old server was only cut off and took
  changes meanwhile, every server settles the split by the same rule:
  the takeover wins unless the member who signed it was removed on the
  other side or that side moved the conversation itself. Removals, bans
  and permissions taken away on the losing side are carried over, and
  nothing it added is; until a member's app carries them, the server
  that won treats them as made; texts the losing side took are sent again once,
  without their files. A takeover counts as the conversation's move for
  the week, unless every other member's home server can't reach the old
  server either, so a conversation that just moved still outlives its
  new server. An old server that comes back having been reached
  meanwhile (by another member, or by the member who took it over)
  refuses the takeover, and the takeover gives way to it, so the
  conversation never stays split. Operators can turn taking conversations over off with
  `COMVOIP_FAILOVER=false`; apps built with `VITE_COMVOIP_FAILOVER=0`
  don't take them over, and follow those others make.
- **One connection for conversations hosted elsewhere.** When a member's
  home server keeps a copy of a conversation hosted on another server,
  the app sends and receives that conversation through the home server,
  so a device needs no connection of its own to every server its
  conversations are on. The device signs each request for the server
  hosting the conversation, which takes it only from that member's own
  home, only once and only within 5 minutes of when it was signed, and
  checks it as if the device had connected directly; the home passes on
  only encrypted messages, and the app checks everything that comes back
  as it does from the conversation's own server. Files and calls still
  go to the hosting server directly. When relaying fails, the app
  connects to the hosting server directly again. Operators can turn
  this off with `COMVOIP_RELAY=false`; apps built with
  `VITE_COMVOIP_RELAY=0` don't relay.
- **Server networks.** Self-hosters can join their servers into a
  network: one operator lists the others (`COMVOIP_NETWORK_SERVERS`) and
  prints an invite (`comvoipd network-invite`), which each other operator
  pastes into `COMVOIP_NETWORK`. Any member of a conversation hosted on a
  server in a network can then turn on "Keep copies on the network" (the
  button names the server): the network's servers are named in the
  conversation's signed log, each copies its encrypted history within a
  minute and keeps it up to date, and turning it off deletes their
  copies. A server keeps copies only for servers in its network, and only
  of conversations whose log names it.
- **Read a conversation while its server is down.** Each member's home
  server keeps a copy of the conversations hosted elsewhere that the
  member is in, copied from the server hosting it and followed within
  seconds. When the server hosting a conversation can't be reached, the
  app reads its history through the member's home, read-only, and returns
  to the conversation's server once it is back. Copies hold only encrypted messages, and the
  apps check everything read from them as they do from the conversation's
  own server. Any member can turn copies off for a conversation ("Stop
  keeping copies"); its history then depends on its own server alone, and
  the homes delete theirs. Operators can turn this off with
  `COMVOIP_REPLICAS=false`.
- **Conversations move to the server nearest their members.** Each
  member's app times its round trip to the conversation's server and to
  the others it could move to, at most hourly while open, and shares the
  result only with the conversation's members, encrypted. Once another
  server has been at least 30% and 40 ms nearer them for a whole day, and
  its published load (`/.well-known/comvoip/load`, signed by its server
  key) shows room, one member's app moves the conversation there, at most
  once a week. Nobody picks a server. Apps built with
  `VITE_COMVOIP_PLACEMENT=0` don't do this.
- **Move a conversation to another server.** Any member can move a
  conversation to the home server of one of its members, for example
  when the server hosting it is slow for them: open the conversation and
  choose "Move it…". The new server copies the conversation's encrypted
  history from the old one, server to server; once a member signs the
  move in the conversation's log, everyone's app follows it there, and
  the old server takes no more messages. A conversation moves at most
  once a week, and a server copies one only when one of its members has
  an account there. Servers can't move a conversation on their own, and
  a copied message altered on the way is refused by the apps. Operators
  can turn this off with `COMVOIP_HUB_MOVES=false`. An operator can also
  let their server host conversations whose members all belong to its
  community, though none has an account there, with
  `COMVOIP_HOST_FOR_MEMBERS=true` (off by default).
- **Calls on the nearest server.** A conversation's call can run on one of
  its members' home servers when that answers its callers sooner than the
  server hosting the conversation. The host vouches for each caller with a
  short-lived ticket signed by its new server key, which the other server
  checks against the host's published server card
  (`/.well-known/comvoip/server`). Calls stay end-to-end encrypted with
  keys only the callers hold. Operators can turn this off with
  `COMVOIP_FEDERATED_CALLS=false`.
- **Messages stay on your devices.** Each device keeps the messages it
  received, encrypted at rest, and shows them when their server can't be
  reached. A conversation whose server has been gone a week stays
  readable, marked read-only; a group can still be started again, and
  the old one stays readable beside the new one until removed from the
  list. "Show earlier messages" pages back through what the device kept.

### Upgrade and operation notes

- **This release can't be moved back to 0.1.0.** Its database keys each
  message by its conversation as well as its id, so a moved conversation
  keeps its messages' ids; 0.1.0 can then no longer store members' key
  requests. To go back, restore a backup taken before the update, which
  loses everything written since (see
  [docs/self-hosting.md](docs/self-hosting.md#pinning-a-release)).

## [0.1.0] - 2026-12-13

The first release: a self-hosted, end-to-end encrypted voice and text
platform, with a web app, a desktop app and an Android app.

### Added

- **Accounts.** Sign up from an invite link with one decision, your
  display name, protected by a passkey, or by a password (OPAQUE, so the
  server never learns it) where the browser lacks passkey support and in
  the desktop and Android apps. A recovery key, offered after sign-up,
  replaces every key a thief may hold.
- **Servers.** Join communities on other ComVOIP servers with the account
  you have; the list of servers you joined is saved and appears on every
  device. Invite links are bound to their community, so a server can't
  pass off another community as the one you were invited to.
- **Communities.** Text and voice channels, categories, roles,
  permissions per channel by role and member, a member list grouped by
  role with who is online, invite links with an expiry and use limit,
  kick, ban, timeout, deleting others' messages, nicknames and an audit
  log.
- **Friends.** Friend requests by address across servers, direct
  messages, and group conversations of up to 10 people.
- **Calls.** End-to-end encrypted voice and camera calls in voice channels
  and conversations, through LiveKit, with a ring for people not in the
  call and a test call for a new server's owner.
- **Files.** End-to-end encrypted attachments of up to 100 MB by default
  (`COMVOIP_MAX_FILE_MB`), within a total cap (`COMVOIP_MEDIA_MAX_GB`) the
  installer sets to half the free disk space.
- **Devices.** Sign in on another device with a passkey or password, or
  link one by QR code and a 4-digit code; remove a device; change an
  account's keys with the recovery key; move an account to another server
  you belong to, with your friends and direct conversations.
- **End-to-end encryption.** MLS (OpenMLS, X-Wing ciphersuite) groups that
  follow a signed log of community changes, so no server can add a reader;
  history shared with new members by members' devices; recovery of log
  changes a server withholds, with warnings when it does. Channels whose
  readers are the same people share one encryption group.
- **Apps.** The web app, which opens with no network from saved state; a
  hardened Electron desktop app for Windows, macOS and Linux; and an
  Android app built with Capacitor. The desktop and Android apps carry
  their own copy of the web app and never load code from a server.
- **Self-hosting.** One-command install with HTTPS, calls and the owner's
  setup link (`deploy/install.sh`), updates with `install.sh --update`,
  and more server processes by setting `COMVOIP_PROCESSES`. See
  [docs/self-hosting.md](docs/self-hosting.md).

### Upgrade and operation notes

These concern servers and apps that ran builds of the development branch
before this release, and moving a server back to an earlier version.

- **Encryption groups are shared by readers.** Text channels whose readers
  are the same people share one encryption group, so a new member is added
  once rather than once per channel. To turn this off, set
  `COMVOIP_GROUP_MODE=per-channel` in `/opt/comvoip/.env` and run
  `sudo sh /opt/comvoip/install.sh --update`; apps then give each channel a
  group of its own again (see
  [docs/self-hosting.md](docs/self-hosting.md#more-capacity)).
- **Messages sent before channel keys can't be read.** Each channel now
  has its own keys, derived from its group's keys. Messages stored by
  earlier development builds were sealed under the group's keys directly,
  and this release's apps can't open them.
- **Don't move a server back past the tree-less welcomes.** This release
  sends a group's tree beside its welcome rather than inside it. Apps from
  before that change, including the web app a server moved back to such a
  development build serves, can't join groups made since; those groups
  stay unjoinable until they are replaced.
- **An older app drops queued attachments.** Texts waiting to be sent are
  kept in a device's saved state with their attachments. An app from
  before attachments (an earlier development build, such as the one a
  server moved back to one serves) reading that saved state keeps the texts
  and drops their attachments.
- **Pinning.** `ghcr.io/commvnist/comvoip:latest` follows `main`. To stay
  on this release, see
  [Pinning a release](docs/self-hosting.md#pinning-a-release).

[0.19.0]: https://github.com/commvnist/Moose/releases/tag/v0.19.0
[0.18.0]: https://github.com/commvnist/Moose/releases/tag/v0.18.0
[0.17.2]: https://github.com/commvnist/Moose/releases/tag/v0.17.2
[0.17.1]: https://github.com/commvnist/Moose/releases/tag/v0.17.1
[0.17.0]: https://github.com/commvnist/Moose/releases/tag/v0.17.0
[0.16.0]: https://github.com/commvnist/Moose/releases/tag/v0.16.0
[0.15.2]: https://github.com/commvnist/Moose/releases/tag/v0.15.2
[0.15.1]: https://github.com/commvnist/Moose/releases/tag/v0.15.1
[0.15.0]: https://github.com/commvnist/Moose/releases/tag/v0.15.0
[0.14.0]: https://github.com/commvnist/Moose/releases/tag/v0.14.0
[0.13.0]: https://github.com/commvnist/Moose/releases/tag/v0.13.0
[0.12.0]: https://github.com/commvnist/Moose/releases/tag/v0.12.0
[0.11.0]: https://github.com/commvnist/Moose/releases/tag/v0.11.0
[0.10.0]: https://github.com/commvnist/Moose/releases/tag/v0.10.0
[0.9.2]: https://github.com/commvnist/Moose/releases/tag/v0.9.2
[0.9.1]: https://github.com/commvnist/Moose/releases/tag/v0.9.1
[0.9.0]: https://github.com/commvnist/Moose/releases/tag/v0.9.0
[0.8.1]: https://github.com/commvnist/Moose/releases/tag/v0.8.1
[0.8.0]: https://github.com/commvnist/Moose/releases/tag/v0.8.0
[0.7.0]: https://github.com/commvnist/Moose/releases/tag/v0.7.0
[0.6.2]: https://github.com/commvnist/Moose/releases/tag/v0.6.2
[0.6.1]: https://github.com/commvnist/Moose/releases/tag/v0.6.1
[0.6.0]: https://github.com/commvnist/Moose/releases/tag/v0.6.0
[0.5.1]: https://github.com/commvnist/Moose/releases/tag/v0.5.1
[0.5.0]: https://github.com/commvnist/Moose/releases/tag/v0.5.0
[0.4.0]: https://github.com/commvnist/Moose/releases/tag/v0.4.0
[0.3.0]: https://github.com/commvnist/Moose/releases/tag/v0.3.0
[0.2.0]: https://github.com/commvnist/Moose/releases/tag/v0.2.0
[0.1.0]: https://github.com/commvnist/Moose/releases/tag/v0.1.0
