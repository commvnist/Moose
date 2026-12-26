#!/usr/bin/env node
// Stands in for moose-bot: prints a ready line, a command and a bad
// line, echoes each send it reads as a message, and exits at end of input.
// With --ends it stops at the first thing it is sent.
import { createInterface } from "node:readline";
const print = (o) => process.stdout.write(JSON.stringify(o) + "\n");
print({ type: "ready", member: true, argv: process.argv.slice(2) });
print({ type: "command", channel: 12, channelName: "general", id: 5, sender: "ab", senderName: "Nick", name: "weather", args: "paris" });
process.stdout.write("not json\n");
print({ type: "error", message: "Couldn't reach the server; trying again in 1s." });
if (process.argv.includes("--ends")) process.stdin.once("data", () => process.exit(3));
else createInterface({ input: process.stdin }).on("line", (line) => {
  const op = JSON.parse(line);
  print({ type: "message", channel: op.channel, channelName: "general", id: 6, sender: "cd", senderName: "Weather", text: op.text, bot: true });
}).on("close", () => process.exit(0));
