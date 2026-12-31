// Names this device can't read, because it was never given the key they are
// sealed with: what brings them back, and new names from whoever may give
// them. New names beside others who may still read the old ones are only
// ever given from here, where that is said (`mayNameAnew`).

import { useEffect, useId, useState } from "react";
import type { Client } from "./client";
import { act, can, channelName, type Community } from "./community";
import { CLOSED, isUnread, namesClosed } from "./shared/names";
import { P } from "./shared/permissions";
import type { Action, ConversationScreen, Screen } from "./shared/protocol";
import { full, sentence, when } from "./shared/dates";
import { nameOf } from "./unnamed";
import { ask } from "./ui/ask";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, orSay, say, Told } from "./ui/Notice";

interface Unread {
  key: string;
  label: string;
  /// The change that names it.
  named: (name: string) => Action | null;
}

/// What this member may name of what can't be read, in the list's order.
function unreadHere(c: Community): Unread[] {
  const kinds = { text: "Text channel", voice: "Voice channel", category: "Category", role: "Role" };
  const numbered = (kind: keyof typeof kinds, all: { id: number; name: string }[], named: (id: number, name: string) => Action | null) =>
    all
      .map(({ id, name }, i) => ({ key: `${kind}${id}`, label: all.length > 1 ? `${kinds[kind]} ${i + 1}` : kinds[kind], name, named: (to: string) => named(id, to) }))
      .filter(({ name }) => isUnread(name));
  const placed = <T extends { position: number; id: number }>(list: T[]) => [...list].sort((a, b) => a.position - b.position || a.id - b.id);
  const categories = placed(c.categories);
  const order = [null, ...categories.map((k) => k.id)];
  const channels = placed(c.channels).sort((a, b) => order.indexOf(a.category) - order.indexOf(b.category));
  const channelsOf = (kind: "text" | "voice") =>
    numbered(kind, channels.filter((x) => x.kind === kind), (channel, name) => {
      const clean = channelName(name, kind === "voice");
      return clean ? { kind: "editChannel", channel, name: clean } : null;
    });
  return [
    ...(can(c.permissions, P.manageChannels)
      ? [
          ...channelsOf("text"),
          ...channelsOf("voice"),
          ...numbered("category", categories, (category, name) => ({ kind: "editCategory", category, name })),
        ]
      : []),
    ...(can(c.permissions, P.manageRoles) ? numbered("role", c.roles.filter((r) => !r.everyone), (role, name) => ({ kind: "editRole", role, name })) : []),
  ];
}

/// `name` as it stands in a list or heading: a grey bar while it is still to
/// come, with the word for it to screen readers.
export function NameHere({ name }: { name: string }) {
  if (!isUnread(name)) return name;
  return (
    <span className="name-away" title={name}>
      <span className="visually-hidden">{name}</span>
    </span>
  );
}

/// Over the list of channels, where a name there can't be read and nothing
/// on this device brings its key.
export function NamesUnread({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [naming, setNaming] = useState(false);
  const from = community.nameAnewAt ?? null;
  const due = useDue(from);
  if (!namesClosed(screen.view) && !naming) return null;
  // Who may name everything (or the roles alone), or, once one new name is
  // there, the rest.
  const all = can(community.permissions, P.manageChannels);
  const may = unreadHere(community).length > 0 && (community.namesLost || community.mayNameAnew || community.namesKey !== null);
  const some = community.namesKey !== null ? "Some names here" : "The names here";
  const starts = !may && due;
  const what = starts
    ? "Nobody came who has the names of these channels. You can start new ones."
    : !may
      ? `${some} come with the next message someone else writes. You can already write.${from === null ? "" : ` ${sentence(`If nobody comes who has them, you can start new ones ${when(from / 1000)}`)}`}`
      : community.namesLost
        ? `${some} are lost. An older invite link to this community may still bring them back. Otherwise, give them new names.`
        : `${some} come with the next message someone else writes. You can already write. If nobody has them any more, name ${!all ? "the roles" : community.namesKey ? "them" : "everything"} anew.`;
  return (
    <div className="names-closed">
      <p className="muted">{what}</p>
      {may && (
        <button type="button" onClick={() => setNaming(true)}>
          Give new names…
        </button>
      )}
      {starts && (
        <button type="button" onClick={() => orSay(startAnew(client))}>
          Start names anew…
        </button>
      )}
      {naming && <NewNames client={client} screen={screen} community={community} onClose={() => setNaming(false)} />}
    </div>
  );
}

/// Whether the time `at` (Unix ms) has come, if any.
function useDue(at: number | null): boolean {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (at === null || at <= now) return;
    // A timer takes no more than some 24 days.
    const timer = setTimeout(() => setNow(Date.now()), Math.min(at - now, 86_400_000));
    return () => clearTimeout(timer);
  }, [at, now]);
  return at !== null && at <= now;
}

