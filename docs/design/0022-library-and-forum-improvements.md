# Library channels, better forums, and what communities still lack

- Status: built (approved 2027-01-01); not yet released. [What came out otherwise](#what-came-out-otherwise) and [what it can't do](#what-it-cant-do) are at the end
- Approvers: project owner
- Builds on: [0010](0010-pins-threads-and-forum-channels.md) (threads, forums, pins), "Attachments" in [0001](0001-architecture-services-and-ux.md), record [0006](../adr/0006-reducing-what-servers-can-see.md)

## What this is for

Communities need a place for files that last: installers, builds, zips and bundles with version numbers and notes, as a GitHub release has, and documents that get revised. Today a file can only hang on a chat message and scrolls away with it. Forums work, but lack what people expect of one. Everything stays end-to-end encrypted.

The work is six parts. Each is useful by itself and can be released by itself.

| Part | What people get | Waits for |
|---|---|---|
| 1. Large files | Uploads that resume, downloads that don't fill memory | nothing |
| 2. Library | Releases and versioned documents | 1 |
| 3. Forum | Title edits, pinned posts, close and solved, tags, sorting | nothing |
| 4. Notifications | Channel levels and followed threads count while the app is closed too | nothing; better after 2 and 3 |
| 5. Polls, then events | Polls in any channel; an events list | nothing |
| 6. Fair use | Limits on how much one person sends, and signed sending for a channel in trouble | nothing |

Not part of this: download links for people outside the community, editing documents inside Moose, comparing versions, folders within a library, comments under a release, anonymous polls, and publishing by bots (a good next step once part 2 is out).

## Part 2, the library, as people see it

It comes first here because it decides what part 1 must do.

**Create channel** offers **Library** beside Text, Forum and Voice, and asks who can publish. Nobody but administrators can until roles are picked. Making one takes Manage roles too, as without it nobody could be kept from publishing.

```
 downloads                                  [ New item ]
 Releases
   Moose Tools        latest 2.3.0 · 1 Jan · 3 files
   Theme pack         latest 1.1   · 12 Dec · 1 file
 Documents
   House rules.pdf    version 4 · Erin · yesterday
   Brand guide.docx   version 2 · Bea  · 3 Dec

 Moose Tools                                [ New release ]
   2.4.0-beta   pre-release · 2 Jan
   2.3.0        latest · 1 Jan · notes
       tools-setup.exe   84 MB   [ Download ]
       tools.deb         61 MB   [ Download ]
   2.2.1        withdrawn: crashes at start
```

- **Releases and documents are the same thing underneath,** an item with versions, listed apart. A release has a version name its publisher types ("2.3.0"), notes and as many files as the server's owner allows, 100 unless changed. A document has one file for each version, numbered 1, 2, 3 by the app, and a line on what changed.
- **Latest** is the newest version that is neither a pre-release nor withdrawn. Order is by when it was published, not by reading version names.
- **New version of a document:** "Upload new version", or drop a file on the document. If two people start from the same version, both uploads are kept and the app says so; nothing is overwritten.
- **An item's name and description** can be changed by whoever made it, and by nobody else, as with any message. Its kind stays. The list shows the new name without the item being opened.
- **Withdraw** keeps a version listed, with the reason, and offers its files only behind a warning. Its publisher can undo it, which makes the version count for "Latest" again. **Delete** removes it and its files for good. However many files it has, that is one deletion, or one log entry by a moderator.
- **Files can be added** to a release later, such as a build that finished late. They come as an addition beside the version, whose own list never changes. A published file is never swapped: that takes a new version.
- **Everyone who can see the channel can download.** Versions from before someone joined need Read message history, as with messages.
- **Somebody else's version or item can be reported** to the moderators, as a message can, by the same people. As in a chat, what is reported is what shows now: the newest edit where there is one. The report shows what that message itself says, as its author signed it: for a version its number or name, notes and the names, sizes and SHA-256 of its files, and for an item its name and description. An edit carries the words and no files, and a report of one says so. Files added later, and files listed in a file of their own, aren't in a report; the item's page, which opens from it, shows them. The moderator can delete a version from the report, with its edit, once the version is on their device. An item is deleted from its page, once it has no versions.
- **Each file shows** its size, who published it and its SHA-256, which can be copied.

### Who may do what

No new permission is added.

| To | It takes |
|---|---|
| See and download | View channels; for older versions also Read message history |
| Create items, publish versions | Send messages and Attach files in that channel |
| Change notes, withdraw and undo it, delete | being its publisher |
| Change an item's name and description | being its maker |
| Delete anyone's version, or item once it has no versions | Manage messages |

Someone else's notes can't be edited, as no one's messages can. A former publisher's versions stay.

### How it is built

Approaches considered:

1. **A flag on text channels, as forums have (chosen).** An item is a top-level message and each version is a message in its thread. Encryption, history for new members, paging, copies on other servers and deletion then work as they do for forums.
2. **Entries in the community's signed log.** One agreed order, but the server could read names and versions unless each were sealed, and every release would lengthen the log that every member's app replays.
3. **A file store with its own encryption.** The freest design, and a second key system to write, review and recover. Not justified by what is asked for.

Approach 1's cost: the server learns which messages are versions of one item, how many there are, and the padded sizes of their files. It learns the same of a forum today, and with release sets, below, also which files are one version's.

**Messages.** All of this is sealed, in `Text`:

- `LibraryItem`: release or document. Its name is the message's title, as a forum post's is; the body is its description.
- `LibraryVersion`: pre-release or not, its files with the SHA-256 of each, and for a document its number and the version it was made from. A release's version name is the title; the body is its notes.
- `LibraryAddition`: a version, and files added to it later.
- `Edit` gains the title, pre-release, and withdrawn with its reason. An edit says all it may change, so the newest one counts alone.

**Seeing the newest version in the list.** Versions are in an item's thread, which a list doesn't load. So a message that changes what its thread's root shows in a list is sent marked as one (`headline`), and a list asks for those of all items it shows at once. A forum needs the same for changed titles, tags and closed posts. The server learns which messages these are, not what they change.

**Release sets.** A chat message carries 10 files at most, and that stays. A version's files are instead held by the server as one set:

1. The app opens a set for an item, signed in. The server gives it a random id.
2. Each upload names the set. The server counts them, and refuses one over the limit.
3. The version's message names the set. In one step all its files hang on that message, or none do.

The list of files, with names and keys, is sealed in the message, or where it is too long for one, in a sealed file of the same set. So nobody sees half a release, and it is deleted as one. A publication cut off shows its publisher "Unfinished: continue or delete". It can go on only on the device that began it, which alone has the keys of what is already up. Someone may have 3 unfinished sets; one left alone for a day, or a week old, is cleared.

Considered instead: several hidden messages of 10 files each before the version's. That needs nothing new of the server, but the server then can't know what belongs together: it can't keep a limit, and apps have to piece together what was cut off or half deleted.

What this tells the server: exactly which files are one version's, and how many. It could mostly guess that from who published, when and in which thread. Servers that keep copies learn it too. Names, notes, version names and contents stay sealed.

**How many files.** `MOOSE_MAX_RELEASE_FILES`, 100 by default, set by the server's owner, kept by the server, and told to apps so that they say so before anything is uploaded. Files added later count too. Lowering it hides nothing already published. It bounds one release: who may publish can open another, which shows as another. What protects the server is its space, the libraries' share of it and the upload allowance. Apps also show 1,000 at most whatever a server lets through, so that a dishonest one can't have them gather files without end.

**Who was allowed to.** An app can't tell whether someone could publish at the time they did, only whether they can now. Versions by someone who can't now stay, and say "can't publish here now" beside the name: that is what a former publisher looks like, and also a message a dishonest server let through.

**Persistence.** The log says which channels are libraries, so the server leaves their messages out of the community's message retention, and apps send there without a disappearing-message timer. Three places change: `expire` and the timer check (`disappear_here`) in `delivery.rs`, and `text_lasting` in the client engine.

**Space.** Library files count toward `MOOSE_MEDIA_MAX_GB`. A library could fill it and stop people sending pictures, so library uploads are refused once libraries hold half of it, or once all files fill three quarters. One file can't be larger than that half either, whatever the setting says. Your server's page shows its owner what libraries use. Backups and network copies hold these files too, which the hosting guide must say.

**Who uploaded.** Files in a community are normally uploaded without the server knowing by whom, paid with one anonymous token for each MiB. A 2 GB file would take 2,000. Library uploads and versions are sent signed in instead: **the server learns which member publishes**, though not what. The README's "What servers see" says so.

## Part 1, large files

Today's default limit is 100 MB. These stand in the way of more:

| Today | Change |
|---|---|
| The app holds the whole sealed download in memory before opening it | Open each 64 KiB chunk as it arrives and write it to disk |
| An upload is one request; cut off, it starts over | Send pieces of 16 MB. The server keeps what came and says where to go on |
| An upload's token works for an hour | It lasts while pieces arrive, 22 hours at most, as a file in a chat must be sent within 23 |
| About 1 GB an hour for each person | Library uploads get an allowance of their own: four of the largest files an hour |
| A server copying a community reads each file into memory, within 60 seconds | Write to disk as it comes, resume, and time out only when nothing arrives |

- **Only large files take the new ways.** Up to 16 MB goes up in one piece, and up to 50 MB is opened in memory, as today.
- **A limit of its own:** `MOOSE_MAX_LIBRARY_FILE_MB`, 2,000 by default. Chat keeps `MOOSE_MAX_FILE_MB`.
- **The server already answers range requests,** and files are already sealed in separate chunks. The file format doesn't change.
- **Saving.** The desktop app and Chromium browsers write straight to the file the person picks. Other browsers write to the browser's private storage first, then hand the file over and delete the copy an hour or more later, as a page can't tell when the download has ended. They need the space twice until then, and say so where the browser gives too little. Android writes pieces already. The desktop app refuses the needed browser permission today, so that is opened for the app's own pages alone.
- **A file counts as saved only once its last chunk has opened.** Anything cut short or altered is deleted, with an error.
- **Never seal changed bytes under the same key.** Each chunk's nonce is its number, so resuming with a file that changed would expose both versions. An upload resumes only from the same file, held open by the app. After a restart, or if the file changed, it starts again with a new key.

Part 1 begins with a short trial of saving 2 GB in Chromium, Firefox, WebKit, Electron and Android. Done on 1 January 2027 on Linux: 2 GB were saved whole in Chromium, Electron and Firefox, with no more than about 100 MB of added memory in the page for it, or 160 MB in Electron. The WebKit build tried gave a page 1,000 MB of storage, so 2 GB failed there and 900 MB worked. Safari itself, Windows, macOS and Android weren't tried.

## Part 3, the forum

| Feature | How it works | Cost |
|---|---|---|
| Edit a post's title | `Edit` gains a title; automod judges it as it does a new one | small |
| Pin posts to the top | The channel's pin list exists; the forum shows those posts first | small |
| Sort by newest post | The server can list posts that way already | small |
| Close and solved | A sealed state message from the post's author or someone with Manage messages | medium |
| Tags | Up to 20 for each forum, set with Manage channels, their names sealed as channel names are; up to 5 on a post | medium |

Limits that follow from encryption:

- **Closing is kept by the apps, not the server,** which can't read that a post is closed. Apps offer no reply box and hide later replies, except moderators'.
- **Filtering by tag happens on the device.** It pages through the forum until it has enough posts, and says when older ones weren't looked at.

## Part 4, notifications

Levels for each channel, mutes and followed threads exist, and hold while the app is connected. With the app closed the server sends the wake-ups, and it knows the community's level alone. The channel menu says so today: "While the app is closed, you are notified as in {community}."

So the server must be told, and that sentence goes. Library items can be followed as threads can. `SetWake` gains a list of channels with their levels and a list of followed threads, at most 200 of each. **The server then learns which channels and threads a device chose a level for or follows.** A thread followed only because somebody wrote in it is not told: coming just after a sealed message, that would say who sent it. Its replies notify with the app closed once the person turned that on for the thread. In a library, whose server knows who publishes, such items are told. The notification settings say so.

## Part 5, polls and events

**Polls.** A question with 2 to 10 options, one choice or several, and an optional end. The poll and each vote are sealed messages, and devices count them, as they do reactions. Members can see who voted for what. The app says so before the first vote.

**Events.** A title, time, place or voice channel, and who is coming. Two things need their own design first: how a device finds events that are far back in history, and reminders with the app closed, since the server can't read when an event starts. Only polls are planned here.

## Part 6, fair use

Who writes in a community is hidden from its server (record 0006). That stays the default. It also means that the server can't help where somebody misuses a channel, so two things are added.

**Limits by number.** A member may send 600 texts an hour in a community, and a new member 200: one who joined less than a day ago and has no role. A long text counts as several, and one that changes how a post or item is listed as five. New members may mention fewer people. The limits are counted as the app fetches its sending tokens, which it does signed in already, so **counting tells the server nothing new**. A text over the limit waits and goes by itself. It goes signed in, so the server sees who sent that one.

**Signed sending for a while.** Somebody with Manage messages can require it in one channel for 1, 8 or 24 hours. Texts there then go over the signed-in connection, as in slow mode. Messages that can't be opened then have a sender the moderators can act on.

- **The server learns who writes in that channel, when, for that time alone.** It doesn't learn what they write, nor who wrote anything before. It forgets who sent a message 7 days later, and other servers are never told. Whoever runs it can have noted the sender meanwhile, and can often tell more by the time and the network address, as for any message.
- The same 7 days holds for every other text an app sends signed in to a channel with neither slow mode nor a library: one over the limit, or one the server gave no token for. Before, the server kept that sender for good. Slow mode, libraries, pins, bots and webhook posts keep it as before.
- While it is on the server takes sealed only deletions of one's own, and gives out no tokens for texts there. A text sent sealed and refused goes signed in, and is stored once.
- A takeover, or a server that goes onward, doesn't turn it on again: it is off until somebody asks.
- Everybody in the channel sees that it is on and until when; the list of changes says who turned it on. A message already waiting asks before it goes: **Send**, or **Keep as draft**. An edit or reaction kept back so is given up.
- Files chosen while it is on are uploaded signed in at once, so the server sees who chose them, also where the message is then not sent.
- Whoever moderates is told once 10 messages of the last 10 minutes can't be opened, and can then remove them, and time out whom the server says sent them.
- Only a member's signed entry turns it on. A server can't, and an app that is asked for it without one says so.
- What the server says about a sender is its word alone, and the app puts it that way.

Considered instead:

| Way | Why not |
|---|---|
| A lasting means to trace every sender | Everybody would give up their privacy, always, for the sake of a few |
| Signed sending everywhere | The same |
| The server reads or scans messages | Ends the encryption. Word rules stay in the apps |
| The server turns signed sending on by itself | A dishonest one could then find out who writes whenever it likes |

Left for later: a mark by which a ban follows an account to a new key. It would tell a community which home server each member uses, and needs a design of its own. Invites and approval of new members serve until then.

## Order of work

Each step is one reviewable change with its tests.

1. **Trial** of saving 2 GB on each platform. Thrown away afterwards.
2. **Server: uploads in pieces,** the new limit and allowance. Tests: cut off and resumed, two writers at once, wrong offset, expiry, sweep.
3. **App: uploads in pieces and downloads to disk,** for large files in any channel. Tests: a broken connection, an altered chunk, a full disk, a file that changed, and memory staying flat on a large file.
4. **Server: large files between servers.** Tests: a copy interrupted and resumed, a slow server.
5. **Server: release sets.** Tests: published whole or not at all, one file over the limit, two at once, left alone, deleted as one, copied to another server.
6. **Log and server: library channels,** kept from retention and timers, with their share of the space. Tests: an old version survives retention, while chat beside it expires.
7. **Engine: items, versions, additions and edits.** Tests: files added by someone else are refused, a list too long for a message, deleting a version frees its files.
8. **Web: the library,** for desktop and phone widths, by keyboard, and in search. Browser test: two members publish, update, withdraw and download, byte for byte.
9. **Forum, small:** title edits, pinned posts, sorting.
10. **Forum, medium:** closed and solved, then tags.
11. **Notifications** with the app closed: channel levels and followed threads.
12. **Fair use:** the limits by number first, before the forum's changes, then signed sending. Tests: the limits hold sealed and signed in alike, no message is lost as signed sending comes on or ends, and a server that asks for it by itself is named.
13. **Polls.**

Releases fall naturally after steps 4, 8, 10, 11, 12 and 13. Steps 9 and 10 touch little that 2 to 8 do and can go alongside them.

Steps 6, 7, 10, 12 and 13 change what reads other people's data, so they also need the `fuzz` check; 3 needs `desktop` and `android`, and 2 and 6 need `install` if settings or the installer change. Decision records [0022](../adr/0022-libraries-are-channels-published-to-signed-in.md) and [0023](../adr/0023-signed-sending-for-a-while.md) record what was settled.

Until 1.0.0 every device is assumed to run the newest version, so nothing here carries compatibility code. Fields are still only added, and migrations only new ones.

## What came out otherwise

- **Making a library takes Manage roles** as well as Manage channels. Without it nobody could be kept from publishing there.
- **An item is deleted only once it has no versions.** Versions are deleted one by one.
- **Added while building:** an item's name and description can be changed by its maker, a withdrawal can be undone, and versions and items can be reported.
- **Closed and notifications:** a thread followed only because somebody wrote in it is not told to the server, outside libraries (part 4).
- **A text over the sending limit goes signed in** once it goes, and the server keeps its sender for 7 days. So it does for every ordinary text sent signed in where neither slow mode nor a library asks who sent it ([record 0023](../adr/0023-signed-sending-for-a-while.md)).
- **Release files don't count toward the 20 uploads** someone may have waiting to be sent. Their set has limits of its own.
- **Large files between servers take turns:** a server that sends slowly gives up its place to others and goes on later from where it stood.
- **Library files are published byte for byte** as chosen, so that their SHA-256 is the publisher's. Hidden data in a photo or document stays in it.
- **A poll can't be edited,** and a new forum post can't be one. Polls work in its thread.

## What it can't do

- The list of an item's versions comes from the server. A device doesn't rebuild it from what it kept, so versions show once the server has answered.
- A vote on a message of older pages that a device hasn't loaded can be missing from its count. The app says so where it can tell.
- A change of tags made while editing a post is lost if the editor is left before saving. Text and title are kept.
- "Keep as draft" gives a waiting message's words back, not its files.
- A publication that broke off goes on only on the device that began it.
- A report of a version doesn't hold files added later, or those listed in a file of their own.
- Bots can't publish to a library.
- With the app closed, the server can't tell a reaction, an edit or a vote from a message, so in a followed thread, or a channel set to all messages, one can wake the device.
- Saving 2 GB isn't tried in Safari itself, or on Windows, macOS or Android.
- A version published just before its server failed, which the one that takes over doesn't have, has to be published again: its files went with that server.

## Checked

- Deleting an account leaves what it published, and the server keeps who published it.

## Decisions of the owner (2027-01-01: as recommended)

1. **May the server learn who publishes?** Recommended: yes. The alternative is thousands of tokens for each large file.
2. **Is 2 GB the right limit for one file?** The server needs room for every version kept, and again in backups.
3. **May whoever has Manage messages turn on signed sending,** or only Manage channels? Recommended: Manage messages, as it is moderators who are there when it is needed.
4. **Is the order right?** The forum's small fixes could go first, as they need none of the rest.
