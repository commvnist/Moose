// Names this device can't read, because it was never given the key they are
// sealed with: what brings them back, and new names from whoever may give
// them. New names beside others who may still read the old ones are only
// ever given from here, where that is said (`mayNameAnew`).

import { useId, useState } from "react";
import type { Client } from "./client";
import { act, can, channelName, type Community } from "./Manage";
import { CLOSED, isUnread, namesClosed } from "./names";
import { P } from "./permissions";
import type { Action, Screen } from "./protocol";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Told } from "./ui/Notice";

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

/// Over the list of channels, where a name there can't be read and nothing
/// on this device brings its key.
export function NamesUnread({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [naming, setNaming] = useState(false);
  if (!namesClosed(screen.view) && !naming) return null;
  // Who may name everything (or the roles alone), or, once one new name is
  // there, the rest.
  const all = can(community.permissions, P.manageChannels);
  const may = unreadHere(community).length > 0 && (community.namesLost || community.mayNameAnew || community.namesKey !== null);
  const some = community.namesKey !== null ? "Some names here" : "The names here";
  const what = !may
    ? `${some} can't be read on this device yet. A message from another member brings them back.`
    : community.namesLost
      ? `${some} can't be read any more: their key is gone. An older invite link to this community may still bring them back. Otherwise, give them new names.`
      : `${some} can't be read on this device. A message from someone who can read them brings them back, or you can name ${!all ? "the roles" : community.namesKey ? "them" : "everything"} anew.`;
  return (
    <div className="names-closed">
      <p className="muted">{what}</p>
      {may && (
        <button type="button" onClick={() => setNaming(true)}>
          Give new names…
        </button>
      )}
      {naming && <NewNames client={client} screen={screen} community={community} onClose={() => setNaming(false)} />}
    </div>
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
