// The account's lists name its server by its host: the community, its
// conversations, and what each of them notifies of. After the server went on
// at another address they still name the old one. An account has one server, so
// every other name in them is a former one of that.

import type { OpenedVault } from "./pieces";

type Entry = Record<string, unknown> & { addedAt?: number; removedAt?: number };

/// What an entry of each list names its server in, and what it goes by.
const NAMED: Record<string, { in: string[]; by: string }> = {
  servers: { in: ["server"], by: "server" },
  conversations: { in: ["conversation", "host"], by: "conversation" },
  friends: { in: ["dm"], by: "identity" },
  places: { in: ["place"], by: "place" },
};

/// `place`, a host alone or with what follows it, at `host`.
const at = (place: string, host: string) => place.replace(/^[^/#]+/, host);

const changedAt = (e: Entry) => Math.max(e.addedAt ?? 0, e.removedAt ?? 0);

/// The list `item` with every server in it named `host`. Two entries that are
/// then one: the later stays.
export function listAt(item: string, text: string, host: string): string {
  const named = NAMED[item];
  if (!named) return text;
  const list = JSON.parse(text) as unknown;
  if (!Array.isArray(list)) return text;
  let changed = false;
  const all: Entry[] = [];
  const where = new Map<unknown, number>();
  for (const held of list as Entry[]) {
    const entry = { ...held };
    for (const field of named.in) {
      const was = entry[field];
      if (typeof was !== "string" || at(was, host) === was) continue;
      entry[field] = at(was, host);
      changed = true;
    }
    const of = entry[named.by];
    const before = typeof of === "string" ? where.get(of) : undefined;
    if (before === undefined) {
      if (typeof of === "string") where.set(of, all.length);
      all.push(entry);
    } else if (changedAt(entry) > changedAt(all[before])) {
      all[before] = entry;
    }
  }
  return changed ? JSON.stringify(all) : text;
}

/// The vault as it is at `host`.
export function vaultAt({ items, ...rest }: OpenedVault, host: string): OpenedVault {
  return { ...rest, items: items.map((i) => (i.text === null ? i : { ...i, text: listed(i.item, i.text, host) })) };
}

/// One that doesn't read as a list is left to who reads it.
function listed(item: string, text: string, host: string): string {
  try {
    return listAt(item, text, host);
  } catch {
    return text;
  }
}
