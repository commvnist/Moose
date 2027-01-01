// The rail of servers.

import { client } from "../session";
import { orSay } from "../ui/Notice";
import { HomeIcon, PlusIcon, SettingsIcon } from "../icons/index";
import { RailFoot } from "../Status";
import { placeRow } from "../PlaceMenu";
import { openSettings } from "../settingsState";
import { serverName } from "../shared/links";
import type { Screen, ServerTab } from "../shared/protocol";
import { Count, plural } from "../counts";

function initials(name: string): string {
  const words = name.split(/[\s.]+/).filter(Boolean);
  return (words.length > 1 ? words[0][0] + words[1][0] : name.slice(0, 2)).toUpperCase();
}

/// Something is new; where it can be counted, a count stands instead.
const NewsDot = () => <span className="dot" aria-hidden="true" />;

export function ServerRail({ screen, onAdd }: { screen: Screen; onAdd: () => void }) {
  const waiting = screen.home?.conversations.reduce((n, c) => n + (c.unread && !c.muted ? c.count : 0), 0) ?? 0;
  return (
    <nav className="rail" aria-label="Servers">
      <button
        className={screen.atHome ? "server home active" : "server home"}
        aria-label={`Home${waiting ? `, ${plural(waiting, "unread message")}` : ""}${screen.home?.requests.length ? ", news" : ""}`}
        aria-current={screen.atHome ? "page" : undefined}
        title="Home: friends and conversations"
        onClick={() => orSay(client.request({ op: "home" }))}
      >
        <HomeIcon size={20} />
        {waiting > 0 ? <Count n={waiting} /> : !screen.atHome && !!screen.home?.requests.length && <NewsDot />}
      </button>
      <ul>
        {screen.servers.map((s: ServerTab) => {
          const name = s.name ?? serverName(s.host);
          const label = `${name}${s.mentions ? `, ${plural(s.mentions, "mention")}` : ""}${s.unread ? ", new messages" : ""}${s.connection === "offline" ? ", offline" : ""}`;
          return (
            <li key={s.host}>
              <button
                className={s.host === screen.host && !screen.atHome ? "server active" : "server"}
                {...(s.member ? placeRow({ kind: "community", where: s.host, name }) : {})}
                aria-current={s.host === screen.host && !screen.atHome ? "page" : undefined}
                title={`${name} (${serverName(s.host)})`}
                onClick={() => orSay(client.request({ op: "switch", host: s.host }))}
              >
                {/* The initials stand in for the server's picture, so they
                    are named as one, by the server's name. */}
                <span role="img" aria-label={label}>
                  {initials(name)}
                </span>
                {s.mentions > 0 ? <Count n={s.mentions} /> : s.unread && <NewsDot />}
              </button>
            </li>
          );
        })}
      </ul>
      <button className="server add" onClick={onAdd} aria-label="Add a server" title="Add a server">
        <PlusIcon size={20} />
      </button>
      {/* Where the sidebar, with its foot, gives way to a conversation. */}
      {screen.home ? (
        <RailFoot name={screen.home.displayName} address={screen.home.address} />
      ) : (
        <button className="server own" onClick={() => openSettings()} aria-label="Settings" title="Settings">
          <SettingsIcon size={20} />
        </button>
      )}
    </nav>
  );
}
