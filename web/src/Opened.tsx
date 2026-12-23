// A channel somebody opened to others against the community's rules, which
// a server that keeps them refuses. What is written there waits, until this
// person sends it anyway or someone who may sets who sees the channel.

import type { Client } from "./client";
import type { Channel } from "./protocol";

/// Over what is typed in `channel`; `onAccess` for those who may set who
/// sees it.
export function OpenedNotice({ client, channel, nameOf, onAccess }: { client: Client; channel: Channel; nameOf: (id: string) => string; onAccess?: () => void }) {
  const opened = channel.opened;
  if (!opened) return null;
  const seen = opened.seen.map(nameOf);
  const more = opened.count - seen.length;
  const who = more > 0 ? [...seen, `${more} more`] : seen;
  const them = who.length > 1 ? `${who.slice(0, -1).join(", ")} and ${who.at(-1)}` : who[0];
  return (
    <div className="notice answered warning" role="status">
      <span>
        <strong>
          <bdi>{nameOf(opened.by)}</bdi> opened #<bdi>{channel.name}</bdi> to people who couldn't see it, without the right to.
        </strong>{" "}
        What you write here waits, so they don't get to read it.{" "}
        {them && (
          <>
            <bdi>{them}</bdi> can see it now.{" "}
          </>
        )}
        {opened.everyone && "Everyone who joins will see it too. "}
        {onAccess ? "Take out everyone who shouldn't see it, or send anyway." : "Ask whoever runs this community to check who can see the channel, or send anyway."}
      </span>
      {onAccess && (
        <button type="button" onClick={onAccess}>
          Who can see it…
        </button>
      )}
      <button type="button" onClick={() => void client.request({ op: "sendAnyway", channel: channel.id, entry: opened.entry })}>
        Send anyway
      </button>
    </div>
  );
}
