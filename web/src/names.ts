import type { View } from "./protocol";

/// What a log shows for a name sealed under a key this device lacks
/// (comvoip-core `names`).
export const SEALED_PLACEHOLDERS = ["…", "⋯"];

/// `view` with a word in place of each name this device can't open yet. Its
/// key comes with the first sealed message it reads.
export function readable(view: View): View {
  const c = view.community;
  if (!c || c.namesKey) return view;
  for (const named of [...c.channels, ...c.categories, ...c.roles]) {
    if (SEALED_PLACEHOLDERS.includes(named.name)) named.name = "Loading…";
  }
  return view;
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