const ANEW_STAYS = "The old ones stay unreadable, unless someone who can still read them comes back. Everyone here sees that you did this.";

async function startAnew(client: Client) {
  const about = `Whoever manages this community can then give new names. ${ANEW_STAYS}`;
  if (!(await ask({ title: "Start the names anew?", about, act: "Start anew" }))) return;
  if (await client.request<boolean>({ op: "nameAnew" })) say("Whoever manages this community can give new names now.");
}

/// The same for a group, whose name anyone in it may change.
export function GroupNameUnread({ client, group, community }: { client: Client; group: ConversationScreen; community: Community }) {
  const from = community.nameAnewAt ?? null;
  const due = useDue(from);
  const [error, setError] = useState<string | null>(null);
  if (from === null) return <NamedAnew community={community} />;
  async function start() {
    const about = `Anyone here can then give the group a new name. ${ANEW_STAYS}`;
    if (!(await ask({ title: "Start the group's name anew?", about, act: "Start anew" }))) return;
    setError(null);
    try {
      if (await client.request<boolean>({ op: "nameAnew", key: group.key })) say("The group can be given a new name now.");
    } catch (e) {
      setError((e as Error).message);
    }
  }
  return (
    <>
      <p className="muted">
        {due
          ? "This device can't read or change the group's name, and nobody came whose app can. You can start it anew."
          : `This device can't read or change the group's name yet. A message from another member brings that back. ${sentence(`If nobody whose app can comes, you can start it anew ${when(from / 1000)}`)}`}
      </p>
      {due && (
        <button type="button" onClick={() => void start()}>
          Start name anew…
        </button>
      )}
      {error && <Notice kind="error">{error}</Notice>}
    </>
  );
}

/// For a week, that somebody started the names here anew, and who.
const TOLD_SECONDS = 7 * 86_400;

/// `former`: those who aren't members any more.
export function NamedAnew({ community, former }: { community: Community; former?: Screen["former"] }) {
  const { namedAnew } = community;
  if (!namedAnew || Date.now() / 1000 - namedAnew.at > TOLD_SECONDS) return null;
  const by = community.members.find((m) => m.id === namedAnew.by) ?? former?.[namedAnew.by];
  return (
    <p className="names-closed muted" title={full(namedAnew.at)}>
      <span>
        {by ? <bdi>{nameOf(by)}</bdi> : "Someone who left"} {sentence(`started the names here anew ${when(namedAnew.at)}`)}
      </span>
    </p>
  );
}

function NewNames({ client, screen, community, onClose }: { client: Client; screen: Screen; community: Community; onClose: () => void }) {
  const id = useId();
  const [typed, setTyped] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const unread = unreadHere(community);
  const ready = unread.flatMap((u) => {
    const change = typed[u.key]?.trim() ? u.named(typed[u.key].trim()) : null;
    return change ? [{ key: u.key, change }] : [];
  });
  const anew = community.mayNameAnew === true && !community.namesLost;

  async function save() {
    setBusy(true);
    try {
      for (const { change } of ready) if (!(await act(client, anew ? { ...change, anew } : change))) return;
      onClose();
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog title="Give new names" onClose={onClose}>
      {unread.length === 0 ? (
        <div className="stack">
          <p>The names are back: there is nothing left to name.</p>
          <FormEnd action="Done" onAction={onClose} />
        </div>
      ) : (
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            if (ready.length > 0) void save();
          }}
        >
          <p>
            They are numbered as they stand in their list. Leave out any that you want to name later.
            {!community.namesLost && " A new name replaces the old one for everyone, also for those who can still read it."}
            {anew && " Everyone here sees the new names after the next message. If someone can still read the old ones, their next message brings back those you leave out."}
          </p>
          {unread.map((u) => (
            <label key={u.key} htmlFor={`${id}${u.key}`}>
              <span>{u.label}</span>
              <input id={`${id}${u.key}`} value={typed[u.key] ?? ""} placeholder={CLOSED} maxLength={100} onChange={(e) => setTyped({ ...typed, [u.key]: e.target.value })} />
            </label>
          ))}
          <Told fresh notice={screen.notice} failures={screen.failures} />
          <FormEnd action="Save names" busy={busy && "Saving…"} disabled={ready.length === 0} onCancel={onClose} />
        </form>
      )}
    </Dialog>
  );
}
