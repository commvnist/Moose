// Deleting a message: one's own for everyone, or any from this device.

import { useRef } from "react";
import type { Client } from "./client";
import type { ChatMessage } from "./shared/protocol";
import { DISAPPEARED } from "./Disappearing";
import { TrashIcon } from "./icons/index";
import type { Removal } from "./log/MessageRow";
import { Popover } from "./ui/Popover";
import { ask } from "./ui/ask";

/// What deleting does, and what it can't: someone may have the message
/// already. `reports`: where messages can be reported. `tells`: the server
/// learns by it who wrote the message.
const forEveryone = (reports: boolean, tells: boolean) => ({
  title: "Delete this message for everyone?",
  about:
    "You can't undo this. It goes from the server, and from every app once that connects. People may already have read it or kept a copy." +
    (reports ? " If someone reported it, the moderators keep it until they are done." : "") +
    (tells ? " Deleting it now tells the server that you wrote it, which it may not know." : ""),
  act: "Delete",
});

const fromHere = {
  title: "Remove this message from this device?",
  about: "You can't undo this. Everyone else keeps the message, and so do your other devices.",
  act: "Remove",
};

/// Deletes this member's own `m`, at `where` (a community's host or a
/// conversation's key), or (`hide`) takes any off this device, once agreed.
export async function takeBack(client: Client, m: ChatMessage, where: string, hide: boolean) {
  const conversation = where.includes("/") ? where : undefined;
  const community = conversation ? undefined : where;
  const agreed =
    !hide && !conversation && (await client.request<boolean>({ op: "deletingTells", community: where, channel: m.channel, id: m.id }));
  if (!(await ask(hide ? fromHere : forEveryone(!conversation, agreed)))) return;
  await client.request({ op: "deleteMessage", channel: m.channel, community, conversation, id: m.id, hide, agreed });
}

/// The tool that deletes a message; one's own asks how.
export function DeleteButton({
  how,
  open,
  onOpen,
  onRemove,
}: {
  how: Removal | "choose";
  /// The ways to choose from show.
  open: boolean;
  onOpen: (open: boolean) => void;
  onRemove: (how: Removal) => void;
}) {
  const button = useRef<HTMLButtonElement>(null);
  const name = how === "here" ? "Remove from this device" : "Delete message";
  const choose = (way: Removal) => {
    onOpen(false);
    onRemove(way);
  };
  return (
    <>
      <button
        ref={button}
        type="button"
        tabIndex={-1}
        className="icon-button small message-action"
        onClick={() => (how === "choose" ? onOpen(!open) : onRemove(how))}
        aria-label={name}
        aria-expanded={how === "choose" ? open : undefined}
        title={`${name} (Delete)`}
      >
        <TrashIcon size={16} />
      </button>
      {open && how === "choose" && (
        <Popover anchor={button} label="Delete message" onClose={() => onOpen(false)} align="end" className="choices">
          <button type="button" onClick={() => choose("everyone")}>
            Delete for everyone
          </button>
          <button type="button" onClick={() => choose("here")}>
            Remove from this device
          </button>
        </Popover>
      )}
    </>
  );
}

/// In place of a message that is deleted but roots a thread others replied
/// in, or (`waiting`) whose deletion waits for a connection.
export function DeletedRow({
  k,
  id,
  waiting,
  disappeared,
  replies,
  stop,
  onThread,
}: {
  /// The row's name (log/rows.ts `rowKey`).
  k: string;
  id: number;
  waiting: boolean;
  /// Its time was over.
  disappeared?: boolean;
  /// How many replies its thread has, in words; empty for none.
  replies: string;
  /// The one row the Tab key comes to.
  stop: boolean;
  onThread: (id: number) => void;
}) {
  return (
    <div
      className="message unshown"
      data-message={id}
      id={`message-${k}`}
      role="article"
      aria-labelledby={`message-${k}-said`}
      tabIndex={stop ? 0 : -1}
    >
      <div className="body">
        <p className="muted" id={`message-${k}-said`}>
          {waiting ? "Waiting to delete. It goes for everyone once you're online." : disappeared ? DISAPPEARED : "Message deleted"}
        </p>
        {replies && (
          <button type="button" tabIndex={-1} className="link replies" onClick={() => onThread(id)}>
            {replies}
          </button>
        )}
      </div>
    </div>
  );
}
