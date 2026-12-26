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
- **Updates at night.** Servers installed since 0.16.0 install new versions by
  themselves unless their owner said no; older ones only if it was turned on.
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
- **When you speak in a call.** Up to 0.15.2, the moments at which a voice's
  packets left differed slightly with sound and silence: by less than a tenth
  of a millisecond on average, which a test that knew when there was sound
  found in 19 of 30 one-minute calls. Since 0.16.0 a steady clock lets them go,
  and the same test finds no more than chance would. That was measured with
  computer voices, music and noise between two browsers on one computer, which
  was kept busy for a moment in each call, not on phones, in Safari or over a
  real network.
- **A removed device** still knows the account's keys until its owner uses
  "Change keys".
- **Someone with your unlocked device,** if it was on your account for 30
  days, can ask for a new password. It counts after three days, unless you
  sign in anywhere or cancel it, on that device or another. Each of them says
  so. Remove a lost device at once, or sign in anywhere with your password.
- **A suspended account, or a device removed from an account that has had more
  than 100 removed,** could with a changed app still send for up to an hour and
  five minutes. Removing the person from the community ends that at once.
- **"Was this you?"** is answered for all your devices by any one that was on
  the account before that sign-in, also by one in a thief's hands.
- **"No friend requests from strangers"** only hides them. Such a request still
  reaches your home server, and may wake your devices.
- **An unsaved recovery key** can be read on the unlocked device that made it
  for 30 days. After that only the password or passkey opens the copy there.
  Someone with the files of that device, if it isn't locked, can then guess at
  the password, slowed down by the server; whoever runs the server can guess
  without a limit.
- **Friends who can give an account back** can take it, if most of them agree:
  at once together with whoever runs its server, else after 7 days if nobody
  stops it. One of them can't, nor whoever hears the code. Whoever runs the
  server can do so alone where the person asks for the account on its website,
  as a false page could show the code of another device: ask from the app for
  a computer or Android. So can they where most of these friends use its
  website or have weak passwords there, and so can whoever runs another server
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
  except in the desktop app, which clears them where there is room.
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
  own of. What older apps send isn't changed.
- **Whoever has you type a code** from their screen into "Link a device", or
  into the page that signs in an app with your passkey, gets into your account.
  The code shows that nobody stands between the two devices, not whose they
  are. Type one only from a device of yours, and only if you just started that
  there.
- **A bot's posts** wait without a word in a channel that a server let people
  into against the community's rules. Members' apps say so to people.
- **Anyone with an account** can learn from the refusal of a push address
  whether a name exists in the server's own network, for a few names a minute.
- **A member with a changed app** can hold up names or statuses for others for
  up to an hour at a time, or new names for up to three days where nobody has the
  key to the old ones. They can have a channel's encryption start anew several times an
  hour. They can also claim another person's device as theirs, so that it isn't
  let in, but only one that the server hasn't seen that person use, such as that
  of somebody invited to a conversation from another server. They read nothing by
  it, and it ends once they are removed. Apps of 0.17.0 and before can be held up
  for longer.
- **A device that may only read a channel** and can't follow a change of its
  encryption asks to be let in anew. The server sees that it asks.
