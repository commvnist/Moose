// A channel somebody opened to others against the community's rules, which
// a server that keeps them refuses. What is written there waits, until this
// person sends it anyway or someone who may sets who sees the channel.

import type { Client } from "./client";
import type { Channel } from "./protocol";

/// Over what is typed in `channel`; `onAccess` for those who may set who
/// sees it.
export function OpenedNotice({ client, channel, by, onAccess }: { client: Client; channel: Channel; by: string; onAccess?: () => void }) {
  const opened = channel.opened;
  if (!opened) return null;
  return (
    <div className="notice answered warning" role="status">
      <span>
        <strong>
          <bdi>{by}</bdi> opened #<bdi>{channel.name}</bdi> to people who couldn't see it, without the right to.
        </strong>{" "}
        What you write here waits, so they don't get to read it.{" "}
        {onAccess ? "Take out whoever shouldn't see it, or send anyway." : "Ask whoever runs this community to check who can see the channel, or send anyway."}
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
