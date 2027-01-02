// A community's channels as listed, and one this device is no longer in.

import { memo } from "react";
import { NameHere } from "../NamesAnew";
import { client } from "../session";
import { ask } from "../ui/ask";
import { Centered, Logo } from "../ui/Card";
import { Told, orSay } from "../ui/Notice";
import { ForumIcon, HashIcon, LibraryIcon } from "../icons/index";
import { MutedMark, placeRow } from "../PlaceMenu";
import { serverName } from "../shared/links";
import type { Channel, Screen, ServerTab } from "../shared/protocol";
import { Count } from "../counts";

/// Channels the member can see, grouped by category; a category with
/// nothing visible in it shows only to those who can add channels to it.
export function sortedChannels(
  channels: Channel[],
  categories: { id: number; name: string; position: number }[],
  showEmpty: boolean,
) {
  const groups: { id: number | null; name: string | null; channels: Channel[] }[] = [];
  const visible = channels.filter((c) => c.canView).sort((a, b) => a.position - b.position || a.id - b.id);
  const loose = visible.filter((c) => c.category === null || !categories.some((k) => k.id === c.category));
  if (loose.length) groups.push({ id: null, name: null, channels: loose });
  for (const k of [...categories].sort((a, b) => a.position - b.position || a.id - b.id)) {
    const inside = visible.filter((c) => c.category === k.id);
    if (inside.length || showEmpty) groups.push({ id: k.id, name: k.name, channels: inside });
  }
  return groups;
}

/// A text channel's row. It is given what it shows as plain values, so that a
/// message somewhere draws none of a large community's other rows again.
export const TextChannel = memo(function TextChannel({
  id,
  name,
  forum,
  library = false,
  host,
  community,
  active,
  unread,
  says,
  mentions,
  muted,
  onShow,
}: {
  id: number;
  name: string;
  forum: boolean;
  library?: boolean;
  host: string;
  /// The community's name.
  community: string;
  active: boolean;
  unread: boolean;
  /// What is unread in it, in words; "" for nothing.
  says: string;
  mentions: number;
  muted: boolean;
  onShow: (id: number) => void;
}) {
  return (
    <button
      className={`channel${active ? " active" : ""}${unread ? " unread" : ""}${muted ? " quiet" : ""}`}
      onClick={() => onShow(id)}
      {...placeRow({ kind: "channel", where: host, channel: id, name, community })}
      aria-current={active ? "page" : undefined}
    >
      <span className="sigil" aria-hidden="true">
        {library ? <LibraryIcon size={16} /> : forum ? <ForumIcon size={16} /> : <HashIcon size={16} />}
      </span>
      <span className="channel-name">
        <NameHere name={name} />
      </span>
      {forum && <span className="visually-hidden"> (forum)</span>}
      {library && <span className="visually-hidden"> (library)</span>}
      {says && (
        <>
          <span className="visually-hidden">{says}</span>
          <Count n={mentions} />
        </>
      )}
      {muted && (
        <>
          <span className="visually-hidden">, muted</span>
          <MutedMark />
        </>
      )}
    </button>
  );
});

/// Why this account isn't in the community shown, and how to come back.
export function OutOfCommunity({
  screen,
  tab,
  onJoin,
}: {
  screen: Screen;
  tab: ServerTab;
  onJoin: () => void;
}) {
  const name = screen.view?.community?.name;
  const about = {
    left: "You left this community. You can come back with an invite link.",
    removed: "You were removed from this community. To come back, ask someone in it for an invite link.",
    banned: "You were banned from this community. No invite link works until someone who manages it lifts the ban.",
    out: "You're out of this community. To come back, ask someone in it for an invite link.",
    waiting:
      "Open Moose on a device where you're in this community, and it opens here too. If you have no such device any more, ask someone there for a new invite link.",
    never: "To join it, ask someone in it for an invite link.",
  };
  const title = tab.out === "waiting" ? `${serverName(screen.host)} is waiting for its key` : tab.out === "never" ? `You're not in ${serverName(screen.host)}'s community` : `You're no longer in ${name ?? `${serverName(screen.host)}'s community`}`;
  return (
    <Centered>
      <Logo />
      <h1>{title}</h1>
      <p className="muted">{about[tab.out!]}</p>
      <Told notice={screen.notice} />
      <div className="row">
        {!tab.home && <RemoveServer host={screen.host} name={name ?? serverName(screen.host)} />}
        {tab.out !== "banned" && (
          <button className="primary" onClick={onJoin}>
            Use an invite link…
          </button>
        )}
      </div>
    </Centered>
  );
}

/// Takes a server that isn't the account's home off the list of every device.
export function RemoveServer({ host, name }: { host: string; name: string }) {
  return (
    <button
      className="danger"
      onClick={async () => {
        const yes = await ask({
          title: `Remove ${name} from your servers?`,
          about: "The messages your devices kept of it are deleted.",
          act: "Remove",
        });
        if (yes) orSay(client.request({ op: "forget", host }));
      }}
    >
      Remove from your servers
    </button>
  );
}
