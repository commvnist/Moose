// Someone who takes part under a member key and wrote nothing yet: their
// profile comes with what they write, and nobody here knows their name or
// their home before that. In a sentence they are "someone new"
// (`Member.name`); in a list, what is said here, with a mark of their key, so
// that two of them can be told apart.

import type { ReactNode } from "react";
import type { Member } from "./protocol";

type Named = Pick<Member, "name" | "nickname" | "unnamed">;

const NEW = "New here, no name yet";
const markOf = (m: Named) => (m.nickname ? undefined : m.unnamed);

/// `m` in a list; `beneath`: the mark stands under the name, as other
/// members' status lines do.
export function NameInList({ of: m, beneath }: { of: Named; beneath?: boolean }): ReactNode {
  const mark = markOf(m);
  if (!mark) return m.nickname || m.name;
  return (
    <>
      {NEW} <small className={beneath ? "member-status mark" : "muted"}>{mark}</small>
    </>
  );
}

/// The same where only text goes, such as a choice.
export function nameInList(m: Named): string {
  const mark = markOf(m);
  return mark ? `${NEW} (${mark})` : m.nickname || m.name;
}

/// `m` in a sentence that is about them and nobody else, such as whom to remove.
export function nameExactly(m: Named): string {
  const mark = markOf(m);
  return mark ? `someone new (${mark})` : m.nickname || m.name;
}
