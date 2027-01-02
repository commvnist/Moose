// Nobody in charge of a community or group was seen lately: neither its owner
// nor two others who can remove members. A server that hides a removal has to
// hide them too, though mostly they are just away. After a week the person is
// asked before something goes where a removed member might still read it, once
// for each channel; whoever chose to be strict is warned after a day, and
// nothing goes at all meanwhile.

import type { Client } from "./client";
import { dayOf } from "./shared/dates";
import type { Channel, Member, View } from "./shared/protocol";
import { shownName } from "./shared/names";
import { Notice, orSay } from "./ui/Notice";

type Of = Pick<NonNullable<View["community"]>, "trust"> & { members: Iterable<Member> };

const ownerOf = ({ members }: Of) => {
  const owner = [...members].find((m) => m.owner);
  return owner ? shownName(owner) : "the owner";
};
const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/// Who wasn't seen, and since when.
function unseen(of: Of): string {
  const { since, moderators } = of.trust!;
  const owner = ownerOf(of);
  return moderators < 2
    ? `${capital(owner)} hasn't been seen since ${dayOf(since)}.`
    : `Neither ${owner} nor two other people who can remove members have been seen since ${dayOf(since)}.`;
}

/// Whether nobody in charge was seen lately, in words for the details of the
/// place; null where they were.
export function awayLately(of: Of | null | undefined): string | null {
  if (!of?.trust || of.trust.level === "fine") return null;
  return `${unseen(of)} Usually they're just away. But if someone was removed since, the server could be hiding it.`;
}

/// Over what is typed in `channel`.
export function OwnerAwayNotice({ client, conversation, channel, community }: { client: Client; conversation?: string; channel: Channel; community: Of | null }) {
  const trust = community?.trust;
  if (!trust) return null;
  const away = channel.ownerAway;
  const back = `until ${ownerOf(community)} is back`;
  if (trust.strict && trust.level !== "fine") {
    return (
      <Notice kind="warning">
        {unseen(community)}
        {away && ` What you write here waits ${back}, as you chose in your settings.`}
      </Notice>
    );
  }
  if (!away?.holds) return null;
  const answer = (send: boolean) => orSay(client.request({ op: "ownerAway", conversation, channel: channel.id, since: trust.since, send }));
  return (
    <div className="notice answered warning" role="status">
      <span>
        {away.waits ? (
          `What you wrote here waits ${back}.`
        ) : (
          <>
            <strong>{unseen(community)}</strong> If someone was removed since, they might still read this and what you write here this week.
          </>
        )}
      </span>
      <button type="button" onClick={() => answer(true)}>
        Send anyway
      </button>
      {!away.waits && (
        <button type="button" onClick={() => answer(false)}>
          Send when {ownerOf(community)} is back
        </button>
      )}
    </div>
  );
}
