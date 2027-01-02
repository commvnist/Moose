# @moose/bot

Write a Moose bot in JavaScript or TypeScript. The package runs the
`moose-bot` program, which holds the bot's keys and does all the
encryption, and passes messages to and from it as events. It has no
dependencies.

Put the program on your PATH: on Linux for x86-64 take
`moose-bot-linux-amd64` from a release ([docs/bots.md](../../docs/bots.md#running-a-bot)),
elsewhere build it from this repository (`cargo build --release -p
moose-bot`). Then set the bot up once:

```sh
moose-bot init --name Weather
moose-bot card --command "weather: Today's forecast"
```

An admin pastes the printed code in Community settings > Bots and picks the
channels the bot may read. Then:

```js
import { Bot } from "@moose/bot";

const bot = new Bot({ server: "chat.example.com" });
bot.on("command", (c) => {
  if (c.name === "weather") bot.reply(c, `Sunny in ${c.args || "town"}`);
});
bot.on("message", (m) => console.log(`#${m.channelName} ${m.senderName}: ${m.text}`));
bot.on("warning", (e) => console.error(e.message)); // reconnects and the like
bot.on("error", (e) => console.error(e)); // the program couldn't start
```

`close()` stops the bot once its state is saved. See
[docs/bots.md](../../docs/bots.md) for what bots can and can't do.
