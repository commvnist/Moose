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
- **Updates at night.** New versions install themselves only if you turn that
  on. They are checked against the release key like any other; whoever has
  that key could then reach such servers without anyone typing a command.
- **A removed device** still knows the account's keys until its owner uses
  "Change keys".
- **A suspended account, or a device removed from an account that has had more
  than 100 removed,** could with a changed app still send for up to two hours.
  Removing the person from the community ends that at once.
- **An unsaved recovery key** can be read on the unlocked device that made it
  for 30 days. After that only the password or passkey opens the copy there.
  Someone with the files of that device, if it isn't locked, can then guess at
  the password, slowed down by the server; whoever runs the server can guess
  without a limit.
- **Friends who can give an account back** can take it, if most of them work
  with whoever runs its server. Whoever runs the server can do so alone where
  most of these friends use its website or have weak passwords there. A server
  that also keeps their chats can hide it. Whoever runs the server and one
  friend who was told the code can give the returning person a false account;
  comparing safety numbers with another friend shows it. A stolen device that
  is still signed in can stop such a request, and remove the friends after 7 days if
  the person is signed in nowhere else. The reasons are in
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
  one. What a coder writes into the picture or the sound itself, such as its own
  name, stays, as does the mark of an MP4's kind, which some makers have their
  own of. What older apps send isn't changed.
- **A bot's posts** wait without a word in a channel that a server let people
  into against the community's rules. Members' apps say so to people.
- **Anyone with an account** can learn from the refusal of a push address
  whether a name exists in the server's own network, for a few names a minute.
- **A member with a changed app** can keep names or statuses from showing for
  others, or claim another person's device as theirs so that it isn't let in.
  They read nothing by it, and it ends once they are removed.
