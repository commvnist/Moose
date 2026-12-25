// Blocking people: where someone is blocked and unblocked, and what stands
// in the place of what they send. The worker keeps who is blocked
// (worker.ts, "Blocking people").

import { useEffect, useSyncExternalStore } from "react";
import { calls } from "./calls/live";
import { silence } from "./callVolume";
import { date } from "./dates";
import { BanIcon } from "./icons";
import { Setting } from "./Manage";
import type { Screen } from "./protocol";
import { client } from "./session";
import { Avatar } from "./ui/Avatar";
import { ask } from "./ui/ask";
import { say } from "./ui/Notice";

/// Someone as they can be blocked: a hex key they are known by.
export interface Blockable {
  identity: string;
  name: string;
  address?: string;
}

let shown: ReadonlySet<string> = new Set();
/// Every key blocked, the same set until it changes.
function blockedKeys(): ReadonlySet<string> {
  const keys = client.screen()?.blocked.keys ?? [];
  if (keys.length !== shown.size || keys.some((k) => !shown.has(k))) shown = new Set(keys);
  return shown;
}
client.onScreen(() => silence(blockedKeys()));

/// Every key this account blocked, hex, as members are named.
export const useBlocked = () => useSyncExternalStore(client.subscribeScreen, blockedKeys);

const failed = (e: unknown) => say(e instanceof Error ? e.message : String(e));

/// Asks, then blocks `person`. Answers whether they are.
export async function blockPerson({ identity, name, address }: Blockable): Promise<boolean> {
  const yes = await ask({
    title: `Block ${name}?`,
    about:
      "You won't see their messages, hear them in calls, or get requests from them. They aren't told, and they can still read what you write in communities and groups you share. You can undo it in Settings.",
    act: "Block",
  });
  if (!yes) return false;
  try {
    await client.request({ op: "block", identity, name, address });
    say(`You blocked ${name}.`);
    return true;
  } catch (e) {
    failed(e);
    return false;
  }
}

function unblock({ identity, name }: Blockable) {
  client.request({ op: "unblock", identity }).then(() => say(`You unblocked ${name}.`), failed);
}

/// Blocking someone or taking it back, as a row of their card.
export function BlockSetting({ person }: { person: Blockable }) {
  const blocked = useBlocked().has(person.identity);
  return (
    <Setting
      name={blocked ? "You blocked them" : "Block"}
      about={blocked ? `They aren't told. You don't see what ${person.name} sends.` : "Hides what they send. They aren't told."}
    >
      <button type="button" onClick={() => (blocked ? unblock(person) : void blockPerson(person))}>
        {blocked ? "Unblock" : "Block…"}
      </button>
    </Setting>
  );
}

/// Blocks from a row of someone's: their message, request or friendship.
export function BlockButton({
  person,
  className = "icon-button small",
  tabIndex,
}: {
  person: Blockable;
  className?: string;
  tabIndex?: number;
}) {
  return (
    <button
      type="button"
      tabIndex={tabIndex}
      className={className}
      aria-label={`Block ${person.name}`}
      title={`Block ${person.name}`}
      onClick={() => void blockPerson(person)}
    >
      <BanIcon size={16} />
    </button>
  );
}

/// In place of `count` messages in a row from people blocked: a row of the
/// list like any other, and where `stop`, the one the Tab key comes to.
export function BlockedMessages({ count, stop, onShow }: { count: number; stop: boolean; onShow: () => void }) {
  return (
    <div className="message blocked-messages" role="article" tabIndex={stop ? 0 : -1}>
      <p className="muted">
        {count === 1 ? "Blocked message" : `${count} blocked messages`}{" "}
        <button type="button" tabIndex={-1} className="link" onClick={onShow}>
          Show
        </button>
      </p>
    </div>
  );
}

/// Above the direct conversation with someone blocked, which then goes off
/// the list. A call with them ends for this device.
export function BlockedBanner({ conversation, person }: { conversation: string; person: Blockable }) {
  useEffect(() => {
    if (calls.snapshot().call?.where === conversation) void calls.leave();
  }, [conversation]);
  return (
    <div className="banner" role="region" aria-label={`You blocked ${person.name}`}>
      <p>You blocked {person.name}. You don't see what they send, and can't write to them.</p>
      <div className="row">
        <button type="button" onClick={() => unblock(person)}>
          Unblock
        </button>
      </div>
    </div>
  );
}

/// The settings section that lists who is blocked.
export function BlockedPeople({ screen }: { screen: Screen }) {
  const { people } = screen.blocked;
  return (
    <>
      {people.length === 0 ? (
        <p className="muted">You haven't blocked anyone. You can from someone's card, their message or their friend request.</p>
      ) : (
        // Beside more than a few, the rest of the page would be lost.
        <details open={people.length <= 3 || undefined}>
          <summary>{people.length === 1 ? "1 person you blocked" : `${people.length} people you blocked`}</summary>
          <ul className="people" aria-label="People you blocked">
            {people.map((p) => (
              <li key={p.identity}>
                <Avatar name={p.name} of={p.address} />
                <span className="who">
                  <strong>{p.name}</strong>
                  {p.address && <small className="muted address">{p.address}</small>}
                  <small className="muted">Blocked {date(p.since)}</small>
                </span>
                <button type="button" aria-label={`Unblock ${p.name}`} onClick={() => unblock(p)}>
                  Unblock
                </button>
              </li>
            ))}
          </ul>
        </details>
      )}
      <details>
        <summary>What blocking does</summary>
        <p className="muted">
          Their messages and reactions are hidden, you don't hear or see them in calls, and their friend requests and
          invites don't reach you. They aren't told. Your other devices take this up when their app is next open.
        </p>
        <p className="muted">
          While the app is closed, a notification can still come from what they write or mention you in, in communities
          and groups you share. It doesn't name them.
        </p>
        <p className="muted">
          In communities and groups you share, they can still read what you write and see when you're online, but not
          your status, unless you choose otherwise there. In your direct chat you look offline. Blocking doesn't cover
          another account they make.
        </p>
      </details>
    </>
  );
}
