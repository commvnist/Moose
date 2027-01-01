// Which server a conversation is on, and moving it to another.

import { useState } from "react";
import { client } from "../session";
import { MoveTo, useMove } from "../ui/MoveTo";
import { Notice } from "../ui/Notice";
import type { HomeScreen } from "../shared/protocol";

/// `MoveConversation` for `conversation`, where there is something to choose:
/// in its details, or, `over` its messages, only while it moves or once that
/// failed.
export function ConversationServer({ conversation: open, waits, over = false }: { conversation: NonNullable<HomeScreen["conversation"]>; waits: Record<string, string>; over?: boolean }) {
  const moving = useMove(open.key);
  const named = open.view?.community?.replicaServers ?? [];
  if (open.gone || open.view?.removed || open.joining || (over && !moving)) return null;
  if (open.moveTo.length + open.homes.length + open.network.length + named.length === 0) return null;
  return (
    <MoveConversation
      over={over}
      conversation={open.key}
      name={open.name}
      host={open.host}
      moveTo={open.moveTo}
      copies={open.homes.length > 0 ? (open.view?.community?.replicasOnHomes ?? null) : null}
      keptAtHome={open.keptAtHome}
      network={open.network}
      named={named}
      waits={waits}
    />
  );
}

/// Which server a conversation is on, and moving it to the home of one of
/// its members, where everyone's app follows it; whether its members'
/// homes keep copies of it (`copies`, null where none could; `keptAtHome`
/// once this account's does), and the servers of its server's network
/// (`network`) besides, those named (`named`) keeping them: any member
/// turns either on or off for all. `waits` says why a move waits.
function MoveConversation({
  over,
  conversation,
  name,
  host,
  moveTo,
  copies,
  keptAtHome,
  network,
  named,
  waits,
}: {
  /// Over the messages, not in the details.
  over: boolean;
  conversation: string;
  name: string;
  host: string;
  moveTo: string[];
  copies: boolean | null;
  keptAtHome: boolean;
  network: string[];
  named: string[];
  /// Why moves under way wait, by the server each goes to.
  waits: Record<string, string>;
}) {
  const moving = useMove(conversation);
  const [asked, setOpen] = useState(false);
  const open = asked || moving !== null;
  const [copying, setBusy] = useState(false);
  const busy = copying || (moving !== null && moving.failed === null);
  const [error, setError] = useState<string | null>(null);
  const setCopies = (on: boolean) => {
    setBusy(true);
    setError(null);
    client
      .request({ op: "setReplicas", key: conversation, on })
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const setNetworkCopies = (on: boolean) => {
    setBusy(true);
    setError(null);
    client
      .request({ op: "setNetworkCopies", key: conversation, on })
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const moves = (
    <MoveTo
      place={conversation}
      name={name}
      what="conversation"
      servers={moveTo}
      disabled={copying}
      waits={waits}
      run={(to) => client.request({ op: "moveConversation", key: conversation, to }).then(() => setOpen(false))}
    />
  );
  return (
    <div className={over ? "banner" : "stack apart"} role="region" aria-label="Conversation's server">
      <p>This conversation is on {host}.</p>
      {copies === true && (
        <div className="row">
          <p>
            {keptAtHome ? "Your home server keeps a copy" : "Its members' home servers keep copies"} of its history, so it can be
            read while {host} is down.
          </p>
          <button disabled={busy} onClick={() => setCopies(false)}>
            Stop keeping copies
          </button>
        </div>
      )}
      {copies === false && (
        <div className="row">
          <p>Its history depends on {host} alone: no member's home server keeps a copy.</p>
          <button disabled={busy} onClick={() => setCopies(true)}>
            Keep copies on members' servers
          </button>
        </div>
      )}
      {named.length > 0 && (
        <div className="row">
          <p>Copies are also kept on {named.join(", ")}.</p>
          <button disabled={busy} onClick={() => setNetworkCopies(false)}>
            Stop keeping copies on the network
          </button>
        </div>
      )}
      {named.length === 0 && network.length > 0 && (
        <div className="row">
          <p>
            {host} is in a network with {network.join(", ")}, which can keep copies of its history.
          </p>
          <button disabled={busy} onClick={() => setNetworkCopies(true)}>
            Keep copies on {host}'s network
          </button>
        </div>
      )}
      {!open && moveTo.length > 0 && (
        <div className="row">
          <button onClick={() => setOpen(true)}>Move it…</button>
        </div>
      )}
      {open && !moving && (
        <p>
          Moving it copies its messages to the new server, then everyone's app follows it there. Do this if {host} is slow or
          unreliable.
        </p>
      )}
      {moving && moves}
      {open && !moving && (
        <div className="row">
          <button disabled={busy} onClick={() => setOpen(false)}>
            Cancel
          </button>
          {moves}
        </div>
      )}
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
    </div>
  );
}
