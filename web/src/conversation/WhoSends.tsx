// What is said over the message field of who sends: the server asks to see who
// wrote what waits here, or messages came that can't be opened, which whoever
// moderates is told.

import { useEffect, useState } from "react";
import type { Client } from "../client";
import type { Channel, View } from "../shared/protocol";
import { UNOPENED_MANY, unopenedIn, type Unopened } from "../shared/unopened";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { orSay } from "../ui/Notice";

/// Over what is typed in `channel`.
export function WhoSends({
  client,
  channel,
  view,
  unopened,
  onKeep,
}: {
  client: Client;
  channel: Channel;
  view: View | null;
  unopened: Unopened[] | undefined;
  /// Takes back the messages of `keys`, which waited.
  onKeep: (keys: string[]) => void;
}) {
  const answer = (send: boolean) =>
    orSay(client.request<{ keys: string[] } | null>({ op: "answerSigned", channel: channel.id, send }).then((back) => back && onKeep(back.keys)));
  return (
    <>
      {channel.signedAsks && (
        <div className="notice answered warning" role="status">
          <span>This server wants to see who writes here, and slow mode is off. What you wrote waits: sending it tells this server that you wrote it.</span>
          <button type="button" onClick={() => answer(true)}>
            Send
          </button>
          <button type="button" onClick={() => answer(false)}>
            Keep as draft
          </button>
        </div>
      )}
      {channel.canManageMessages && <Flood client={client} channel={channel} ahead={view?.serverAhead ?? 0} seen={unopened ?? []} />}
    </>
  );
}

/// Many messages that can't be opened: nothing is done by itself.
function Flood({ client, channel, ahead, seen }: { client: Client; channel: Channel; ahead: number; seen: Unopened[] }) {
  const [removing, setRemoving] = useState<number[] | null>(null);
  // Renders again now and then: only the last minutes count.
  const [, setTick] = useState(0);
  useEffect(() => {
    const slow = setInterval(() => setTick((n) => n + 1), 30_000);
    return () => clearInterval(slow);
  }, []);
  const all = unopenedIn(seen, Date.now() / 1000 + ahead);
  return (
    <>
      {all.length >= UNOPENED_MANY && (
        <div className="notice answered warning" role="status">
          <span>
            {all.length} messages here can't be opened. Nobody can tell who sent them.
            {channel.slowmode === 0 && " Slow mode limits how many each person sends."}
          </span>
          <button type="button" onClick={() => setRemoving(all)}>
            Remove messages
          </button>
        </div>
      )}
      {removing && (
        <Dialog title={`Remove ${removing.length} messages?`} onClose={() => setRemoving(null)}>
          <p>They go for everyone, and can't be brought back.</p>
          <FormEnd
            action="Remove"
            danger
            onCancel={() => setRemoving(null)}
            onAction={() => {
              // Those gone meanwhile are passed over.
              const messages = removing.filter((id) => all.includes(id));
              orSay(client.request({ op: "removeUnopened", channel: channel.id, messages }));
              setRemoving(null);
            }}
          />
        </Dialog>
      )}
    </>
  );
}
