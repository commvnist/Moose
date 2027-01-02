// The rail of servers.

import { useEffect, useState } from "react";
import { appServers, type OtherServer } from "../appServers";
import { useInCall } from "../calls/live";
import { client } from "../session";
import { ask } from "../ui/ask";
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

/// The other servers this device is signed in to, in the apps, and this one's
/// name for their pages: nobody's where names are to show nowhere.
function useOthers(screen: Screen): OtherServer[] {
  const [others, setOthers] = useState<OtherServer[]>([]);
  useEffect(() => appServers?.list(setOthers), []);
  const own = screen.server;
  const name = screen.strict.hidePush || !own ? "" : own.name;
  // Null while this page doesn't know it: what the app has stays.
  useEffect(() => {
    if (name !== null) appServers?.called(name);
  }, [name]);
  return others;
}

/// Another server, whose page takes the place of this one.
function Other({ origin, name, news }: OtherServer) {
  const inCall = useInCall();
  const { host, hostname } = new URL(origin);
  const shown = name || hostname;
  async function open() {
    if (inCall && !(await ask({ title: `Open ${shown}?`, about: "This leaves the page you're on, and ends the call you're in.", act: "Open" }))) return;
    appServers!.open(`${origin}/`);
  }
  return (
    <li>
      <button className="server" title={`${shown} (${host})`} onClick={() => orSay(open())}>
        <span role="img" aria-label={`${shown}, another server${news ? ", news" : ""}`}>
          {initials(shown)}
        </span>
        {news && <NewsDot />}
      </button>
    </li>
  );
}

function Community({ tab, active }: { tab: ServerTab; active: boolean }) {
  const name = tab.name ?? serverName(tab.host);
  const label = `${name}${tab.mentions ? `, ${plural(tab.mentions, "mention")}` : ""}${tab.unread ? ", new messages" : ""}${tab.connection === "offline" ? ", offline" : ""}`;
  return (
    <li>
      <button
        className={active ? "server active" : "server"}
        {...(tab.member ? placeRow({ kind: "community", where: tab.host, name }) : {})}
        aria-current={active ? "page" : undefined}
        title={`${name} (${serverName(tab.host)})`}
        onClick={() => orSay(client.request({ op: "community" }))}
      >
        {/* The initials stand in for the server's picture, so they are named
            as one, by the server's name. */}
        <span role="img" aria-label={label}>
          {initials(name)}
        </span>
        {tab.mentions > 0 ? <Count n={tab.mentions} /> : tab.unread && <NewsDot />}
      </button>
    </li>
  );
}

export function ServerRail({ screen, onAdd }: { screen: Screen; onAdd: () => void }) {
  const others = useOthers(screen);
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
        {screen.server && <Community tab={screen.server} active={!screen.atHome} />}
        {others.map((o) => (
          <Other key={o.origin} {...o} />
        ))}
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
