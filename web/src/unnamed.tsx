// Someone who takes part under a member key and wrote nothing yet: their
// profile comes with what they write, and nobody here knows their name or
// their home before that. In a sentence they are "someone unnamed"
// (`Member.name`); in a list, what is said here, with a mark of their key, so
// that two of them can be told apart. So has one under whose key somebody else
// may be writing, where it isn't known who the member is.

import type { ReactNode } from "react";
import { doubtOf, isDoubted, shownName } from "./shared/names";
import type { Member, View } from "./shared/protocol";

type Community = NonNullable<View["community"]>;

/// Somebody banned, wherever only text goes: with the start of their key where
/// nothing gives a name.
export function nameOfBan({ id, name, keysChanged }: Community["bans"][number]): string {
  return shownName({ name: name || `Someone ${id.slice(0, 8)}`, nickname: "", keysChanged });
}

type Named = Pick<Member, "name" | "nickname" | "unnamed" | "keysChanged" | "keysTold">;

const NEW = "No name yet";
/// What stands for the name of `m` beside the mark of their key.
const calledOf = (m: Named) => (isDoubted(m) ? m.name : NEW);
export const nameOf: (m: Named) => string = shownName;
const markOf = (m: Named) => (m.nickname ? undefined : m.unnamed);

/// `m` in a list; `beneath`: the mark, or the word that it isn't certain who they
/// are, stands under the name, as other members' status lines do.
export function NameInList({ of: m, beneath }: { of: Named; beneath?: boolean }): ReactNode {
  const mark = markOf(m);
  const word = doubtOf(m);
  if (word && (beneath || mark)) {
    return (
      <>
        {m.nickname || m.name} {mark && <small className="muted">{mark} </small>}
        {beneath ? <small className={`member-status mark${m.keysChanged === "unconfirmed" ? "" : " doubt"}`}>({word})</small> : `(${word})`}
      </>
    );
  }
  if (!mark) return nameOf(m);
  return (
    <>
      {calledOf(m)} <small className={beneath ? "member-status mark" : "muted"}>{mark}</small>
    </>
  );
}

/// The same where only text goes, such as a choice.
export function nameInList(m: Named): string {
  const mark = markOf(m);
  const word = doubtOf(m);
  return mark ? `${calledOf(m)} (${mark}${word ? `, ${word}` : ""})` : nameOf(m);
}

/// `m` in a sentence that is about them and nobody else, such as whom to remove.
export function nameExactly(m: Named): string {
  const mark = markOf(m);
  return mark && !doubtOf(m) && !isDoubted(m) ? `someone unnamed (${mark})` : nameInList(m);
}
