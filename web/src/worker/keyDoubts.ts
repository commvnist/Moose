// Keys that differ (shared/keyChecks.ts, decision record 0016): holding the
// keys people are known by against what the places open here and their homes
// show.

import { b64, hexOf } from "../shared/bytes";
import { personName } from "../shared/clean";
import { KeyChecks, type Claim, type Compared, type Pin } from "../shared/keyChecks";
import { domainOf } from "../shared/links";
import type { View } from "../shared/protocol";
import { present } from "../shared/standing";
import { Problem } from "../problem";
import { compare_keys } from "../wasm/moose_wasm.js";
import type { Session } from "../wasm/moose_wasm.js";
import type { Found } from "./people";
import { hub as up } from "./hub";
import { blocked, shownFriends, title } from "./people";
import { allConns, allSpaces, findSpace, me, saved } from "./state";

/// What the checks ask of worker.ts.
interface Doors {
  published: (domain: string, what: "rotation", name: string) => Promise<Response | null>;
  answerOf: (address: string, fresh?: boolean) => Promise<Found>;
  noteFriend: (identity: string, fields: Pick<Pin, "held">) => void;
  keepChoice: () => unknown;
}
let answerOf: Doors["answerOf"];
export let keyChecks: KeyChecks;

/// Sets up the checks; before this, none is made.
export function startKeyChecks(from: Doors) {
  answerOf = from.answerOf;
  keyChecks = new KeyChecks({
    now: () => Date.now(),
    compare: (held, seen, statements, none) =>
      JSON.parse(compare_keys(JSON.stringify(held), JSON.stringify(seen), JSON.stringify(statements), JSON.stringify(none))) as Compared,
    async statement(domain, key) {
      const response = await from.published(domain, "rotation", key);
      if (response && (response.status === 204 || response.status === 404)) return null;
      if (!response?.ok) throw new Error(`${domain} doesn't say what replaced a key`);
      return b64(new Uint8Array(await response.arrayBuffer()));
    },
    answer: (address) => from.answerOf(address, true),
    pins: () => {
      const friends = shownFriends().map(({ identity, address, name, held, homes }): Pin => ({ identity, address, name, homes, ...(held?.key === identity && { held }) }));
      // A friend counts before anyone else.
      return [...friends, ...otherPins.filter((p) => !friends.some((f) => f.address === p.address || f.identity === p.identity))];
    },
    learnt: (identity, held) => from.noteFriend(identity, { held }),
    doubts: () => saved?.keyDoubts ?? [],
    keep(doubts) {
      if (!saved) return;
      saved.keyDoubts = doubts;
      void from.keepChoice();
      up.push();
    },
  });
}

/// What the members of every place open here who are in `who`, addresses or
/// hex keys, say of themselves; those of the place `only`, where given.
function claimsOf(who: string[], only?: string): Claim[] {
  if (who.length === 0) return [];
  const claims: Claim[] = [];
  for (const { key, place } of sharedPlaces()) {
    const community = place.screen.view?.community;
    if (!community || !place.session || (only && key !== only)) continue;
    const entry = present(saved!.conversations).find((e) => e.conversation === key);
    const placeName = entry ? title(entry, findSpace(key)) : community.name;
    const said = JSON.parse(place.session.claims(JSON.stringify(who))) as Omit<Claim, "place" | "root" | "placeName">[];
    for (const c of said) {
      if (c.held.key !== me?.identity) claims.push({ ...c, name: personName(c.name), place: key, root: community.root, placeName });
    }
  }
  return claims;
}

/// Those this account goes by a key of who are no friends: the other person in
/// each direct chat, and the one being verified.
let otherPins: Pin[] = [];

let verifying: Pin | null = null;

function findOtherPins() {
  const pinOf = ({ held, address, name }: Claim): Pin => ({ identity: held.key, address, name, held, notFriend: true });
  otherPins = verifying ? [verifying] : [];
  for (const { key, place } of sharedPlaces()) {
    if (!present(saved!.conversations).some((e) => e.conversation === key && e.kind === "direct")) continue;
    const them = place.screen.view!.community!.members.map((m) => m.id);
    otherPins.push(...claimsOf(them, key).map(pinOf).filter((p) => !blocked().has(hexOf(p.identity))));
  }
}

/// Holds whoever is about to be verified, known by `identity`, against what
/// the places here show for their address.
export async function checkVerifying(identity: string) {
  const hex = hexOf(identity);
  let address = shownFriends().find((f) => f.identity === identity)?.address;
  if (!address) {
    const members = sharedPlaces().flatMap(({ place }) => place.screen.view!.community!.members);
    address = members.find((m) => m.identity === hex)?.address;
    const own = address && claimsOf([address]).find((c) => c.held.key === identity);
    if (!address || !own) return;
    verifying = { identity, address, name: own.name, held: own.held, notFriend: true };
    findOtherPins();
  }
  await keyChecks.claims(claimsOf([address]));
}

/// The communities and conversations open here that this account is in now.
export function sharedPlaces(): { key: string; place: { screen: { view: View | null }; session: Session | null } }[] {
  const own = allConns().map((c) => ({ key: c.host, place: { screen: c.screen, session: c.session } }));
  const spaces = allSpaces().map((s) => ({ key: s.key, place: { screen: s.screen, session: s.session } }));
  return [...own, ...spaces].filter(({ place }) => place.screen.view?.community && !place.screen.view.removed);
}

let checkingKeys: ReturnType<typeof setTimeout> | null = null;

let keysCheckedAt = 0;

/// Views change with every message, and people's keys hardly ever.
const CHECK_KEYS_EVERY_MS = 10_000;

/// Holds the keys people are known by against what the places open here show,
/// soon.
export function checkKeysSoon(movedTo: () => unknown) {
  if (checkingKeys || !saved || movedTo()) return;
  checkingKeys = setTimeout(
    () => {
      keysCheckedAt = Date.now();
      checkKeys()
        .catch((error: unknown) => console.warn("moose: the keys friends are known by weren't compared:", error))
        .finally(() => (checkingKeys = null));
    },
    Math.max(500, keysCheckedAt + CHECK_KEYS_EVERY_MS - Date.now()),
  );
}

async function checkKeys() {
  if (!saved) return;
  findOtherPins();
  await keyChecks.claims(claimsOf([...new Set([...shownFriends(), ...otherPins].map((p) => p.address))]));
  await keyChecks.again();
}

/// Stops an adding whose answer names another key than this account's friend
/// or a member somewhere shows for that address, unless the person goes on
/// `anyway`. Nothing is sent before.
export async function nobodyElse(who: Found, anyway: boolean) {
  let against = await keyChecks.against(who.address, who.held, claimsOf([who.address]));
  if (!against) return;
  if (anyway) return keyChecks.goneOn(who, against);
  // What was answered may be from before they changed their keys.
  const now = await answerOf(who.address, true);
  if (now.identity !== who.identity) throw new Problem(`${who.address} has just changed. Try again.`);
  against = await keyChecks.against(who.address, now.held, claimsOf([who.address]));
  if (!against) return;
  const { shows, sure } = against;
  const home = domainOf(who.address);
  const problem = new Problem(
    `${home} gives another key for ${who.address} than ${shows}${sure ? "" : ", and doesn't say whether they changed it"}. Someone may be posing as ${who.name}. Ask them another way before you go on.`,
    "KEYS_DIFFER",
  );
  problem.identity = who.hex;
  throw problem;
}
