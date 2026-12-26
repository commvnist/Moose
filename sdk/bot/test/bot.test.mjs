import { test } from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { fileURLToPath } from "node:url";
import { Bot } from "../index.js";

const fake = fileURLToPath(new URL("./fake-bot.mjs", import.meta.url));

test("a command arrives as an event, a reply goes out as a send line, and close ends the program", async (t) => {
  const bot = new Bot({ server: "chat.example", state: "s", command: fake });
  // A failed assertion still stops the program.
  t.after(() => bot.close());
  // No "error" listener: a notice must not end the process.
  const warnings = [];
  bot.on("warning", (e) => warnings.push(e));
  const ready = once(bot, "ready");
  const command = once(bot, "command");
  const [r] = await ready;
  assert.deepEqual(r.argv, ["run", "--json", "--server", "chat.example", "--state", "s"]);
  const [c] = await command;
  assert.equal(c.name, "weather");
  const answered = once(bot, "message");
  bot.reply(c, "Sunny");
  const [m] = await answered;
  assert.deepEqual([m.channel, m.text], [12, "Sunny"]);
  assert.equal(await bot.close(), 0);
  assert.equal(warnings.length, 2);
});

test("close ends a bot whose program could not start", { timeout: 5000 }, async () => {
  const bot = new Bot({ server: "chat.example", command: `${fake}-missing` });
  await once(bot, "error");
  assert.equal(await bot.close(), null);
});

test("sending while the program ends doesn't end the bot's own process", { timeout: 5000 }, async () => {
  const bot = new Bot({ server: "chat.example", command: fake, args: ["--ends"] });
  const ended = once(bot, "exit");
  // More than a pipe holds, so that some of it is still under way then.
  bot.on("ready", () => bot.send(12, "x".repeat(1_000_000)));
  assert.deepEqual(await ended, [3]);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(await bot.close(), 3);
});
