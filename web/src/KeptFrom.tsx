// Somebody's app goes on without knowing that something was taken away here,
// such as that somebody was removed, though others sent it that: the server
// keeps it from them. It stands until their app knows.

import { shownName } from "./shared/names";
import type { View } from "./shared/protocol";
import { Notice } from "./ui/Notice";

/// How many are named.
const NAMED = 3;

function namesOf(view: View, ids: string[]): string {
  const members = new Map(view.community!.members.map((m) => [m.id, m]));
  const called = (id: string) => (id === view.me ? "you, on another device" : shownName(members.get(id)!));
  const names = ids.filter((id) => members.has(id)).map(called);
  const more = names.length - NAMED;
  const shown = more > 1 ? [...names.slice(0, NAMED), `${more} more`] : names;
  return shown.length < 2 ? shown.join() : `${shown.slice(0, -1).join(", ")} and ${shown.at(-1)}`;
}

export function KeptFromNotice({ view }: { view: View | null }) {
  const from = view?.community?.keptFrom ?? [];
  if (!view || from.length === 0) return null;
  const others = from.filter((id) => id !== view.me);
  return (
    <Notice kind="warning">
      <strong>Your server keeps changes from some members: {namesOf(view, from)}.</strong> They may not know that someone or a device was removed, so whoever it was might still read what they write.
      {others.length > 0 && " Tell them another way."}
      {from.length === 1 && others.length === 1 && " As it is one person only, their app could be at fault instead."}
    </Notice>
  );
}
