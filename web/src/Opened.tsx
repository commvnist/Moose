// A channel somebody let people into who shouldn't see it by the community's
// rules, which a server that keeps them refuses. What is written there
// waits, and its call goes on without this person, until they go on anyway
// or someone who may sets who sees the channel.

import { createContext } from "react";
import type { Client } from "./client";
import type { Channel } from "./protocol";

/// The community around a call's bar, for what the bar says of its channels.
/// `access` opens who sees a channel, for those who may set that.
export interface Around {
  where: string;
  channels: Channel[];
  me: string | undefined;
  nameOf: (id: string) => string;
  access?: (channel: number) => void;
}

export const CallAround = createContext<Around | null>(null);

const listed = (names: string[]) => (names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : (names[0] ?? ""));

/// Who let whom into `channel`, and what to do about it; `may`: this person
/// may set who sees it.
export function OpenedWords({ channel, me, nameOf, may }: { channel: Channel; me: string | undefined; nameOf: (id: string) => string; may: boolean }) {
  const { by, seen, count, everyone, byInvite } = channel.opened!;
  const call = channel.kind === "voice";
  // Of those let in, the reader needn't be told of themselves.
  const others = seen.filter((id) => id !== me);
  const more = count - seen.length;
  const them = listed([...others.map(nameOf), ...(more > 0 ? [`${more} more`] : [])]);
  const mine = by === me;
  const author = <bdi>{mine ? "You" : nameOf(by)}</bdi>;
  const anyway = call ? "join anyway" : "send anyway";
  const waits = call ? "You left, so they don't hear you. " : "What you write here waits, so they don't get to read it. ";
  if (byInvite && them) {
    return (
      <>
        <strong>
          <bdi>{them}</bdi> joined by an invite of <bdi>{nameOf(by)}</bdi>, who is banned.
        </strong>{" "}
        {waits}
        {may ? "Remove " : "Ask whoever runs this community to remove "}
        <bdi>{them}</bdi>, or {anyway}.
      </>
    );
  }
  return (
    <>
      <strong>
        {author} let people into {!call && "#"}
        <bdi>{channel.name}</bdi>, a channel {mine ? "you" : author} {seen.includes(by) ? "couldn't" : "can't"} see.
      </strong>{" "}
      {waits}
      {them && (
        <>
          <bdi>{them}</bdi> can see it now.{" "}
        </>
      )}
      {everyone && `Everyone who joins will see it${them ? " too" : ""}. `}
      {may
        ? `${them ? "Take out everyone who shouldn't see it" : "Check who can see it"}, or ${anyway}.`
        : `Ask whoever runs this community to check who can see the channel, or ${anyway}.`}
    </>
  );
}

/// Has the engine go on in `channel` with those its notice names.
export const goOnAnyway = (client: Client, channel: Channel) => client.request({ op: "sendAnyway", channel: channel.id, entry: channel.opened!.entry });

/// Over what is typed in `channel`; `onAccess` for those who may set who
/// sees it.
export function OpenedNotice({
  client,
  channel,
  me,
  nameOf,
  onAccess,
}: {
  client: Client;
  channel: Channel;
  me: string | undefined;
  nameOf: (id: string) => string;
  onAccess?: () => void;
}) {
  if (!channel.opened) return null;
  return (
    <div className="notice answered warning" role="status">
      <span>
        <OpenedWords channel={channel} me={me} nameOf={nameOf} may={!!onAccess} />
      </span>
      {onAccess && (
        <button type="button" onClick={onAccess}>
          Who can see it…
        </button>
      )}
      <button type="button" onClick={() => void goOnAnyway(client, channel)}>
        Send anyway
      </button>
    </div>
  );
}
