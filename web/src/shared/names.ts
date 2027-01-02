import type { View } from "./protocol";

/// What a log shows for a name sealed under a key this device lacks
/// (moose-core `names`).
export const SEALED_PLACEHOLDERS = ["…", "⋯"];
const LOADING = "Loading…";
/// The same once nothing on this device brings the key.
export const CLOSED = "Name not here yet";

/// `view` with a word in place of each name this device can't open yet,
/// and nothing in place of a topic. Its key comes with the first
/// sealed message it reads; this device may hold others already. `closed`:
/// with none that would. What this member can't see has no name here, and none
/// is waited for.
export function readable(view: View, closed = false): View {
  const c = view.community;
  if (!c) return view;
  for (const channel of c.channels) if (!channel.canView && SEALED_PLACEHOLDERS.includes(channel.name)) channel.name = "Hidden channel";
  for (const category of c.categories) if (!category.canRead && SEALED_PLACEHOLDERS.includes(category.name)) category.name = "Hidden category";
  for (const named of [...c.channels, ...c.categories, ...c.roles]) {
    if (SEALED_PLACEHOLDERS.includes(named.name)) named.name = closed ? CLOSED : LOADING;
  }
  for (const channel of c.channels) if (SEALED_PLACEHOLDERS.includes(channel.topic)) channel.topic = "";
  for (const member of c.members ?? []) if (!member.named) member.name = nameless(member.id);
  return view;
}

/// Whether `name` is still to come, with the key that opens it.
export const isLoading = (name: string) => name === LOADING;

/// Whether `name` is the word in place of one.
export const isUnread = (name: string) => name === LOADING || name === CLOSED;

const namesIn = (view: View | null) => {
  const c = view?.community;
  return c ? [...c.channels, ...c.categories, ...c.roles].map(({ name }) => name) : [];
};

/// Whether a name `view` shows can't be read here.
export const hasUnread = (view: View | null): boolean => namesIn(view).some(isUnread);

/// Whether `view` shows a community with names this device has no key for.
export function lacksNames(view: View | null): boolean {
  return !view?.community?.namesKey && hasUnread(view);
}

/// Whether nothing here brings the key of a name, so somebody else has to.
export function namesClosed(view: View | null): boolean {
  return namesIn(view).includes(CLOSED);
}

/// `link`, an invite to the community `view` shows, with the key that opens
/// its names as its last part, once this device holds it. It stays after the
/// `#`, which browsers never send, so no server sees it.
export function withNames(link: string, view: View | null): string {
  const key = view?.community?.namesKey;
  const parts = link.slice(link.indexOf("#") + 1).split(".");
  // The code and the root come first; a link without its root names nothing
  // the key could belong to.
  if (!key || parts.length < 2 || parts.includes(key)) return link;
  return `${link}.${key}`;
}

/// The start of the id (hex) of somebody's account, which tells them from
/// others who go by a name like theirs: everybody chooses their own.
export const markOf = (id: string): string => id.slice(0, 12).replace(/(.{4})(?=.)/g, "$1 ");

/// Somebody whose name can't be read here.
const nameless = (id: string): string => `Someone ${id.slice(0, 8)}`;

/// Somebody banned: with the start of their id where nothing gives a name.
export const nameOfBan = ({ id, name }: NonNullable<View["community"]>["bans"][number]): string => name || nameless(id);

/// The name a device gave itself, for a sentence of the app's own: one line
/// of at most 40 characters, with no quotes or marks that turn the direction
/// of text, so whoever chose it can't write the sentence. Empty for none.
export function claimedName(label: string): string {
  const plain = label.replace(/[\p{C}\p{Zl}\p{Zp}"“”„‟«»＂″〝〞]/gu, "").trim();
  const letters = [...plain];
  return letters.length > 40 ? `${letters.slice(0, 39).join("")}…` : plain;
}

/// What a group without a name of its own is called, from who else is in it.
export function unnamedGroup(others: string[]): string {
  if (others.length === 0) return "New group";
  const named = others.slice(0, 2).join(others.length === 2 ? " and " : ", ");
  return `New group with ${named}${others.length > 2 ? ` and ${others.length - 2} more` : ""}`;
}
