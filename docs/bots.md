# Bots and webhooks

A community can have **bots**, programs that read and post in the channels
its admins pick, and **webhooks**, URLs other services post messages to.
Both keep the community end-to-end encrypted: a bot is a member with keys
of its own, kept on the machine that runs it, and a webhook's posts are
encrypted by a member's app or a bot before anyone reads them in the app.

Your server's operator turns both on with `MOOSE_BOTS=true`
([self-hosting.md](self-hosting.md#bots-and-webhooks)); until then the
settings below are refused.

## What a bot can and can't do

- It reads and sends only in the channels an admin grants it, whatever its
  roles. It can be granted View Channel, Send Messages, Read Message
  History, Attach Files and Embed Links there, and only what the admin
  adding it holds in that channel.
- It holds no other permission: it can't manage the community, invite,
  kick, delete messages or join calls, direct messages or group
  conversations.
- Everyone sees it is a bot: its messages carry a Bot badge, and each
  channel's header lists the bots that can read it.
- Commands typed for it (`/weather paris`) are sealed to the bot: other
  members see that a command was used for it, not which or its arguments.
- Adding, changing and removing a bot are signed entries in the
  community's log, listed in the audit log. A removed bot stops reading at
  once and can't come back as a person.

## Running a bot

For Linux on x86-64, each release has the program ready:
`moose-bot-linux-amd64` on the
[releases page](https://github.com/commvnist/Moose/releases)
([checking it](releases.md#checking-an-app-you-downloaded)). Save it as
`moose-bot` and make it executable (`chmod +x moose-bot`). Elsewhere, build
it from this repository (`cargo build --release -p moose-bot`; it is
`target/release/moose-bot`). Then:

```sh
moose-bot init --name Weather          # its keys, in ./moose-bot
moose-bot card --command "weather: Today's forecast"
```

`card` prints a code. In the community, an admin with "Manage community"
opens **Community settings > Bots**, presses **Add bot…**, pastes the code,
presses **Read card**, picks the channels and presses **Add** with the bot's name. Then run it:

```sh
moose-bot run --server chat.example.com
```

It prints each message and command in its channels. The `./moose-bot`
folder holds the bot's private keys and encryption state, readable only by
you: back it up, and don't share it. It is saved before the bot sends
anything that changes it, so the bot can be stopped at any moment.

For a private server, put the link its owner gives you
(`https://chat.example.com/<...>/`) in a file and add `--door <file>` once.
The bot keeps it in its folder and hears of a new one while the old one
still works. The link is a secret: don't pass it on the command line, where
other users of the machine can read it.

The bot hands on what is said in a channel from when it first reads
there. Messages sent while it was stopped are handed on when it starts
again: the newest 50 in each channel, without replies in threads. A
message counts as handed on once its line is printed and, with
`--forward`, once its POST has landed or was given up. A bot stopped before
that hands it on again when it starts: its `id` tells repeats apart.
Where the server was put back to a backup, a message may be stored again
under another `id`. The bot knows it for the same one and doesn't hand it on
a second time.

A bot runs at the server it was started with and doesn't follow a
community that moves to another server: once it moved, what the bot sends
there is refused, as the community's webhooks are (410, below).

### From code

- **JSON lines:** `moose-bot run --json` prints one JSON object per line
  and reads lines such as `{"op":"send","channel":12,"text":"Hello"}` to
  send. Each line it prints is `{"type":"ready","member":true}`,
  `{"type":"message","channel":…,"channelName":…,"id":…,"sender":…,"senderName":…,"text":…,"bot":false}`
  (with `"webhook":<id>` for a relayed webhook post, or
  `"webhookGone":true` where that webhook was removed or can't be told:
  neither is the sender's own words, and with `"senderDoubt"` where it isn't
  certain who the sender is, below),
  `{"type":"command","channel":…,"channelName":…,"id":…,"sender":…,"senderName":…,"name":…,"args":…}`,
  or `{"type":"error","message":…}` for a notice such as a reconnect,
  that its state couldn't be saved, which it tries again, or that posts wait in
  a channel which the server opened to people against the community's rules.
  Ending its input stops it, once its state is saved.

  Go by `sender`, never by `senderName`: anyone can call themselves what they
  like, two members can have one name, and it changes when they change it.
  `sender` is the member's key in this community, and stays until they change
  their keys. `senderDoubt`, in messages and commands, says why the name may not
  be that of whoever wrote: `"maybeSomeoneElse"` (somebody else may be using the
  member's key: do nothing for them that you wouldn't do for a stranger),
  `"notConfirmed"` (nothing confirmed the name yet) or `"keysChanged"` (they have
  a new key, and the name is the one from before). It isn't there where nothing
  is in doubt. Where nothing gives a name, `senderName` is empty.
- **JavaScript or TypeScript:** the [`@moose/bot`](../sdk/bot) package
  runs the program for you and gives these as events.
- **Rust:** the `moose-bot` crate's `run` function is the same loop.
- **Any HTTP service:** `--forward https://example.com/hook` POSTs each
  message and command as JSON, signed with the header
  `X-Moose-Signature: sha256=<hex>`, the HMAC-SHA256 of the body keyed
  with the 32 bytes `moose-bot forward-secret` prints as hex (decode the
  hex first). Check it before trusting
  a body. A POST that fails is tried again after 1, 3 and 9 seconds, then
  dropped. Answers go back through `--json`'s input.

The bot reconnects by itself after a dropped connection: after 1 second,
then waiting twice as long each time, up to 30 seconds. If it can't go on, the
program ends with a code other than 0, also while its input is held open: have
a service manager start it again.

## Posting from a script or a monitoring tool

`moose-bot post` sends one message and ends:

```sh
moose-bot post --server chat.example.com --channel alerts "Disk almost full"
df -h | moose-bot post --server chat.example.com --channel alerts
moose-bot post --server chat.example.com --channel alerts --file report.txt
```

It ends with 0 once the server has taken the message. Otherwise it ends with
another code and says why on standard error: a channel the bot can't read, no
right to send there, a message too long, or a server it couldn't reach. It
gives up after 60 seconds (`--timeout <seconds>` changes that) and doesn't try
that message again later; have your script do so if it matters. `--channel`
takes the channel's name, or its id where two have one name. A text that
begins with `--` goes on standard input.

Make a bot for this as [above](#running-a-bot) and grant it Send Messages in
the channels it posts to. `--state <dir>` names its folder, and `--door <file>`
is for a private server, as for `run`. One folder serves one program at a time:
`post` waits for another `post` to end, but can't use the folder of a bot that
is running. Send through that bot's `--json` input, or make a second bot.

Don't run the bot on the machine your Moose server is on. A bot holds the keys
of the channels it reads, so whoever has root where it runs can read what those
channels hold, and on the server's machine that would undo the encryption.

Some services can only call a web address. Put a small program beside the bot
that takes the call and hands the text on, for example:

```python
import http.server, os, subprocess

SECRET = os.environ["HOOK_SECRET"]  # long and random; part of the address

class Hook(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get("content-length", 0))
        if self.path != "/" + SECRET or not 0 < length <= 4000:
            self.send_error(404)
            return
        posted = subprocess.run(
            ["moose-bot", "post", "--server", "chat.example.com",
             "--channel", "alerts"],
            input=self.rfile.read(length))
        self.send_response(204 if posted.returncode == 0 else 502)
        self.end_headers()

http.server.HTTPServer(("127.0.0.1", 8090), Hook).serve_forever()
```

It posts the request's body as it comes; take the field you want out of it
first where the service sends JSON. Put it behind a proxy that serves HTTPS.

## Webhooks

A member with Manage channels and Send messages in a channel opens
**Community settings > Webhooks**, names the webhook and picks its channel,
and copies its URL, which is shown only then. Anyone with the URL can
post:

```sh
curl -X POST -H 'content-type: application/json' \
  -d '{"content":"Deploy finished"}' https://chat.example.com/v1/hooks/12/<token>
```

Slack's `{"text": "..."}` works too. The server answers 204 when it took
the post, 400 for an empty or malformed body or one over 4,000
characters, 404 for an unknown webhook, a wrong token or a webhook whose
maker is banned, 413 for a body over 16 KiB, 410 once the community moved
to another server (webhooks don't follow a move; posts still waiting then
are deleted after a day), and 429 (with `Retry-After`) past 10 posts in a
burst or 30 a minute, while 100 posts wait, or after 60 posts a minute from
one network that name no webhook (others there keep posting). In a community
that isn't the server's own (one that moved there), a webhook that names a bot
answers 503, since bots don't go there: make a new one that names none. The
server also answers 503 while it can't read a community the webhook may be in.

The post waits on the server, unencrypted, until a member's app that may
send in the channel is online and encrypts it into the channel, shown
under the webhook's name with "relayed by" that member. Name a bot as the
webhook's encrypter instead, and only that bot relays it. A post nobody
relays within a day is deleted. **New URL** replaces the URL (the old one
stops working at once), and makes whoever chose it the webhook's maker, so
it also starts one again that stopped with a ban; **Delete** ends the
webhook, and its waiting posts are deleted within the hour.
