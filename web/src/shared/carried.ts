// The keys that go with the account to another address of its server. There
// every device signs in anew and none that was there before is online to hand
// older keys on, so each puts those it has into the vault (item `carried`)
// before the move, and one that signs in there starts with them.

/// What opens one community's or conversation's older messages and names.
export interface CarriedPlace {
  /// Its founding entry's hash, base64url: what was founded since under the
  /// same number gets none of this.
  root: string;
  names: string[];
  /// By channel and epoch.
  keys: Record<string, Record<string, string>>;
}

export interface Carried {
  v: 1;
  /// By the conversation's number; the community's is "".
  places: Record<string, CarriedPlace>;
}

/// The text of `carried` holds no more than this: the newest keys.
export const MOST_CARRIED = 1 << 20;

/// What a session of `root` holds, as `Session.epoch_keys` and
/// `Session.names_keys` write it.
export function placeFrom(root: string, epochKeys: string, names: string): CarriedPlace {
  const keys: CarriedPlace["keys"] = {};
  for (const [channel, held] of Object.entries(JSON.parse(epochKeys) as Record<string, { epoch: number; key: string }[]>)) {
    if (held.length > 0) keys[channel] = Object.fromEntries(held.map(({ epoch, key }) => [epoch, key]));
  }
  return { root, names: JSON.parse(names) as string[], keys };
}

/// What was carried of `space`, as a new session takes it.
export function inheriting(held: Partial<Carried> | null | undefined, space: string, root: string | undefined): { inherit?: string; inheritNames?: string } {
  const place = held?.places?.[space];
  if (!root || place?.root !== root) return {};
  return { inherit: JSON.stringify(place.keys), inheritNames: JSON.stringify(place.names) };
}

const newest = (keys: Record<string, string>, most: number) =>
  Object.fromEntries(
    Object.entries(keys)
      .sort(([a], [b]) => Number(b) - Number(a))
      .slice(0, most),
  );

function joinedPlace(one: CarriedPlace | undefined, other: CarriedPlace): CarriedPlace {
  if (one?.root !== other.root) return other;
  const keys: CarriedPlace["keys"] = { ...one.keys };
  for (const [channel, held] of Object.entries(other.keys)) keys[channel] = { ...held, ...keys[channel] };
  return { root: other.root, names: [...new Set([...one.names, ...other.names])], keys };
}

/// `own`, what this device holds, and `held`, what the account's devices put
/// there before, no longer than `most`; null where `held` has all of it.
export function carriedWith(held: Partial<Carried> | null, own: Carried["places"], most = MOST_CARRIED): Carried | null {
  const places = { ...held?.places };
  for (const [space, place] of Object.entries(own)) places[space] = joinedPlace(places[space], place);
  const within = (each: number): Carried => ({
    v: 1,
    places: Object.fromEntries(
      Object.entries(places).map(([space, { root, names, keys }]) => [
        space,
        { root, names, keys: Object.fromEntries(Object.entries(keys).map(([channel, all]) => [channel, newest(all, each)])) },
      ]),
    ),
  });
  let each = Infinity;
  let all = within(each);
  while (JSON.stringify(all).length > most && each > 1) {
    each = each === Infinity ? 1 << 14 : each >> 1;
    all = within(each);
  }
  const text = (places: unknown) => JSON.stringify(places, (_, value: unknown) => (value && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1))) : value));
  return held?.places && text(held.places) === text(all.places) ? null : all;
}
