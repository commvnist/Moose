// What this account's person is called: chosen here or on another device, kept in
// the vault, and said to each place they are in.

import { hexOf } from "../shared/bytes";
import { personName } from "../shared/clean";
import { asName, type CalledEntry } from "../shared/ownName";
import { P } from "../shared/permissions";
import { present } from "../shared/standing";
import type { Session } from "../wasm/moose_wasm.js";
import { mark_entry } from "../wasm/moose_wasm.js";
import { ownName } from "./account";
import type { Keeper, Space } from "./conn";
import { noteFriend } from "./friends";
import { hub } from "./hub";
import { allSpaces, conn, findSpace, saved } from "./state";

/// Gives `session` what it says of this account's person: what they are called,
/// and the key of their profile.
export function tellsOfOwn(session: Session) {
  if (!saved) return;
  if (saved.profileKey) session.set_profile_key(saved.profileKey);
  session.set_own_name(ownName(saved));
}

/// Gives this account's person the name `typed`: on all its devices, and in
/// every place it is in.
export async function setOwnName(typed: string) {
  const name = asName(typed);
  if (!saved || !name || name === ownName(saved)) return;
  const entries = JSON.stringify(saved.called ?? []);
  saved.called = JSON.parse(mark_entry(entries, "id", "own", true, Date.now(), JSON.stringify({ name }))) as CalledEntry[];
  saved.nameOwed = [...(saved.server && conn ? [conn.host] : []), ...Object.keys(saved.spaces)];
  ownNameCame();
  await hub.persist();
  void hub.syncVault("called");
  sayNames();
  hub.push();
}

/// Every engine says from now on what this account's person is called.
export function ownNameCame() {
  for (const k of conn ? [conn, ...allSpaces()] : []) if (k.session) tellsOfOwn(k.session);
}

/// Says the name last chosen here in each place that is still to hear it.
export function sayNames() {
  const c = conn;
  for (const place of c ? [...(saved?.nameOwed ?? [])] : []) {
    const k = place === c!.host ? c : findSpace(place);
    if (k) sayName(place, k);
    else if (!saved!.spaces[place]) owesNoName(place);
  }
}

/// The same in `place`, which it has heard once its log calls this person so.
/// It is said once over each connection, as it may be lost on its way. Where
/// its rules let nobody change their own name, it stays as it is.
export function sayName(place: string, k: Keeper) {
  const view = k.screen.view;
  const socket = conn?.socket;
  if (saved?.nameOwed?.includes(place) && view?.removed) return owesNoName(place);
  if (!saved?.nameOwed?.includes(place) || !conn?.signedIn || !socket || !k.session || !view?.member || !view.community) return;
  const own = view.community.members.find((m) => m.id === view.me);
  if (!own || (own.named && own.name === personName(ownName(saved)))) return owesNoName(place);
  const said = nameSaid.get(k.session);
  if (said?.socket === socket && said.name === ownName(saved)) return;
  if ((BigInt(view.community.permissions) & (P.changeNickname | P.administrator)) === 0n) return owesNoName(place);
  nameSaid.set(k.session, { socket, name: ownName(saved) });
  k.session.act(JSON.stringify({ kind: "setName", member: view.me, name: ownName(saved) }), Date.now());
  // This may run while the engine's events are shown: what it made goes out
  // with the next turn.
  queueMicrotask(() => {
    if (conn) hub.after(conn);
  });
}
/// The name each engine last said here, and over which connection.
const nameSaid = new WeakMap<Session, { socket: WebSocket; name: string }>();

function owesNoName(place: string) {
  if (!saved?.nameOwed) return;
  saved.nameOwed = saved.nameOwed.filter((p) => p !== place);
  if (saved.nameOwed.length === 0) delete saved.nameOwed;
  void hub.persist();
}

/// The friend whose direct conversation `s` is goes by what they are called
/// there.
export function nameFriend(s: Space) {
  const friend = present(saved!.friends).find((f) => f.dm === s.key);
  const there = friend && s.screen.view?.community?.members.find((m) => m.id === hexOf(friend.identity));
  if (there?.named && there.name !== friend!.name) noteFriend(friend!.identity, { name: there.name });
}
