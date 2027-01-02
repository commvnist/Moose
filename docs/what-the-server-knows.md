# What the server knows

This page lists everything a Moose server stores in its database: each column
of each table, what it tells and of whom, and how long it stays. It is for
people who run a server and for people who use one. A check compares it with
the real database and fails when a column is missing here.

The server never has what people write, nor what is in their files: both are
encrypted on their devices, and it has no key to them. Nor does it have the
names of channels, categories, roles and tags, channel topics, nicknames, the
reasons of bans, kicks and time-outs, or the names of conversations: apps seal
these before they send them. It has no password, only a record that can check
one. It has no private key of any person or device.

It does know a lot about who does what, and when:

- who has an account here, on which devices, and when each signed in;
- who is a member of each community and conversation, who may do what there,
  who let in, removed or banned whom, and when;
- when each message was sent, in which channel and thread, and roughly how long
  it is, and the same of files;
- who sent some messages (see [Messages](#messages));
- who is friends with whom, for the accounts here;
- who is in which call;
- in readable text: the name of the server's own community, the names of its
  bots and webhooks, a bot's commands, the words and links that its automatic
  moderation looks for, and the text of a webhook's post until it is passed on.

Someone who controls the server while you use it can see more than is stored,
such as your network address and who sends each message signed in.

## How to read the tables

- **A person's key** is the public key of their identity. Someone whose account
  is on another server joins a community under a *member key*, made for that
  community alone. The server sees that key and not whose it is. People at
  home on the community's server, its founder, and everybody in a direct or
  group conversation take part under their own identity.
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
  its members have left. Where a moved conversation is named, its messages go
  a week after the move, and its log stays until then.

## Accounts and sign-in

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `home_accounts` | `name`, `identity_key`, `user_handle`, `created_at`, `open_signup` | Who has an account here: the name, the person's public key, a random handle for passkeys, when it was made, and whether by open sign-up. | The account is deleted, also if the person has moved to another server. |
| `home_accounts` | `opaque_record` | A record that checks the password. It isn't the password, but whoever has it and the server's secret can test guesses. | The password is changed, or with the account. |
| `home_accounts` | `suspended_at`, `suspended_by_ban` | Since when the account is suspended, and whether that came from a ban in the server's community. | The suspension ends, or with the account. |
| `home_accounts` | `quiet_until` | Until when the person wants no notifications. | That time is over or the person ends it, or with the account. |
| `home_accounts` | `device_removed_at` | When a device was last taken off the account. | The next one is, or with the account. |
| `passkeys` | `credential_id`, `name`, `passkey`, `created_at` | The account's passkeys: each one's id, public key and use counter, and when it was added. | It is removed or the account's keys are changed, or with the account. |
| `vault_items` | `name`, `item`, `ciphertext`, `version` | What an account's devices keep here for each other, such as its keys and saved lists. The content is sealed. The name of each item, its size and how often it changed can be seen. | It is replaced or removed, or with the account. |
| `profiles` | `name`, `sealed`, `updated_at` | The person's picture, status line and description, sealed and padded to one size, and when they last changed them. | It is replaced, or with the account. |
| `account_settings` | `name`, `friend_requests`, `dms_at_home` | Whether the person takes friend requests, and whether their direct conversations are to be on this server. | It is changed, or with the account. |
| `account_admissions` | `code_hash`, `name` | By which invite the account was made, as a hash of its code. With the log, this tells who made that invite. | With the account. |
| `account_member_keys` | `member_key`, `name` | Which member keys belong to the account, for someone who was a member here before they moved their account here. | With the account. |
| `account_sessions` | `id`, `name`, `token_hash`, `created_at`, `expires_at`, `signed_in_at`, `used_at` | Each place where the account is signed in: a hash of the secret it shows, when that was last renewed, when it ends, when the person signed in, and the day it was last used. | Sign-out, removal of the device, a suspension or a change of keys, or with the account. Else 180 days after the last use for a device that showed its key, and 30 days after the last renewal for others. |
| `account_sessions` | `device_key`, `proved_device`, `made_under`, `linked_by`, `door_known` | Which device it is, whether it showed that it holds its key, the key it first named, which device linked it, and a hash of the private link it last came in by. | As above. |
| `sign_in_places` | `name`, `place`, `last_at`, `sealed` | The networks the account signed in from, each as a hash, with the day of the last sign-in. Part of the key to the hash is in a file outside the database and its backups. Whoever has both can find IPv4 addresses by trying them all. | 100 days after the last sign-in from there. Only the last 10 are kept. |
| `ceremonies` | `id`, `kind`, `name`, `state`, `expires_at` | Sign-ups and sign-ins that are under way, and for which name. | It is finished, or 5 minutes. |
| `password_requests` | `name`, `instead_of`, `device_key`, `record`, `wrapped`, `asked_at`, `due_at` | A new password asked for by a signed-in device without the old one: which device, when, and when it starts to count. The password itself isn't in it. | It counts, after 3 days, or someone stops it. |
| `account_notices` | `id`, `name`, `kind`, `session`, `device_key`, `at`, `asked`, `answered_by` | What the account's devices are told of: a changed password, a new passkey, a sign-in, a change of friends who can help. It tells what was done, when, by which device, and which device answered for all. | 180 days, or a change of keys. Only the last 20 sign-ins are kept. That friends gave the account to a device stays until the recovery key is replaced. |
| `account_notices_seen` | `notice`, `session`, `device_key` | Which devices have answered a notice. | With the notice. |
| `link_relays` | `id`, `created_at` | That a device is being linked, and since when, but not to which account. | 5 minutes. |
| `link_messages` | `id`, `slot`, `message` | What the two devices tell each other for that, sealed. | The other device has fetched it, or 5 minutes. |
| `closed_names` | `name`, `closed_at` | The names of deleted accounts and when each was deleted, so that nobody else can have one. | For ever. |
| `closed_identities` | `key_hash`, `closed_at` | A hash of the public key of each deleted account, and when it was deleted, so that it can't make an account here again. | For ever. |

## Identities and devices

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `identities` | `identity_key`, `document`, `version`, `recovery_key`, `address`, `updated_at`, `door_known` | The signed document of each person who has an account here or signed in: public keys, address, display name, devices with the day each was added, and devices that were removed. The names of devices are sealed in it. Also when it was stored, and a hash of the private link the person last came in by. For a member key it has no address or display name. | For people with an account or a place in a space here, as long as that lasts. For others 90 days after it was last stored. |
| `identity_rotations` | `old_identity_key`, `statement`, `created_at` | That a person changed their keys: the old one, the new one and when. | With the account. |
| `listed_devices` | `identity_key`, `device_key`, `turn`, `left_itself`, `listed_at` | Every device the account has ever had, in which order and since when, and whether it signed itself out. | With the account. |
| `signed_out_devices` | `identity_key`, `device_key`, `at` | Devices that are no longer on the account, and since when. | With the account. |
| `removed_devices` | `identity_key`, `device_key`, `at`, `lapses_at` | Devices that the person removed and wants erased, and since when. | With the account, and then 180 days more, so that the device still hears it. |
| `device_locks` | `id`, `name`, `device_key`, `share`, `auth_hashes`, `failures` | For each device with remote wipe on: the part it needs from the server to open what it keeps, hashes of what it shows to get it, and the wrong tries so far. | The device is removed, its lock changed or turned off, the account's keys changed, or after 10 wrong tries. After the account is deleted a row can stay for good, without the name and the device's key. |
| `announced_moves` | `identity_key`, `address`, `version`, `lapses_at` | To which address the person moved their account. | They move on or come back. After the account here is deleted, 180 days. |
| `moves_allowed` | `name`, `device_key`, `host`, `until` | To which server a device may move the account. | A day. |

## Friends and invitations

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `inbox_contacts` | `name`, `identity`, `until` | Who the account's friends are and whom it asked to be one, by public key. | Friends: they are removed, or with the account. People asked: 44 days. |
| `inbox_items` | `id`, `recipient`, `sender`, `item_id`, `item`, `received_at`, `deleted` | Friend requests, answers and invitations that wait for the account: who sent each, when, and what it says. The server can read them, with the sender's address and name. An invitation can hold the name of the conversation. | 30 days. Once the person deletes one, its content and sender are gone, and only its id, its recipient and the date stay till then. |
| `helper_sets` | `name`, `set_id`, `needed`, `boxes`, `identity_key`, `recovery_key`, `address`, `paused_at`, `asks_from`, `drops_at` | That the person chose friends who can give them the account back, and how many of them are needed. What opens the account is sealed. It doesn't name the friends. | The person drops them (7 days after, where others can still object), the keys or the address change, or with the account. |
| `helper_slots` | `name`, `slot`, `token_hash`, `answer_hash`, `answer`, `share`, `drops_at` | One row for each such friend, without saying who: hashes by which their app finds it, and what is sealed to them. | The friend is taken out, or with the set. |
| `helper_requests` | `name`, `id`, `set_id`, `state`, `key`, `site`, `wide`, `asked_at`, `put_at`, `waits_from`, `passed_by` | New devices that ask for the account: when, how far it has come, which of the friends said yes, by number, and the network it came from, as two hashes. | 48 hours if no friend said yes, else about 30 days. |
| `helper_answers` | `name`, `slot`, `request`, `passed` | A friend's yes to such a request, sealed for the new device. | The request ends, or the friend takes it back. |
| `helper_given` | `name`, `request`, `set_id`, `slots`, `recovery_key` | Which friends' parts a device was given, by number. | The recovery key is replaced, or with the account. |

## Members and the log

Each community and conversation has a log of signed changes, which the server
goes by and passes on to every member. Nothing is ever taken out of it, so it
also holds who was a member once.

Each entry says who made the change, when, and what it was. Readable in it
are: founding, joining and leaving, kicks, bans and time-outs; each member's
signed document, with their address and display name unless they joined under a
member key; members' roles, and what each role may do; each channel's kind,
place and settings; invites, as hashes, with their limits; the numbers of
messages that moderators deleted; which servers keep copies and where the
conversation moved; bots with their names and commands, and webhooks with their
names; the rules of automatic moderation, with their words and links; and the
name of the server's own community. Other names, topics and reasons are sealed.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `governance_log` | `space`, `sequence`, `hash`, `entry`, `appended_at` | The log: every change, as described above, and when it was stored. | With the space. An entry is never deleted alone. A conversation that moved to another server keeps its log here until all its members have left. |
| `attestations` | `space`, `signer`, `head_sequence`, `created_at`, `attestation` | How far into the log each member's app last said it was, and when. | A newer one takes its place, the member leaves or changes their keys, or with the space. |
| `member_statuses` | `space`, `member`, `joined`, `hidden`, `sealed`, `tag` | Whether a member appears offline, and the status they set, sealed. | It is changed, the member leaves, or with the space. |
| `member_presence` | `space`, `identity_key`, `prefix`, `last_seen` | Only where `MOOSE_NETWORK_BANS` is on: from which network each member last signed in or joined, as an IPv4 address or the first half of an IPv6 one, and when. Else the table is empty. | The network for 30 days. The member's key and the time stay after that, also when they have left, until their account here or the space is deleted. All of it goes when the setting is turned off and the server starts. |
| `ban_prefixes` | `space`, `id`, `prefix`, `ban_sequence`, `expires_at` | Only where that setting is on: the network of a banned person, and which entry banned them. | 30 days. |
| `spaces` | `id`, `kind`, `creator`, `created_at`, `opened_by` | Each conversation, and each copy of another server's: direct, group or community, who started it or for whom it was copied, when, and who here opened it. | With the space. |
| `spaces` | `landed`, `moved_from`, `moved_space`, `moved_root`, `moved_grant`, `copied_at`, `progress_at`, `copier`, `ready_at` | For one that came from another server: which server, its number there, the member's signed wish to have it copied, and how far the copying is. | With the space. A copy that is never finished goes after about an hour, or up to 90 days while its old server can't be reached. |
| `spaces` | `replica`, `replica_checked`, `hub_unreachable_since`, `hub_silent_days`, `hub_silent_from`, `hub_silent_on` | For a copy kept in case another server fails: how far it goes, and since when that server hasn't answered. | With the copy, which goes when its members turn it off or nobody here is in it any more. |
| `spaces` | `failed_over_through`, `superseded`, `superseded_at`, `lost_side`, `hub_through`, `given_through` | For one that went on at another server while its own was gone: which messages and changes each side had. The changes are signed by those who made them. | With the space. |

## Messages

The content of a message, with the sender's name in it, is sealed. Who sent it
is stored apart from it, and only for some:

- **Not stored:** messages in direct and group conversations, and texts in a
  community that the app sent without a name, as it normally does.
- **Stored for 7 days:** other texts in a community that were sent signed in,
  as while a moderator requires it or after very many messages.
- **Stored as long as the message:** texts in a channel with slow mode, all
  messages in a library, what bots write or pass on for webhooks, lists of
  pinned messages, and messages from an app that gives them no mark to delete
  them by.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `messages` | `space`, `channel`, `id`, `thread`, `server_time`, `epoch`, `envelope` | Each message: where, in which thread, when, to the second, and its content, sealed and padded, so that its rough length shows. | It is deleted, its own time or the community's limit is over, its channel is deleted, or with the space. In a conversation that moved away, 7 days after. A deleted one can leave its place without the content, as while it has replies or an open report. |
| `messages` | `sender_device`, `sender_until` | Which device sent it, which tells who did, and until when that is kept. Empty where it isn't stored, as listed above. | 7 days where a time is set, else with the message. |
| `messages` | `send_id`, `delete_tag`, `deletes`, `deleted_hash`, `expires_at`, `aside_at` | Random numbers and hashes by which a message sent twice is stored once and its sender can delete it. Which messages it deletes, a hash of what a deleted one held, when it disappears, and since when it is set aside because the conversation's new server lacks it. | With the message. One set aside goes after 7 days. |
| `messages` | `control`, `pins`, `headline`, `release`, `unlisted`, `adds_files` | What kind it is: one that apps send each other about keys, a list of pinned messages, one that changes how a post or item is listed, or a release of files, and whether it adds files to one. | With the message. |
| `deleted_sends` | `space`, `mark`, `message`, `server_time`, `deleted_at` | That a message was deleted, when it was sent and when it was deleted. Not who sent or deleted it. | 180 days, or with the space. |
| `keyring_answers` | `space`, `message_id`, `device_key`, `claimed_at` | That a device is answering a request for keys to older messages. The device is a mark that only the server's memory can tie to it. | 5 minutes. |

## Files

The files themselves are beside the database, sealed. Nothing in them or here
says what they are or are called.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `blobs` | `id`, `space`, `channel`, `message`, `size`, `created_at`, `attached_at`, `received`, `complete`, `removed`, `doomed` | Each file: where it was uploaded, with which message, when, how large it is with its padding, and how much of it has come. | With its message. One that was never sent, 24 hours. |
| `blobs` | `uploader` | Who uploaded it. Empty for files of conversations, and of messages that keep their sender for 7 days. For a file sent without a name it is a hash of a random secret. Until a conversation's file is sent, it is a mark that only the server's memory can tie to a person. In a library, in a channel with slow mode, and for bots, it is the person's or bot's key. | With the file. |
| `blobs` | `token_hash`, `token_expires`, `read_hash`, `file_set`, `release`, `is_list` | Hashes of what an app shows to upload or fetch it, until when uploading goes on, and which files form one release. | With the file. |
| `file_sets` | `id`, `space`, `channel`, `thread`, `release`, `adds_to`, `opener`, `opened_at`, `touched_at` | A release in a library that is being uploaded: who by, where, since when, and when a file last came. | It is published or given up, after 24 hours without a file, or after 7 days. |
| `media_usage` | `only_row`, `bytes` | How much room all files take together. | For ever. It names nobody. |

## Encryption groups

Each channel's readers share keys through a group, which changes as people and
devices come and go. The server puts these changes in order. It can't read
messages by them.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `groups` | `space`, `channel`, `epoch`, `head_sequence`, `start_epoch` | How often each group changed, and which log entry it has followed. | With the space. |
| `group_segments` | `space`, `channel`, `channel_start`, `group_name`, `group_start`, `ended_at_head` | Which channels shared a group, and so had the same readers. | With the channel or the space. |
| `group_commits` | `space`, `channel`, `epoch`, `commit`, `welcome`, `tree`, `head_sequence`, `created_at` | Each change, when it came, and which devices are in the group after it. The new keys in it are sealed to them. | 30 days, or with the space. |
| `commit_senders` | `space`, `group_name`, `epoch`, `identity`, `sent_at`, `complained_of`, `start_by` | Whose device made each change and when, whether others couldn't read it, and who was asked to start the group anew for that. | 7 days. |
| `commit_leases` | `space`, `group_name`, `head_sequence`, `device_key`, `expires_at`, `counted`, `complains` | Which device is making a change now. | It is done, or within about an hour. |
| `commit_pace` | `space`, `group_name`, `identity`, `full_at`, `following_full_at`, `counted_at`, `started`, `started_at`, `faults_full_at`, `complaints_full_at` | That a person's device made changes lately, and when they may again make as many as the limit allows. | The limits are whole again. |
| `key_packages` | `id`, `space`, `device_key`, `package`, `last_resort`, `call` | Public keys that each device leaves here, so that it can be added while it is away. | It is used or replaced, or the member leaves. |
| `claimed_key_packages` | `space`, `device_key`, `reference`, `claimed_at`, `call` | On which day a device was added to a group with such a key. | 31 days. |

## Calls

What is said and shown in a call is encrypted between the devices.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `call_rooms` | `room`, `space`, `channel`, `participants`, `updated_at`, `via` | Who is in each call now, with which device, and on which server the call is. | The last one leaves. |
| `call_servers` | `space`, `channel`, `via`, `named_by`, `named_at`, `ticketed` | Which server holds the call, which device chose it, and when. | The call ends. |
| `call_presence` | `space`, `channel`, `device`, `identity`, `seen_at` | Who is in a call that another server holds, and when their device last said so. | They leave, or about 150 seconds after the device last said so. |
| `ticket_nonces` | `nonce`, `until` | Random numbers of tickets to calls that were used. They name nobody. | The ticket couldn't be used any more anyway. |
| `call_groups` | `space`, `channel`, `epoch`, `head_sequence`, `start_epoch`, `updated_at` | Nothing now. Earlier versions counted the changes of a call's keys here. | Rows from then stay. They name nobody. |
| `call_commits` | `space`, `channel`, `epoch`, `commit`, `welcome`, `tree`, `head_sequence`, `created_at` | Nothing now. Earlier versions kept those changes here. | The server empties it when it starts. |

## Notifications

These are filled only for devices that have notifications on for when the app
is closed. What is pushed doesn't say who wrote or what.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `push_subscriptions` | `session`, `endpoint`, `p256dh`, `auth`, `updated_at` | Where a signed-in device gets its notifications: the address at its push service, which shows whose service it is, and the keys to encrypt them for it. | Notifications are turned off, the push service says that it is gone, or with the sign-in. |
| `push_tokens` | `id`, `hash`, `session`, `created_at` | That a device let other servers wake it through this one, and since when, but not which servers. | With the sign-in. Only the last 2,000 are kept. |
| `push_waiting` | `session`, `place`, `kind`, `id`, `at` | That a notification waits for an Android phone that connects to this server itself, of which kind, and since when. | The phone has it, or a day. |
| `push_wakes` | `space`, `device`, `home`, `token`, `level`, `places`, `updated_at` | Which devices to wake for a space: the server their account is on, what they want to hear of, and which channels and threads they chose, muted or follow. | They turn it off, or 30 days after the device last connected. |
| `push_vapid` | `id`, `secret` | The server's own key towards push services. | For ever. It names nobody. |

## Webhooks

Webhooks and who made them are in the log.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `webhook_posts` | `space`, `id`, `webhook`, `channel`, `content`, `received_at`, `claimed_by`, `claimed_until` | What a service posted, in readable text, when, and which device is passing it on. | A member's app or a bot has encrypted it into the channel, the webhook is deleted, or 24 hours. |
| `webhook_doors` | `webhook`, `door_known` | A hash of the private link that the webhook's service last used. | The webhook is deleted. |

## Reports

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `reports` | `space`, `id`, `channel`, `message`, `created_at`, `closed_at`, `closed_by` | Which message was reported and when, and which moderator closed the report and when. Who reported it isn't stored here. | 30 days after it was made, or with the message. |
| `report_copies` | `space`, `report`, `device`, `sealed` | The report itself, sealed for each moderator's device. | With the report. |
| `report_keys` | `device`, `signed`, `updated_at` | The public key that reports are sealed to, for each moderator's device. | About a day after the device is in no space here any more. |

## Limits

These hold what people have used of their limits, so that a restart gives
nobody more.

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `allowances` | `member`, `space`, `what`, `full_at` | That somebody used a limit lately, such as that on texts, mentions, uploads or people joining by their invites, and when it will be whole again. Not what they did. `member` is a hash under a key that is in a file beside members' files (`.places-key.part`), so the database alone doesn't tell who. | It is whole again: an hour at most, for joining a day. |
| `sent_sums` | `mark`, `period`, `goes`, `megabytes` | How many whole megabytes of files someone sent in conversations hosted here, lately. `mark` is made as `allowances.member` is; `goes` is about when, for files that disappear. No file, message or conversation. | It counts no more: 30 to 60 days, or when what it counts goes. |
| `free_tokens` | `member`, `space`, `period`, `given` | How many sending tokens somebody, named by the same hash, got free this hour, for which channels and of which kind. Their app uses these to send without a name, so this tells where they may have written, not that they did. | The hour is over. |
| `spent_tokens` | `hash`, `period` | That a sending token was used, and from which hour it is. Nothing ties it to who got it. | Its hour and the next are over. |
| `read_passes` | `hash`, `period`, `used` | How much was fetched with a pass for files, and from which hour it is. Nothing ties it to who got it. | Its hour and the next are over. |
| `tokens_ended` | `id`, `number`, `raised_at`, `raised_by_members_at`, `owed_since`, `owed_by_members` | How often all sending tokens were ended at once because somebody lost the right to send, and when lately. Not who it was. | The number for ever. Times older than about an hour go at the next one. |
| `relay_nonces` | `nonce`, `until` | Random numbers of requests that came through another server, so that each counts once. | The request couldn't be used any more anyway. |

## Other servers

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `peers` | `domain`, `server_key`, `read_at`, `changed_at` | The servers that this one deals with, as those of its members and of people in its conversations, with each one's public key, and when it last changed. | 90 days after its key was last read, once this server has nothing to do with it. |
| `doors` | `domain`, `door`, `told`, `old`, `tries`, `next_at`, `kept_from`, `asked_at`, `unopened` | How those servers are reached and when they are asked again: for one in private mode also its private link, readable. Whether one is here only through people who are banned. | This server has nothing to do with it any more. |
| `network_lists` | `id`, `signed`, `version`, `read_at` | The servers in the network that this one joined or keeps. | A newer list takes its place. That of a network the server has left stays. |
| `space_replicas` | `space`, `domain` | Which servers were named to keep a copy of a conversation. | Its members change that, or it moves away, or with the space. |
| `peer_contact` | `space`, `domain`, `started_at`, `last_at` | From when to when each server asked about a conversation, to about 10 seconds. | 15 days, or with the space. |
| `founding_contact` | `space`, `domain`, `started_at`, `last_at` | The same for the server's own community. | 15 days. |
| `founding_superseded` | `space`, `superseded` | That the server's own community went on at another server, with the signed changes that say so. | For ever. |
| `failover_notices` | `space`, `domain`, `tries`, `next_at`, `created_at`, `server_key`, `back_at`, `by_move` | Which servers are still to be told that a conversation went on here, and whether its old one is back. | They were told, or a week. The old server's row can stay as long as the conversation is here. |
| `takeovers` | `space`, `entry`, `copied`, `first`, `compared`, `trust`, `at` | When a conversation went on at another server because its own was gone, and up to which message that one had it. | With the space. |
| `reach_reports` | `space`, `member`, `report`, `made_at`, `until` | That a member's devices couldn't reach a conversation's server, and from when to when. | An hour. |
| `move_refusals` | `moved_from`, `moved_space`, `reason`, `refused_at`, `kept_seconds` | Which conversation of another server this one wouldn't copy, and why. | An hour or a week. |

## The server itself

| Table | Columns | What it tells | Until |
|---|---|---|---|
| `server_key` | `id`, `seed`, `created_at` | The server's own secret key. Whoever has it can pass for the server. | For ever. |
| `token_key` | `id`, `secret`, `created_at` | The secret that it makes sending tokens with. | For ever. |
| `server_settings` | `name`, `value` | What the server notes for itself: its domain, the secret that password records are made with, its own private link, a hash of the setup link until it is used, its clock, and when a backup was last put back. For a day after that also which devices had older records of a conversation. | It is replaced. Most stay for ever. |
| `server_alive` | `id`, `at` | When the server last ran. | It is replaced each minute. |
| `host_troubles` | `kind`, `since`, `told_at` | What is wrong with the machine, since when, and when the owner was told. | It is mended. |
| `host_asks` | `wish`, `asked_at` | When someone who may last asked for a backup or an update from the app. Not who. | The next time. |
| `senders_forgotten` | `only_row`, `vacuum_due` | Whether the database still has to clear away old rows that named senders. | For ever. It names nobody. |

## What is not in the database

### The server's log lines

The server's own log is for errors and for what the owner should look at. Its
lines give a conversation's number, and the names of other servers and of push
services that very many people use. They name a member only when that person
fills a community's log, by the first 8 characters of their key. They hold no
account names and no network addresses.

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
  `keyring_answers` and in `blobs`.

### Backups

A backup holds all that is listed above, as it was when the backup was made,
other than the contents of `allowances`, `sent_sums`, `free_tokens`, `spent_tokens` and
`read_passes`. It also holds people's files, sealed as they are on the server,
and the server's settings. It leaves out the key file for the places people
signed in from.

What is deleted on the server stays in a backup made before, until that backup
is deleted. See [Backups](self-hosting.md#backups) for how long they stay and
how to encrypt them.
