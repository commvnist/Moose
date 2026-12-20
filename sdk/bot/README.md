# @comvoip/bot

Write a Hemstow bot in JavaScript or TypeScript. The package runs the
`comvoip-bot` program, which holds the bot's keys and does all the
encryption, and passes messages to and from it as events. It has no
dependencies.

Build the program from this repository (`cargo build --release -p
comvoip-bot`, then put `target/release/comvoip-bot` on your PATH), and set
the bot up once:

```sh
comvoip-bot init --name Weather
comvoip-bot card --command "weather: Today's forecast"
```

An admin pastes the printed code in Community settings > Bots and picks the
channels the bot may read. Then:

```js
import { Bot } from "@comvoip/bot";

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
