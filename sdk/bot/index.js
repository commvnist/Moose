// Runs `moose-bot run --json` and turns its JSON lines into events.
// The program holds the bot's keys and does all the encryption; this
// package only passes messages to and from it.
import { spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { createInterface } from "node:readline";

export class Bot extends EventEmitter {
  #child;
  #exited;

  constructor({ server, state = "moose-bot", command = "moose-bot", args = [] }) {
    super();
    if (!server) throw new TypeError("server is required");
    this.#child = spawn(command, ["run", "--json", "--server", server, "--state", state, ...args], {
      stdio: ["pipe", "pipe", "inherit"],
    });
    this.#exited = new Promise((resolve) => {
      this.#child.on("exit", (code) => {
        this.emit("exit", code);
        resolve(code);
      });
      this.#child.on("error", (error) => {
        // A program that never started has no exit to wait for.
        if (this.#child.pid === undefined) resolve(null);
        this.emit("error", error);
      });
    });
    // Sending to a program that just ended: "exit" tells of that, and an
    // unheard error here would end the Node process.
    this.#child.stdin.on("error", () => {});
    createInterface({ input: this.#child.stdout }).on("line", (line) => {
      let event;
      try {
        event = JSON.parse(line);
      } catch {
        this.emit("warning", { type: "error", message: `moose-bot printed a line that isn't JSON: ${line}` });
        return;
      }
      if (typeof event?.type !== "string") return;
      // The program's notices (a reconnect, a forward given up) are
      // warnings: an unheard "error" event would end the Node process.
      this.emit(event.type === "error" ? "warning" : event.type, event);
    });
  }

  send(channel, text) {
    this.#child.stdin.write(JSON.stringify({ op: "send", channel, text }) + "\n");
  }

  reply(command, text) {
    this.send(command.channel, text);
  }

  // Ending its input makes moose-bot save its state and exit.
  close() {
    this.#child.stdin.end();
    return this.#exited;
  }
}
