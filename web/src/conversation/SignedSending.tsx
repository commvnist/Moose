// Signed sending: for a while, texts in a channel go signed in, so the server
// sees who writes there. Over the message field it is said to everyone, what
// was written before it came on waits to be asked about, and whoever
// moderates is told of messages that can't be opened.

import { useEffect, useState, useSyncExternalStore } from "react";
import type { Client } from "../client";
import { act, can, memberWith, type Community } from "../community";
import { TimeoutDialog } from "../Moderate";
import { time } from "../shared/dates";
import { P, rank } from "../shared/permissions";
import type { Channel, Member, View } from "../shared/protocol";
import { UNOPENED_MANY, unopenedIn, type Unopened } from "../shared/unopened";
import { client as session } from "../session";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { orSay } from "../ui/Notice";
import { nameOf } from "../unnamed";

/// The channel whose "Require signed sending" is open, if any.
let asking: number | null = null;
const listeners = new Set<() => void>();
export function askSignedSending(channel: number | null) {
  asking = channel;
  for (const listener of listeners) listener();
}
const subscribe = (changed: () => void) => {
  listeners.add(changed);
  return () => void listeners.delete(changed);
};

const LENGTHS = [
  [1, "1 hour"],
  [8, "8 hours"],
  [24, "24 hours"],
] as const;

/// The one such dialog, beside the app's pages.
export function SignedDialog({ view }: { view: View | null }) {
  const id = useSyncExternalStore(subscribe, () => asking);
  const channel = view?.community?.channels.find((c) => c.id === id);
  return channel?.canManageMessages ? <Require key={channel.id} channel={channel} /> : null;
}

function Require({ channel }: { channel: Channel }) {
  const [hours, setHours] = useState<1 | 8 | 24>(1);
  const close = () => askSignedSending(null);
  return (
    <Dialog title="Require signed sending" onClose={close} start="dialog">
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void act(session, { kind: "signedSending", channel: channel.id, hours });
          close();
        }}
      >
        <p>
          Until then this server sees who writes in #{channel.name}. What was written before stays hidden.
        </p>
        <fieldset className="choice stack">
          <legend>For how long</legend>
          {LENGTHS.map(([length, words]) => (
            <label key={length}>
              <input type="radio" name="signed-hours" checked={hours === length} onChange={() => setHours(length)} />
              <span>{words}</span>
            </label>
          ))}
        </fieldset>
        <FormEnd action="Require" onCancel={close} />
      </form>
    </Dialog>
  );
}

/// Renders again at `until`, and now and then: what is shown here is of a time.
function useClock(until: number, ahead: number) {
  const [, setTick] = useState(0);
  useEffect(() => {
    const again = () => setTick((n) => n + 1);
    const left = (until - ahead) * 1000 - Date.now();
    const end = left > 0 ? setTimeout(again, left + 500) : undefined;
    const slow = setInterval(again, 30_000);
    return () => {
      clearTimeout(end);
      clearInterval(slow);
    };
  }, [until, ahead]);
  return Date.now() / 1000 + ahead;
}

/// Over what is typed in `channel`.
export function SignedSending({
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
  const until = channel.signedUntil ?? 0;
  const now = useClock(until, view?.serverAhead ?? 0);
  const on = until > now;
  const community = view?.community;
  const answer = (send: boolean) =>
    orSay(client.request<{ keys: string[] } | null>({ op: "answerSigned", channel: channel.id, send }).then((back) => back && onKeep(back.keys)));
  return (
    <>
      {on && (
        <div className="notice answered" role="status">
          <span>
            Signed sending is on until {time(until)}. This server sees who writes here.
          </span>
          {channel.canManageMessages && (
            <button type="button" onClick={() => void act(client, { kind: "signedSending", channel: channel.id, hours: 0 })}>
              Turn off
            </button>
          )}
        </div>
      )}
      {channel.signedAsks && (
        <div className="notice answered warning" role="status">
          <span>What you wrote here waits. Sending it now tells this server that you wrote it.</span>
          <button type="button" onClick={() => answer(true)}>
            Send
          </button>
          <button type="button" onClick={() => answer(false)}>
            Keep as draft
          </button>
        </div>
      )}
      {community && channel.canManageMessages && (
        <Flood client={client} channel={channel} community={community} me={view.me} on={on || !!channel.library} seen={unopened ?? []} now={now} />
      )}
    </>
  );
}

/// Many messages that can't be opened: nothing is done by itself.
function Flood({
  client,
  channel,
  community,
  me,
  on,
  seen,
  now,
}: {
  client: Client;
  channel: Channel;
  community: Community;
  me: string;
  /// The server sees who writes here.
  on: boolean;
  seen: Unopened[];
  now: number;
}) {
  const [removing, setRemoving] = useState<number[] | null>(null);
  const [timing, setTiming] = useState<Member | null>(null);
  const { count, by } = unopenedIn(seen, now);
  const all = by.flatMap((b) => b.messages);
  const mayTimeOut = (member: Member) =>
    can(community.permissions, P.timeoutMembers) && !member.owner && member.id !== me && rank(community, me) > rank(community, member.id);
  return (
    <>
      {count >= UNOPENED_MANY && (
        <div className="notice answered warning" role="status">
          <span>{count} messages here can't be opened.</span>
          {!on ? (
            <>
              <span>As a rule, nobody can tell who sent them.</span>
              <button type="button" onClick={() => askSignedSending(channel.id)}>
                Require signed sending…
              </button>
            </>
          ) : (
            by.map(({ member: id, messages }) => {
              const member = memberWith(community, id);
              const who = member ? nameOf(member) : "someone who is no longer here";
              return (
                <div key={id ?? ""} className="by">
                  <span>{id === null ? "Nobody can tell who sent " + messages.length + " of them." : `This server says ${who} sent them.`}</span>
                  <button type="button" onClick={() => setRemoving(messages)}>
                    Remove messages
                  </button>
                  {member && mayTimeOut(member) && (
                    <button type="button" onClick={() => setTiming(member)}>
                      Time out…
                    </button>
                  )}
                </div>
              );
            })
          )}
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
      {timing && <TimeoutDialog client={client} member={timing} name={nameOf(timing)} onClose={() => setTiming(null)} />}
    </>
  );
}
