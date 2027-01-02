# Security policy

## Reporting a vulnerability

Report a vulnerability privately, through GitHub's private vulnerability
reporting: open
[a new security advisory](https://github.com/commvnist/Moose/security/advisories/new)
(the repository's **Security** tab, **Report a vulnerability**). Only the
maintainers see it. Please don't open a public issue, pull request or
discussion for it.

Say what is affected (the server, the web app, the desktop or Android app,
the installer, a release file), the version or commit, and how to
reproduce it. A proof of concept against your own server is welcome;
please don't test against servers other people run.

The fix is worked on in the advisory's private fork, and the advisory is
published with the release that fixes it, crediting you unless you'd
rather not be named.

## What is supported

Fixes go into a new release; only the newest one is supported. A self-hosted
server gets it with `sudo moose update`
([docs/self-hosting.md](docs/self-hosting.md#updating)). Releases are signed,
and the update refuses one that isn't, that was changed, or that is older
than what has run there. What that protects against and what it doesn't is in
[docs/self-hosting.md](docs/self-hosting.md#checking-what-you-run), and how
to check a release by hand in [docs/releases.md](docs/releases.md).

The project has reviewed its own security. Fixes are listed under
Security in [CHANGELOG.md](CHANGELOG.md).

## Known limits

These are known and need no report. Others that matter to members are in the
README under [What Moose can't do](README.md#what-moose-cant-do), and what a
server sees is under [Security model](README.md#security-model).

- **Backups on another machine.** Whoever takes over your server gets the key
  for the copies on another machine. With it they can fill that disk and add
  false backups there, but not read, change or delete what is there.
- **Updates at night.** Servers install new versions by themselves unless their
  owner said no; those installed before 0.16.0 only if it was turned on.
  Each is checked against the release key like any other, and waits 3 days from
  when the server first saw it, 1 if it is marked urgent. Whoever has that key
  and the page with the releases could reach such servers without anyone typing
  a command, unless the release is taken back before.
- **The owner's buttons.** Whoever takes over the server's program can have the
  machine make a backup, 4 a day, and install the next signed version in the
  coming night instead of after its wait, also where updates at night are off.
  With the release key as well, that would be a version of their own, which has
  the whole machine. Turning the buttons off ends this
  ([self-hosting](docs/self-hosting.md#what-the-app-tells-you)).
- **Updates of the apps.** They install themselves only if a person turns that
  on, on Android and in the desktop app. Whoever has the release key and the
  page with the releases could then reach computers with it, on Windows once the
  person agrees to that version, no sooner than three days after a release, or
  one if it is called urgent
  ([record 0019](docs/adr/0019-updates-that-install-themselves.md)). An Android
  phone takes no such app: Android and Moose both want the key of the app's
  certificate as well, which is another one.
- **A hidden removal.** A server that hides from somebody that a member was
  removed, and hides everybody who knows of it too, lets that member go on
  reading what they write in groups and private channels. After 7 days without
  the owner or two moderators the app asks before it sends. Whoever sends
  anyway does so for a week, then it asks again; "Don't send while nobody in
  charge is around" stops it there
  ([record 0017](docs/adr/0017-asking-while-nobody-in-charge-is-seen.md)).
- **A home server that gives a false key for someone** is found out by the
  apps of those who share a community or conversation with that person, knew
  them as a friend before or have their friend link. It isn't found out where
  it lies to one person about somebody they share no place with, or lied to
  everyone from the start and the person is known by lookups there alone.
  The app can also warn though all is honest, where a friend changed their
  keys, moved, and their old server is gone for good.
  Compare safety numbers, or use a friend link
  ([record 0016](docs/adr/0016-finding-swapped-keys.md)).
- **Who is behind a name in a community.** The name of a member whose home is
  another server is certain only once their app has tied their key there to who
  they are, and this device has read something they wrote with it. Until then
  it says "(not confirmed yet)", and they can't be verified there.
- **"(may be someone else)"** means that more than one person was seen under a
  member's key. It ends when they change their keys or, where that leaves their
  key there as it is, when they leave and join again with a new invite.
- **Whoever always appears offline** and writes only where not every member can
  see stays unconfirmed, as confirming them would tell the others that they are
  there. A block of who they are doesn't find them there.
- **Somebody you blocked who uses a changed app** can stay unconfirmed for
  good, and is then never matched with the block. Block that member there, on
  their card. That block goes on as they change their keys, until they join
  again under a new one: block them again then.
- **While somebody appears offline,** their app still writes some things into
  the community's log, with the time: changed devices, keys, name or address,
  and after a server failed what was lost, such as a removal. For a member from
  before 0.18 the server may also guess that the text just before the entry
  that ties their key is theirs. It doesn't learn what the text says.
  While a server is out of reach for 15 minutes or more, their app leaves a
  report of that every 5 minutes, signed and dated, with the server whose copy
  it reads. If another server takes over, every member can see the reports that
  this rests on. The app may sign the takeover itself, in a conversation or
  where they may manage the server, and in a conversation also a move to a
  nearer server.
- **Whoever stole a member's key** from before 0.18, or that of a member whose
  tie was lost with a failed server, can tie it to themselves first. The
  member's app then tells them, and changing their keys ends it.
- **When you speak in a call.** A steady clock lets a voice's packets go, so
  that sound and silence look alike. A test that knew when there was sound
  found it no more often than chance would. That was measured with
  computer voices, music and noise between two browsers on one computer, which
  was kept busy for a moment in each call, not on phones, in Safari or over a
  real network.
- **Someone in a call with a changed app** hears what everybody in it hears, and
  can pass it on. They can keep others from hearing them. They can't keep others
  from hearing each other: each device gives its key to each other one directly.
  Only when they or one of their devices lose the right to be in the call does
  everybody change keys at once, and may miss a moment.
  They can make it take longer until somebody who comes in is heard: in
  simulated calls of 40 with three such devices, on a network that had just
  failed, two of 300 took more than 5 seconds.
  With the help of the call server they could send sound as another, while that
  person is in the call and for up to 6 minutes after.
- **The call server** can play back what somebody said in a call in that
  person's name, while they are in it and for up to 6 minutes after. What it
  plays can be about 11 minutes old, and up to about 17 where that person's
  device had no steady connection to its server. It can also hold back
  anybody's sound.
- **A community's server that keeps a removal from your app** keeps the removed
  person hearing your calls, as it does with what you write, until another
  member's message shows your app that something is missing. Without a connection
  to the server your app hears of no removal either: whoever hears you then goes
  on doing so until it is connected again, or for up to about 11 minutes.
- **Whoever seizes a device in a call, reads its memory and has recorded the
  call** can open up to 11 minutes of it from before that, and up to about 17 of
  somebody whose device had no steady connection to its server, also of what
  people said who have left since.
- **A removed device** still knows the account's keys until its owner uses
  "Change keys".
- **Someone with your unlocked device,** if it was on your account for 30
  days, can ask for a new password. It counts after three days, unless you
  sign in anywhere or cancel it, on that device or another. Each of them says
  so. Remove a lost device at once, or sign in anywhere with your passkey, or
  your password and account code.
- **Suspending more than six times in an hour,** each time for itself: what the
  seventh could send without a name ends with the next time there is room,
  within an hour. Banning the person from the community ends it at once.
- **A server that lies** can tell one member sooner than the others that
  earlier permits to send are over, for up to five minutes at a time and six
  times an hour, and so know which texts of those minutes are theirs. Apps warn
  only of more than that.
- **"Was this you?"** is answered for all your devices by any one that was on
  the account before that sign-in, also by one in a thief's hands.
- **"No friend requests from strangers"** only hides them. Such a request still
  reaches your home server, and may wake your devices.
- **An unsaved recovery key** can be read on the unlocked device that made it
  for 30 days. After that only the password or passkey opens the copy there.
  Someone with the files of that device, if it isn't locked, can then guess at
  the password, slowed down by the server, and together with whoever runs the
  server without a limit, as such a device also holds the account code.
- **A password is as strong as its account code** against whoever has only the
  server or a copy of its data: each guess would have to hold both. Who signs
  in on the server's website gives that page both, so the code helps only
  those who use the app.
- **Friends who can give an account back** can take it, if most of them agree:
  at once together with whoever runs its server, else after 7 days if nobody
  stops it. One of them can't, nor whoever hears the code. Whoever runs the
  server can do so alone where the person asks for the account on its website,
  as a false page could show the code of another device: ask from the app for
  a computer or Android. So can they where most of these friends use its
  website, and so can whoever runs another server
  that most of them use, after 7 days. A server that also keeps their chats
  can hide it. Any server can keep friends from helping. Whoever runs the
  server, together with somebody who knows the code, can give the returning
  person a false account; comparing safety numbers with another friend shows
  it. A stolen device that is still signed in can stop such a request, and
  remove the friends after 7 days if the person is signed in nowhere else. A
  request can be stopped for 7 days at least. Once enough friends passed on
  their parts, whoever asked may have the recovery key, and every device says
  so until that key is replaced, which takes the old one. While a server is
  very busy, many timed requests could show whether an account has such
  friends, though not who they are. The reasons are in
  [record 0014](docs/adr/0014-getting-back-in-through-friends.md).
- **Keys on Windows, macOS and in browsers** lie beside what they open, unless
  the person sets a lock. On Android and Linux the system keeps them by itself,
  once the app has seen that the account's password opens them too. After
  a lock is set, traces of the old key can stay in the files for a while,
  except in the desktop app, which clears them where there is room, but for the
  copy it may have kept after a damage (next point).
- **The desktop app's copy after a damage.** Before it mends what a full disk
  left, it keeps a copy, sealed as the storage was at that moment. It can hold
  old keys and messages deleted since. A PIN or password set later doesn't
  protect it, and remote wipe doesn't reach it. Without a lock or the system's
  key storage, whoever gets the folder can open it. The settings of the device's
  lock say so and delete it if you want. It goes by itself 30 days after the
  account was read again, and when you sign out, but stays where nobody opens
  the account ([hosting guide](docs/self-hosting.md)).
- **Hidden data in files,** such as who wrote a document, is sent along to
  everyone in the chat. The server can't read it. The apps remove it, unless the
  sender unticks that, from photos (JPEG, PNG, WebP, GIF, HEIC, AVIF, TIFF, JPEG
  XL), videos (MP4, MOV, WebM, MKV) and sound (MP3, M4A, AAC, WAV, FLAC, and Ogg
  with Opus, Vorbis or Theora) before they are sealed. PDF, Office and raw camera
  files and other videos are sent as they are, with a note to the sender; ZIP files and all others without
  one. An MP3 or FLAC with both a title and an artist keeps these, its album,
  track number and cover, written into a tag made anew, unless its sender chose
  "Remove hidden data from songs too": the first of each, up to its line's end and 150
  letters, the cover a JPEG or PNG without its own notes and colour profile, and
  an album named by a day not at all. The cover isn't drawn to see that it is a
  picture: words somebody hid where its colours belong stay. A song whose name or
  tags read like a recorder's keeps nothing, which is a guess by its words. A
  song also goes by its own file name, and every other cleaned file by a name that
  says only what it is. A colour profile in a JPEG, PNG, WebP, HEIC,
  AVIF, TIFF, GIF or film is written anew with only the numbers its colours are
  worked out from, or goes where it can't be read; those numbers, where somebody
  measured a monitor of their own, can still tell that two pictures were made on
  the same one. The profile of a JPEG XL stays whole, with the name of what it was
  made for: it is packed into the picture itself. In an MP3 put together from
  several, a short note, or one without words, can stay right before the place
  where the next one starts, if that one doesn't say how long it is. A
  sender can also let one file that can't be cleaned go as it is, under its own
  name; the others are still cleaned. What a coder writes into the picture or the sound itself, such as its own
  name, stays, as does the mark of an MP4's kind, which some makers have their
  own of.
- **Whoever has you type a code** from their screen into "Link a device", or
  into the page that signs in an app with your passkey, gets into your account.
  The code shows that nobody stands between the two devices, not whose they
  are. Type one only from a device of yours, and only if you just started that
  there.
- **A bot's posts** wait without a word in a channel that a server let people
  into against the community's rules. Members' apps say so to people.
- **Anyone with an account** can learn from the refusal of a push address
  whether a name exists in the server's own network, for a few names a minute.
- **How large a message is.** Each has the same room for who wrote it, so its
  size tells the server only how much was said. A short one usually takes 2,087
  bytes. From about 60 to 310 letters on it takes 4,135 or more, by how large
  the last change to the community was; after a large one even the shortest
  does ([record 0006](docs/adr/0006-reducing-what-servers-can-see.md)).
- **A server put back to a backup** may lack removals made since. Apps that
  know of them give them back. If the server has gone on without them, such an
  app says so, also what was done there since by whoever may not, and sends
  nothing there until its user goes on. Whoever was removed can then read along
  until removed again. Members who never saw the removal can't tell.
  In the time until the apps gave it back, or where their takeover is the first
  the old server hears of, somebody removed meanwhile may also be able to send a
  conversation or community from there to a server of theirs. After a restore,
  have a member who manages it open the app at once, and look at which server it
  is on.
- **Copies on other servers.** One that wasn't reached for more than 180 days
  can bring back messages deleted meanwhile, as servers remember a deletion for
  that long. A dishonest server that took a community over can withhold a
  message from the copies too, but can't write one in a member's name.
- **A member with a changed app** can hold up names or statuses for others for
  up to an hour at a time, or new names for up to three days where nobody has
  the key to the old ones. They can have a channel's encryption start anew, as
  often as the server lets one person, which is less in channels of more than
  40 devices. That delays what others write, usually by seconds, in large
  channels sometimes by minutes, and what was written meanwhile can stay
  unreadable for some until an app that has its key is open. They can also
  claim another person's device as theirs, so that it isn't let in, but only
  one that the server hasn't seen that person use, such as that of somebody
  invited to a conversation from another server. They read nothing by it, and
  it ends once they are removed.
- **Until 1 February 2027** apps still read messages in the history without the
  mark that ties each to one wording, as 0.17.2 wrote none. Until then a member
  with a changed app could store one that shows different words to different
  people who read it there.
- **A device that may only read a channel** and can't follow a change of its
  encryption asks to be let in anew. The server sees that it asks.
- **What is left of an account on a full disk.** When an account leaves a
  device, Moose deletes it with its keys, and tries again where the device
  refuses. Once the keys are gone, what is left shows only where a message was,
  when it was sent and how large it is, and which places were muted, but not
  what was said. Until then the app doesn't open the account, but its files are
  still there.
