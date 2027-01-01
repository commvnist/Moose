// A channel somebody let people into who shouldn't see it by the community's
// rules, which a server that keeps them refuses. What is written there
// waits, and this person's voice doesn't go to them, until they go on anyway
// or someone who may sets who sees the channel.

import { createContext } from "react";
import type { Client } from "./client";
import type { Channel } from "./shared/protocol";
import { orSay } from "./ui/Notice";

/// The community around a call's bar, for what the bar says of its channels.
/// `access` opens who sees a channel, for those who may set that, and
/// `remove` what removes a member, for those who may.
export interface Around {
  where: string;
  channels: Channel[];
  me: string | undefined;
  nameOf: (id: string) => string;
  access?: (channel: number) => void;
  remove?: (member: string) => void;
}

/// What puts `channel` right, for those who may: who sees it, or removing
/// whoever joined against the rules.
export function remedyOf(channel: Channel, { me, nameOf, access, remove }: Pick<Around, "me" | "nameOf" | "access" | "remove">) {
  const { joined, seen } = channel.opened!;
  if (!joined) return access && { does: "Who can see it…", act: () => access(channel.id) };
  const first = seen.find((id) => id !== me);
  return remove && first ? { does: `Remove ${nameOf(first)}…`, act: () => remove(first) } : undefined;
}

export const CallAround = createContext<Around | null>(null);

const listed = (names: string[]) => (names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : (names[0] ?? ""));

/// Who let whom into `channel`, and what to do about it; `may`: this person
/// may put it right.
export function OpenedWords({ channel, me, nameOf, may }: { channel: Channel; me: string | undefined; nameOf: (id: string) => string; may: boolean }) {
  const { by, seen, count, everyone, joined } = channel.opened!;
  const call = channel.kind === "voice";
  // Of those let in, the reader needn't be told of themselves.
  const others = seen.filter((id) => id !== me);
  const more = count - seen.length;
  const them = listed([...others.map(nameOf), ...(more > 0 ? [`${more} more`] : [])]);
  const mine = by === me;
  const author = <bdi>{mine ? "You" : nameOf(by)}</bdi>;
  const anyway = call ? "let them hear you" : "send anyway";
  const waits = call ? "Your voice doesn't go to them. " : "What you write here waits, so they don't get to read it. ";
  if (joined && them) {
    const besides = others.filter((id) => id !== by).length + more;
    // `by` and why are known of the first alone.
    const how = others.length + more > 1 ? "joined against the rules, the first of them by an invite" : "joined by an invite";
    return (
      <>
        <strong>
          {joined === "banned" && (
            <>
              <bdi>{them}</bdi> {how} of <bdi>{nameOf(by)}</bdi>, who is banned.
            </>
          )}
          {joined === "timedOut" && (
            <>
              <bdi>{them}</bdi> {how} that {mine ? "you" : author} made while timed out.
            </>
          )}
          {joined === "themselves" && (
            <>
              {author} was timed out, left and joined again before that ended.
              {besides > 0 && ` ${besides} more joined against the rules.`}
            </>
          )}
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
/// sees it, `onRemove` for those who may remove a member.
export function OpenedNotice({
  client,
  channel,
  me,
  nameOf,
  onAccess,
  onRemove,
}: {
  client: Client;
  channel: Channel;
  me: string | undefined;
  nameOf: (id: string) => string;
  onAccess?: () => void;
  onRemove?: (member: string) => void;
}) {
  if (!channel.opened) return null;
  const remedy = remedyOf(channel, { me, nameOf, access: onAccess, remove: onRemove });
  return (
    <div className="notice answered warning" role="status">
      <span>
        <OpenedWords channel={channel} me={me} nameOf={nameOf} may={!!remedy} />
      </span>
      {remedy && (
        <button type="button" onClick={remedy.act}>
          {remedy.does}
        </button>
      )}
      <button type="button" onClick={() => orSay(goOnAnyway(client, channel))}>
        Send anyway
      </button>
    </div>
  );
}
