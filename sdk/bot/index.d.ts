import { EventEmitter } from "node:events";

export interface BotOptions {
  /** The community server's domain, with `:port` if not 443. */
  server: string;
  /** The bot's state folder, made by `moose-bot init` (default ./moose-bot). */
  state?: string;
  /** The moose-bot program (default `moose-bot` on the PATH). */
  command?: string;
  /** Extra arguments for `moose-bot run`, such as ["--forward", url]. */
  args?: string[];
}

export interface Ready { type: "ready"; member: boolean }

/**
 * Why the name may not be that of whoever wrote: somebody else may be using
 * the member's key, nothing confirmed the name yet, or they have a new key and
 * the name is the one from before.
 */
export type SenderDoubt = "maybeSomeoneElse" | "notConfirmed" | "keysChanged";

export interface Message {
  type: "message";
  channel: number;
  channelName: string;
  id: number;
  /** The sender's key in this community, hex: go by this, never by the name. */
  sender: string;
  senderName: string;
  senderDoubt?: SenderDoubt;
  text: string;
  /** Whether the sender is a bot. */
  bot: boolean;
  /** A relayed webhook post's webhook. */
  webhook?: number;
  /**
   * A post of a webhook that was removed, or that can't be told to be one's:
   * not the sender's own words.
   */
  webhookGone?: true;
}

export interface Command {
  type: "command";
  channel: number;
  channelName: string;
  id: number;
  /** The sender's key in this community, hex: go by this, never by the name. */
  sender: string;
  senderName: string;
  senderDoubt?: SenderDoubt;
  name: string;
  args: string;
}

export interface BotError { type: "error"; message: string }

export declare class Bot extends EventEmitter {
  constructor(options: BotOptions);
  on(event: "ready", listener: (e: Ready) => void): this;
  on(event: "message", listener: (e: Message) => void): this;
  on(event: "command", listener: (e: Command) => void): this;
  /** A notice from the program: a reconnect, a forward given up, a bad line. */
  on(event: "warning", listener: (e: BotError) => void): this;
  /** The program couldn't be started. */
  on(event: "error", listener: (e: Error) => void): this;
  on(event: "exit", listener: (code: number | null) => void): this;
  /** Sends `text` in `channel`. */
  send(channel: number, text: string): void;
  /** Answers a command in its channel. */
  reply(command: Command, text: string): void;
  /** Stops the bot once its state is saved; resolves with the exit code, or null if the program could not start. */
  close(): Promise<number | null>;
}
