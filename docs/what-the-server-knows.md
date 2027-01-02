# What the server knows

This page lists everything a Moose server stores in its database: each column
of each table, what it tells and of whom, and how long it stays. It is for
people who run a server and for people who use one. A check compares it with
the real database and fails when a column is missing here.

The server never has what people write, nor what is in their files: both are
encrypted on their devices, and it has no key to them. Nor does it have the
names that people go by, those of channels, categories, roles, tags and
conversations, channel topics, the reasons of bans, kicks and time-outs, or the
words and links that automatic moderation looks for: apps seal these before
they send them. It has no password, only a record that can check
one. It has no private key of any person or device.

It does know a lot about who does what, and when:

- who has an account here, by the name they chose to sign in with, on which
  devices, and when each signed in;
- who is a member of each community and conversation, who may do what there,
  who let in, removed or banned whom, and when;
- when each message was sent, in which channel and thread, and roughly how long
  it is, and the same of files;
- who sent some messages (see [Messages](#messages));
- who starts a conversation with whom, and who is in it, so mostly also who is
  friends with whom, though nobody tells it that;
- who is in which call;
- in readable text: the name of the server's own community, the names of its
  bots, and a bot's commands.

The name somebody signs in with is known to the server and to their own
devices. No other member is shown it, and nobody can look it up or find a
person by it; who signs up is only told when a name is taken. The name they go
by is the other way round: members of each place and their friends read it, and
the server doesn't.

The key to a community's names is in each of its invite links, after the `#`,
which browsers send to no server, so that who joins can read the names and seal
their own. Somebody who runs the server and gets hold of such a link, as where
it is posted in public, can open the names with it.

The names of channels, categories and tags, topics, and the reasons of bans,
kicks and time-outs are kept beside the log, and the server gives each only to
members who may see it now: a channel's to who sees the channel, a category's
to who sees a channel in it or manages channels, a reason to who may open the
audit log and a ban's also to who may ban. Every other member gets only a hash,
by which they can't find the name, not even by trying names: each is sealed with
a random part that the hash covers. That a hidden channel exists, when it
changed and who changed it stays visible to every member.

This rests on the server. All names of a community are sealed under one key, and
every member has it. So **a member who also controls the server, or gets at its
database or a backup, can read the names of channels hidden from them,** and the
reasons. What is written in those channels they can't read: that has keys of its
own. Who saw a name once may have kept it.

Someone who controls the server while you use it can see more than is stored,
such as your network address, who sends each message signed in, and what is read
(see [Reading](#reading)).

## How to read the tables

- **A person's key** is the id of their account, a public key under which they take
  part in the community and in every conversation.
- **A space** is a community or a conversation, by number. Space 0 is the
  server's own community.
- **A hash** of something lets the server recognise it, but not read it back.
  Whoever already has a guess can test it.
- **Sealed** means encrypted so that the server can't read it. It still sees
  how long it is.
- **Until** says when a row is deleted. The server looks once an hour, so it
  can be an hour later. It is later still after the server was off. After its
  clock jumped, some deletions wait until it has run for up to three days.
- "With the account" means until the account is deleted, and "with the space"
  until the community or conversation is. A conversation is deleted once all
  its members have left.

## Accounts and sign-in

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `home_accounts` | `name`, `identity_key`, `created_at`, `open_signup` | Who has an account here: the name they sign in with, the person's public key, when it was made, and whether by open sign-up. | The account is deleted. |
| `home_accounts` | `opaque_record` | A record that checks the password. It isn't the password. Whoever has it and the server's secret can test guesses only of the password and the account code together, and the code can't be guessed. | The account is renewed, as with each new password or recovery key and each removal of a device, or with the account. |
| `home_accounts` | `suspended_at`, `suspended_by_ban` | Since when the account is suspended, and whether that came from a ban in the server's community. | The suspension ends, or with the account. |
| `home_accounts` | `quiet_until` | Until when the person wants no notifications. | That time is over or the person ends it, or with the account. |
| `home_accounts` | `inbox_open` | Whether the person takes friend requests. | It is changed, or with the account. |
| `vault_pieces` | `name`, `piece`, `sealed`, `version` | What an account's devices keep here for each other, such as its keys and saved lists: sealed pieces of one size under random names, and with which change of the whole each came. How many there are can be seen, and which were changed together, but not what is in one. | It is replaced or removed, or with the account. |
| `vault_versions` | `name`, `version` | How often that changed. | With the account. |
| `account_wraps` | `name`, `way`, `sealed` | The key to those pieces, sealed once for the password with the account code and once for the recovery key, and for 7 days for a new recovery key that waits. | It is replaced, or with the account. |
| `device_wraps` | `name`, `device_key`, `sealed` | The key to those pieces, sealed to each device the account had when it was last renewed. | The account is renewed again, the device leaves it, or with the account. |
| `profiles` | `name`, `sealed`, `updated_at` | The person's picture, status line and description, sealed and padded to one size, and when they last changed them. | It is replaced, or with the account. |
| `account_admissions` | `code_hash`, `name` | By which invite the account was made, as a hash of its code. With the log, this tells who made that invite. | With the account. |
| `account_sessions` | `id`, `name`, `token_hash`, `created_at`, `expires_at`, `signed_in_at`, `used_at` | Each place where the account is signed in: a hash of the secret it shows, when that was last renewed, when it ends, when the person signed in, and the day it was last used. | The device signs out or is removed, a suspension, or with the account. Else 180 days after it was last used. |
| `account_sessions` | `device_key`, `door_known` | Which device it is, and a hash of the private link it last came in by. | As above. |
| `tickets` | `token_hash`, `name`, `expires_at` | That somebody showed the password or the recovery key of an account to sign a new device in: a hash of the secret they show for the rest. | The device is in, or 10 minutes. |
| `sign_in_places` | `name`, `place`, `last_at`, `sealed` | The networks the account signed in from, each as a hash, with the day of the last sign-in. Part of the key to the hash is in a file outside the database and its backups. Whoever has both can find IPv4 addresses by trying them all. | 100 days after the last sign-in from there. Only the last 10 are kept. |
| `ceremonies` | `id`, `kind`, `name`, `state`, `expires_at` | Sign-ups and sign-ins that are under way, and for which name. | It is finished, or 5 minutes. |
| `account_notices` | `id`, `name`, `kind`, `step`, `by_device`, `device_key`, `at`, `answered_by` | What the account's devices are told of: a changed password, a device that came in. It tells what was done, by which step, when, by which device and about which, and which device answered for all. | 180 days. Only the last 20 sign-ins are kept. |
| `account_notices_seen` | `notice`, `device_key` | Which devices have answered a notice. | With the notice. |
| `link_relays` | `id`, `created_at` | That a device is being linked, and since when, but not to which account. | 5 minutes. |
| `link_messages` | `id`, `slot`, `message` | What the two devices tell each other for that, sealed. | The other device has fetched it, or 5 minutes. |
| `closed_names` | `name`, `closed_at` | The names of deleted accounts and when each was deleted, so that nobody else can have one. | For ever. |
| `closed_identities` | `key_hash`, `closed_at`, `ordered` | A hash of the key of each deleted account, when it was deleted, and whether its person did that, so that it can't make an account here again and its devices hear of it. | For ever. |

## Accounts' devices

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `account_chains` | `account`, `seen_at`, `door_known` | Each account whose steps are here, and each bot's: its key, the day it last changed or signed in, and a hash of the private link its app last came in by. | For people with an account or a place in a space here, as long as that lasts. For others 90 days after that day. |
| `account_steps` | `account`, `number`, `signed` | What was done to the account, step by step: which device was let in or taken off, by which and when, whether it says it is an app, a browser or a bot, and when the password or recovery key was changed. It holds no name of the person, and the names of devices are sealed in it. Anybody may read it, as it is how everybody checks which devices are somebody's. | With the row above. |
| `device_locks` | `id`, `name`, `device_key`, `share`, `auth_hashes`, `failures` | For each device with remote wipe on: the part it needs from the server to open what it keeps, hashes of what it shows to get it, and the wrong tries so far. | The device is removed, its lock changed or turned off, the account renewed, or after 10 wrong tries. After the account is deleted a row can stay for good, without the name and the device's key. |

## Friends and invitations

The list of somebody's friends is in their sealed vault alone, and so is whom
they blocked. The server sees who sends an item at the moment they do, as they
are signed in, and doesn't note it. An invitation to a group goes as a message
in the conversation with each friend, and looks to the server like any other.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `inbox_items` | `mark`, `recipient`, `id`, `sealed`, `received_on` | That somebody asked the account to be friends, or answered it so, and on which day. All is sealed for the recipient, at one size: who sent it, what they are called, whether it is a request or an answer, and the conversation that an answer leads to. `mark` stands for the sender and the recipient together, under [the key to the marks](#the-key-to-the-marks). `id` is random. | 30 days, or with the account. Once the person has dealt with an item or its sender took it back, `sealed` is empty. |

## Members and the log

Each community and conversation has a log of signed changes, which the server
goes by and passes on to every member. Nothing is ever taken out of it, so it
also holds who was a member once.

Each entry says who made the change, on which of their devices, when, and what
it was. Readable in it
are: founding, joining and leaving, kicks, bans and time-outs; the steps of each
member's account, which hold no name; that a member got another name, when, and
from whom; members' roles, and what
each role may do; each channel's kind, place and settings; invites, as hashes, with their limits; the numbers of
messages that moderators deleted; bots with their names and commands; and the
name of the server's own community. What people are called and the names of roles
and conversations are sealed in it. The names of channels, categories and tags,
topics and reasons aren't in it: an entry holds a hash of each, and the sealed
name itself is in `log_names`. What each person is called takes the same room for everybody. The rules of
automatic moderation are sealed as one piece: that they were changed, when and
by whom can be seen, and roughly how long they are.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `governance_log` | `space`, `sequence`, `hash`, `entry`, `appended_at` | The log: every change, as described above, and when it was stored. | With the space. An entry is never deleted alone. |
| `log_names` | `space`, `hash`, `place`, `sealed` | The names of channels, categories and tags, topics, and the reasons of bans, kicks and time-outs, each sealed, with the channel, category or entry it is of. Roughly how long each is can be seen. | Another takes its place, or what it is of is deleted; a ban's reason goes with the ban. Reasons of kicks and time-outs stay. All go with the space. |
| `lost_entries` | `space`, `hash`, `sequence`, `entry`, `names`, `giver`, `given_at` | After the server was put back to an older backup: changes of the log that it lost and that members' apps handed in, with the sealed names that go with each, who handed each in and when. | 30 days, or with the space or the account that handed it in. |
| `attestations` | `space`, `signer`, `head_sequence`, `created_at`, `attestation` | How far into the log each member's app last said it was, when, and on which device. | A newer one takes its place, the member leaves, or with the space. |
| `member_statuses` | `space`, `member`, `joined`, `hidden`, `sealed`, `tag` | Whether a member appears offline, and the status they set, sealed. | It is changed, the member leaves, or with the space. |
| `member_presence` | `space`, `identity_key`, `prefix`, `last_seen` | Only where `MOOSE_NETWORK_BANS` is on: from which network each member last signed in or joined, as an IPv4 address or the first half of an IPv6 one, and when. Else the table is empty. | The network for 30 days. The member's key and the time stay after that, also when they have left, until their account here or the space is deleted. All of it goes when the setting is turned off and the server starts. |
| `ban_prefixes` | `space`, `id`, `prefix`, `ban_sequence`, `expires_at` | Only where that setting is on: the network of a banned person, and which entry banned them. | 30 days. |
| `spaces` | `id`, `kind`, `creator`, `created_at` | Each conversation: direct, group or community, who started it and when. | With the space. |

## Messages

The content of a message, with the sender's name in it, is sealed. Who sent it
is stored apart from it, and only for some:

- **Not stored:** messages in direct and group conversations, and texts in a
  community, those of a library too, also those the app sent signed in, as it
  does in slow mode, or where you agreed to it because the server gave it no way
  to send without your name.
- **Not stored either:** who pinned a message. The app sends a channel's list of
  pinned messages with an anonymous token.
- **Stored as long as the message:** what bots write, and messages from an app
  that gives them no mark to delete them by.

Somebody who controls the server while it happens can still guess who pinned.
Only who may manage the channel's messages can, and the members' log names
them. An app gets two tokens for pins an hour for each channel where its person
may pin, whether or not they do. It asks for more, by name, at one of five
moments in the hour once both are used, or as they pin a third time before
that. And a list comes from a network address, as all else does.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `messages` | `space`, `channel`, `id`, `thread`, `server_time`, `epoch`, `envelope` | Each message: where, in which thread, when, to the second, and its content, sealed and padded, so that its rough length shows. | It is deleted, its own time or the community's limit is over, its channel is deleted, or with the space. A deleted one can leave its place without the content, as while it has replies or an open report. |
| `messages` | `sender_device` | Which device sent it, which tells who did. Empty where it isn't stored, as listed above. | With the message. |
| `messages` | `send_id`, `delete_tag`, `deletes`, `deleted_hash`, `expires_at` | Random numbers and hashes by which a message sent twice is stored once and its sender can delete it. Whether it deletes others, though not which, a hash of what a deleted one held, and when it disappears. | With the message. |
| `messages` | `control`, `pins`, `headline`, `release`, `adds_files` | What kind it is: one that apps send each other about keys, a list of pinned messages, one that changes how a post or item is listed, or a release of files, and whether it adds files to one. | With the message. |
| `deleted_sends` | `space`, `mark`, `message`, `server_time`, `deleted_at` | That a message was deleted, when it was sent and when it was deleted. Not who sent or deleted it. | 180 days, or with the space. |

To send without your name an app first needs tokens, and it asks for those with
your name. So that this doesn't tell who is about to write, or where, every app
asks for the same: as it starts, in the first five minutes of each hour and in
the five minutes after somebody lost a right, for every channel. What still
shows:

- **Who writes much in a channel.** Who used up what an app holds for one gets
  more at once, for that channel. Who used more than half of it gets more at the
  next of five moments in the hour.
- **That somebody writes just after a right was taken away.** Their app asks
  before the others do. It asks for five other channels too, drawn at random, so
  it doesn't show in which.
- **Who sends by name.** In slow mode every text does. Else the app asks you
  first, and you can have it wait.

## Reading

What is read isn't stored. What someone who controls the server sees of it while
it happens:

- **In the community** an app asks for messages without signing in. It shows a
  pass, which says that whoever has it may read that channel now, and neither who
  they are nor on which device. The server sees which channel and which part of
  it is asked for, when, and from which network address. Each device has passes
  of its own, so what is read with one pass within an hour can be seen to belong
  together: that is, the channels that the same people may read. Two such sets of
  channels have different passes.
- **Getting passes** is done signed in. An app gets them for all channels it may
  read, at random moments and whether or not anything is read, so this tells what
  someone may read, not what they do. Where passes end before their hour is over,
  as when somebody is banned or loses a role, the app gets new ones, again for all
  channels, when it next needs one, and a bot always does it so. Somebody who then sees reading begin from the
  same network address can guess whose it is.
- **New messages** go to every device that may read them, over the connection it
  is signed in on, whether or not the channel is open.
- **What opens older messages** lies on the server too, sealed (`key_links`), and
  an app asks for it as it asks for messages: in the community with a pass. No
  other member's app is asked, so none of them notices. Only where the server
  has nothing that leads on does the app ask the members, signed in and some time
  later. Somebody who controls the server can bring that about, by giving nothing
  to whoever reads with a pass, and may then guess from the time whose it was.
- **Each app looks now and then whether that is as it should be,** and puts right
  what isn't. It does both signed in and never with a pass. Every app does it that
  has the keys, in each channel whose older messages it may read, so it says
  nothing of what anybody reads.
- **In conversations** messages are asked for signed in, so the server sees which
  member reads which part.

Who was removed, banned or suspended gets no pass any more, and the ones they
had end. Someone who may not see what was sent before they came gets a pass for
the last 31 days alone, whose older part their app can't open.

### Profiles

Apps ask for members' pictures and descriptions as they ask for messages: with
a pass and no name, up to 50 members at a time. An app asks when it has learnt
the key to somebody's profile, which comes with their messages, and again after
10 minutes or more for every member whose key it has. Where fewer than eight are
wanted, it adds other members at random. Nobody gets a profile without a pass, so nobody
outside the community does. What is left to see:

- The same pass is used for messages, so the profiles asked for with it belong
  together with what was read, though not with a name.
- Whose profile is asked for hints at whose messages that app has opened.
- An app asks for its own person's profile signed in, and saves it so.

## Files

The files themselves are beside the database, sealed. Nothing in them or here
says what they are or are called.

To fetch a file, an app shows the file's secret, which came with the message,
and a pass, which says that a member asks. Neither names anyone, and none of
it is stored but what `read_passes` holds, below. Who was removed, banned or
suspended gets no pass any more, and the one they had ends. Someone who
controls the server while you fetch a file sees which file it is, when, and
from which network address. Beyond that:

- **In the community** it is one of the passes that messages are read with. So
  files and messages fetched with one pass within an hour can be seen to belong
  together, but not whose pass it is.
- **In a conversation** all members' apps get the same pass, so it doesn't
  show which files one person fetched. Apps ask for it as they open the
  conversation, each hour, and when somebody leaves it, not as a file is
  opened. Only where a file is opened before the pass has come, as in the
  first minutes after an account was suspended, does the app ask just then.
  The time then tells whose device it is.
- Few people are in a conversation. Of two, whoever fetches a file is most
  likely the one who didn't send it. No pass changes that.

### Releases in a library

The app opens a release, uploads its files and publishes it without a name: it
pays with anonymous tokens and shows a secret that it made itself. So the
database doesn't say who published what, nor does a backup, and not when an
account is deleted either. Whoever watches the running server can still guess:

- **All of one release belongs together.** The server sees that one and the
  same somebody opened it, sent each file and published it, which files were
  added to it later by who can also delete it, and from which network address
  each part came. An app that is signed in from the same address at that time
  gives the person away to whoever compares the two.
- **Tokens are asked for with a name.** Just before a release opens, the app
  asks for tokens for its files: between what they need and twice that, in
  steps of 64 MiB. The server sees who asked, for which library, and roughly how
  much. Where nobody else asks at about that time, that is the publisher.
- **Two releases open close together can show that they are one person's,** not
  whose: a person has three places a week, and a place that is free again can
  come back with their next release.
- **Few people may publish.** Who may is in the members' log, readable to the
  server. Of one person who may, it is known.
- What a bot writes stays under its name, and in slow mode the server sees
  who publishes as it happens, but doesn't keep it.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `blobs` | `id`, `space`, `channel`, `message`, `size`, `created_at`, `attached_at`, `received`, `complete`, `removed`, `doomed` | Each file: where it was uploaded, with which message, when, how large it is with its padding, and how much of it has come. | With its message. One that was never sent, 24 hours. |
| `blobs` | `uploader` | Who uploaded it. Empty for files of conversations, and of messages that were sent signed in and don't keep their sender. For a file sent without a name it is a hash of a random secret. Until a conversation's file is sent, it is a mark that only the server's memory can tie to a person. Empty too for a library's files, whoever published them. For a bot's file in a chat it is the bot's key. | With the file. |
| `blobs` | `token_hash`, `token_expires`, `read_hash`, `file_set`, `release`, `is_list` | Hashes of what an app shows to upload or fetch it, until when uploading goes on, and which files form one release. | With the file. |
| `file_sets` | `id`, `space`, `channel`, `thread`, `release`, `adds_to`, `opener_hash`, `opened_at`, `touched_at`, `credit` | A release in a library that is being uploaded: where, since when, when a file last came, and for how many bytes more it was paid. Not who by: `opener_hash` is a hash of a secret that only the publisher's devices know. | It is published or given up, after 24 hours without a file, or after 7 days. |
| `set_places` | `place`, `file_set` | Two hashes of anonymous tokens for each release being uploaded, so that nobody has more than three. Nothing ties them to who got them. | With the release's row above. |
| `media_usage` | `only_row`, `bytes` | How much room all files take together. | For ever. It names nobody. |

## Encryption groups

Each channel's readers share keys through a group, which changes as people and
devices come and go. The server puts these changes in order. It can't read
messages by them.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `groups` | `space`, `channel`, `epoch`, `head_sequence`, `start_epoch` | How often each group changed, and which log entry it has followed. | With the space. |
| `group_segments` | `space`, `channel`, `channel_start`, `group_name`, `group_start`, `ended_at_head`, `last_epoch` | Which channels shared a group, and so had the same readers. | With the channel or the space. |
| `group_commits` | `space`, `channel`, `epoch`, `commit`, `welcome`, `tree`, `head_sequence`, `created_at` | Each change, when it came, and which devices are in the group after it. The new keys in it are sealed to them. | 30 days, or with the space. |
| `key_links` | `space`, `channel`, `from_epoch`, `to_epoch`, `sealed` | For each change of a group, the key its channel had before, sealed under the key it had after. See [below](#what-one-key-opens). | With the channel or the space. |
| `key_links` | `giver`, `kept_place` | A mark of the person whose device gave it, so that one person can't take all places, and whether it has one of the two that are kept for whoever may manage the channel. The mark is different for each change, and only a key in the server's memory, a new one every week, ties it to them. | With the link. |
| `commit_senders` | `space`, `group_name`, `epoch`, `identity`, `sent_at`, `complained_of`, `start_by` | Whose device made each change and when, whether others couldn't read it, and who was asked to start the group anew for that. | 7 days. |
| `commit_leases` | `space`, `group_name`, `head_sequence`, `device_key`, `expires_at`, `counted`, `complains` | Which device is making a change now. | It is done, or within about an hour. |
| `commit_pace` | `space`, `group_name`, `identity`, `full_at`, `following_full_at`, `counted_at`, `started`, `started_at`, `faults_full_at`, `complaints_full_at` | That a person's device made changes lately, and when they may again make as many as the limit allows. | The limits are whole again. |
| `key_packages` | `id`, `space`, `device_key`, `package`, `last_resort`, `call` | Public keys that each device leaves here, so that it can be added while it is away. | It is used or replaced, or the member leaves. |
| `claimed_key_packages` | `space`, `device_key`, `reference`, `claimed_at`, `call` | On which day a device was added to a group with such a key. | 31 days. |

### What one key opens

Somebody who comes to a channel whose older messages they may read can read all
of them at once, though nobody else is online. That has a price. Whoever has
**one present key of a channel and a copy of `key_links`** can open every key the
channel had before, and with the stored messages its whole past. So:

- **A member who may not read the message history** has the channel's present
  key. The server gives their app no links. But if they work together with
  somebody who controls the server, or has one of its backups and its key, they
  can read everything stored from before they came. Read Message History turned
  off holds against members, not against members together with whoever runs the
  server.
- **A device that is stolen** with its keys opens, together with the server's
  database, the past of its channels, not only what it kept itself.
- **Nobody is asked and nobody notices.** An app used to ask other members' apps
  for older keys.

Somebody without any key of a channel, the server itself among them, can open
none of it. Who is removed can't read what is written after. Messages that were
deleted or that disappeared are gone from the server, and no key brings them
back from there. A backup from before still has them, and one present key opens
them too. Apps put no links for the time in which somebody was let into a channel
against its rules, and tell them no older keys.

## Calls

What is said and shown in a call is encrypted between the devices.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `call_rooms` | `room`, `space`, `channel`, `participants`, `updated_at` | Who is in each call now, with which device. | The last one leaves. |
| `call_groups` | `space`, `channel`, `epoch`, `head_sequence`, `start_epoch`, `updated_at` | Nothing now. Earlier versions counted the changes of a call's keys here. | Rows from then stay. They name nobody. |
| `call_commits` | `space`, `channel`, `epoch`, `commit`, `welcome`, `tree`, `head_sequence`, `created_at` | Nothing now. Earlier versions kept those changes here. | The server empties it when it starts. |

## Notifications

These are filled only for devices that have notifications on for when the app
is closed. What is pushed doesn't say who wrote or what.

- Each device leaves numbers that say nothing by themselves, for four weeks at a
  time, and is woken where a text comes with one of them. The apps work them out
  from keys that the server doesn't have. A text in the server's own community
  names them without saying who wrote it, some seconds after the text.
- **Which devices a text wakes, the server sees,** and so whose. Devices that left
  the same number hear of the same thing, and one that only a single account
  left stands for that person: by these the server can guess who reads what and
  who is mentioned. It isn't told.
- It isn't told who is mentioned of those who don't have these notifications on.
- In slow mode, in conversations and for bots, it sees who wakes the others, and
  doesn't keep it.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `push_subscriptions` | `session`, `endpoint`, `p256dh`, `auth`, `updated_at`, `reminded` | Where a signed-in device gets its notifications: the address at its push service, which shows whose service it is, and the keys to encrypt them for it. Also when it was last asked to be opened, as its numbers run out. | Notifications are turned off, the push service says that it is gone, or with the sign-in. |
| `push_waiting` | `session`, `place`, `kind`, `id`, `at` | That a notification waits for an Android phone that connects to this server itself, by which number, of which kind, and since when. | The phone has it, or a day. |
| `wake_tags` | `tag`, `session`, `needs`, `urgent`, `period` | The numbers a signed-in device left, for which four weeks, whether a text, a mention or @everyone is needed to wake it by each, and whether that should sound at once. How many there are goes up in steps, with made-up ones among them. | With the sign-in, when notifications are turned off, or when the four weeks are over. |
| `push_vapid` | `id`, `secret` | The server's own key towards push services. | For ever. It names nobody. |

## Reports

A report comes with an anonymous token and no name. What it says, and the
message it is about, are sealed for the moderators of that channel. They aren't
told who reported either. Whoever is banned right after can't send one any more,
as all tokens end with a ban; one that came before stays.

The server sees which message is reported, and when. Somebody who controls it
while that happens can see more:

- **Getting tokens and the moderators' keys** is done signed in, and says
  nothing of a report: every app asks for both each hour, at a random moment.
- **A second report within the hour** needs a new token. The app then asks for
  all its tokens anew within 5 minutes, and not for that one alone. Who compares
  the times can guess who it was.
- **The network address** a report comes from is the one the app reads from.
  Where the app is signed in from the same one, that points at the person.
- **Before a report the app fetches that one message once more,** with its pass,
  and the report shows the pass too. So the report ties to what else was read
  with that pass within the hour.
- **Of few people it is easy to tell.** In a channel that three people read, the
  reporter is one of two.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `reports` | `space`, `id`, `channel`, `message`, `created_at`, `closed_at`, `closed_by` | Which message was reported and when, and which moderator closed the report and when. Who reported it isn't stored anywhere. | 30 days after it was made, or with the message. |
| `reports` | `body` | What the report says and the message, sealed, so that its rough length shows. | With the report. |
| `report_copies` | `space`, `report`, `device`, `sealed` | The key to a report, sealed for each moderator's device, and so how many it went to. | With the report. |
| `report_keys` | `device`, `signed`, `updated_at` | The public key that reports are sealed to, for each moderator's device. | About a day after the device is in no space here any more. |

## Limits

These hold what people have used of their limits, so that a restart gives
nobody more.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `allowances` | `member`, `space`, `what`, `full_at` | That somebody used a limit lately, such as that on texts, mentions, uploads, a library's files or people joining by their invites, and when it will be whole again. Not what they did, though of a library's files it means that they asked to upload some, in whichever library. `member` is a hash under a key that is in a file beside members' files (`.places-key.part`), so the database alone doesn't tell who. | It is whole again: an hour at most, for joining a day. |
| `sent_sums` | `mark`, `period`, `goes`, `megabytes` | How many whole megabytes of files someone sent in conversations hosted here, lately. `mark` is made as `allowances.member` is; `goes` is about when, for files that disappear. No file, message or conversation. | It counts no more: 30 to 60 days, or when what it counts goes. |
| `free_tokens` | `member`, `space`, `period`, `given` | How many sending tokens and passes somebody, named by the same hash, was given this hour, for which channels and of which kind, and for how much text they sent signed in. Every app asks for the same amounts at the same kind of moments, so those tell where somebody may write, not that they did. Who got more than that for a channel wrote much there. Of reports one is fetched each time; one more means that somebody reported more than once, that tokens ended, or that an app was started anew. Tokens for a library's files aren't listed. Also how many passes for a connection that names nobody. | The hour is over. |
| `places_given` | `member`, `week`, `asked` | That somebody who may publish in a library, named by the same hash, was given their places for a week, and a hash of what they asked with. Every such app asks each week, whether it publishes or not. | The week after is over. |
| `slow_turns` | `mark`, `space`, `channel`, `wrote_at`, `ends_at` | That somebody wrote in a channel with slow mode, when, and when they may again. Not which message, though while it is kept the time can point at one. `mark` is a hash of the member and the channel under the same key, so the database alone doesn't tell who. | The channel's interval is over: 6 hours at most. |
| `spent_tokens` | `hash`, `period` | That a sending token was used, and from which hour it is. Nothing ties it to who got it. | Its hour and the next are over. |
| `read_passes` | `hash`, `period`, `used` | How much was read with a pass for the community's messages and files, and from which hour it is. Not what, in which channel, nor who got it. Passes for files of conversations leave nothing here. Emptied too if the database stops without warning. | Its hour and the next are over. |
| `tokens_ended` | `id`, `number`, `raised_at`, `raised_by_members_at`, `owed_since`, `owed_by_members` | How often all sending tokens were ended at once because somebody lost the right to send, and when lately. In a second row the same of the passes for connections that name nobody, which end as an account is suspended or deleted or a device taken off. Not who it was. | The number for ever. Times older than about an hour, in the second row a day, go at the next one. |

## The server itself

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `server_key` | `id`, `seed`, `created_at` | The server's own secret key. Whoever has it can pass for the server. | For ever. |
| `token_key` | `id`, `secret`, `created_at` | The secret that it makes sending tokens with. | For ever. |
| `server_settings` | `name`, `value` | What the server notes for itself: its domain, the secret that password records are made with, its own private link, a hash of the setup link until it is used, a hash of [the key to the marks](#the-key-to-the-marks), its clock, when a backup was last put back, and which message numbers went with what each restore lost. For a day after that also which devices had older records of a conversation. | It is replaced. Most stay for ever. |
| `host_troubles` | `kind`, `since`, `told_at` | What is wrong with the machine, since when, and when the owner was told. | It is mended. |
| `host_asks` | `wish`, `asked_at` | When someone who may last asked for a backup or an update from the app. Not who. | The next time. |
| `senders_forgotten` | `only_row`, `vacuum_due` | Whether the database still has to clear away old rows that named senders. | For ever. It names nobody. |

## What is not in the database

### The server's log lines

The server's own log is for errors and for what the owner should look at. Its
lines give a conversation's number, and the names of push services that very
many people use. They name a member only when that person fills a community's
log, by the first 8 characters of their key. They hold no account names and no
network addresses.

The web server, Caddy, keeps no log of visits. It notes a request that failed:
when, its method and the reason, but not who asked or the address asked for.

Docker keeps up to 50 MB of log for each part of the server, and deletes the
oldest beyond that. There is no limit by age, so on a quiet server lines can
stay for months.

### Only in memory

These are in the server's memory. They are never written to a disk, and are
gone when it restarts:

- who is connected now, with which device, and who is online, away or not to be
  disturbed;
- the network address of each connection, and counts for each network that keep
  anyone from asking too often;
- the key to the marks that stand for a device or a person in
  `key_links` and in `blobs`.

### The key to the marks

Where the server has to find again what somebody wrote or sent, a mark can stand
in the database in place of their account: a hash under a key, and another one
for each use and each channel. The key, `MOOSE_MARKS_KEY`, is in the server's
settings on its disk and not in the database, which holds only a hash of it. The
marks named above, in tables other than `inbox_items`, are made with other keys.

The database alone doesn't say whose a mark is. Often it can be worked out all the
same, from times, from who may write where and who was there, and in a
conversation of two nearly always. Whoever has the key too knows it for sure, as
they can try every account, and so does whoever controls the server. The key is
in every backup, as without it the server couldn't find what is somebody's after
a restore: whoever can open a backup has both.

### Backups

A backup is made each hour and is always encrypted, for a key that only whoever
runs the server has, and not the server itself. Inside it is all that is listed
above, as it was when the backup was made,
other than the contents of `allowances`, `sent_sums`, `free_tokens`, `places_given`,
`slow_turns`, `spent_tokens` and `read_passes`. It also holds people's files, sealed as they are on the server,
and the server's settings, [the key to the marks](#the-key-to-the-marks) among
them. It leaves out the key file for the places people
signed in from. Without the key one can see how big the database is, how many
files there are, their sizes and dates, and which version ran.

What is deleted on the server stays in a backup made before, until that backup
is deleted. See [Backups](self-hosting.md#backups) for how long they stay, and
[their key](self-hosting.md#the-key-to-your-backups).
