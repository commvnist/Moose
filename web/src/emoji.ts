// Emoji: the common ones offered for reactions, and this member's own
// custom emoji. A custom emoji travels inside each message that uses it,
// as a small image sealed with the message, so readers need nothing from
// the server or from anyone else to show it.

import { APP } from "./shared/name";
import { chosenPicture, EMOJI_SIDE, FACE_SIDE, smallData } from "./paint";
import type { CustomEmoji } from "./shared/protocol";
import { client } from "./session";
import { OWN_EMOJI } from "./shared/storageNames";

/// The emoji offered first when reacting or writing.
export const COMMON = ["👍", "❤️", "😂", "😮", "😢", "🎉", "👀", "🙏", "🔥", "✅", "👏", "😅"];

/// The emoji last used on this device, the newest first. What someone answers
/// with says something of what they read: the worker keeps them sealed with
/// the account, and they go with it.
let last: string[] = [];
const LAST = 18;

client.onEmoji((used) => (last = used));
client.onRemoved(() => (last = []));

export const recent = () => last;

export function used(emoji: string) {
  last = [emoji, ...last.filter((e) => e !== emoji)].slice(0, LAST);
  client.request({ op: "keepEmoji", used: last }).catch((e: unknown) => console.error("moose: the emoji used weren't kept:", e));
}

/// The largest image a custom emoji may have, in bytes
/// (crates/client/src/messages/rich.rs MAX_EMOJI_BYTES).
export const MAX_EMOJI_BYTES = 8 * 1024;
/// Custom emoji one message carries at most (rich.rs MAX_EMOJI).
export const MAX_EMOJI = 10;
/// The side of the square a custom emoji is drawn into, in pixels.
const SIDE = 64;

const NAME = /^[A-Za-z0-9_]{2,32}$/;

export function validName(name: string): boolean {
  return NAME.test(name);
}

/// This device's custom emoji, by name.
export function library(): CustomEmoji[] {
  try {
    const kept = JSON.parse(localStorage.getItem(OWN_EMOJI) ?? "[]") as unknown;
    if (!Array.isArray(kept)) return [];
    return kept.filter(
      (e): e is CustomEmoji =>
        typeof e === "object" &&
        e !== null &&
        validName((e as CustomEmoji).name) &&
        typeof (e as CustomEmoji).type === "string" &&
        typeof (e as CustomEmoji).image === "string",
    );
  } catch {
    return [];
  }
}

function save(list: CustomEmoji[]) {
  try {
    localStorage.setItem(OWN_EMOJI, JSON.stringify(list));
  } catch (e) {
    // What was kept before stays.
    console.error("moose: the custom emoji weren't kept:", e);
    throw new Error("This browser's storage for the app is full, so this wasn't saved. The emoji you have are as they were.");
  }
  window.dispatchEvent(new Event("moose-emoji"));
}

/// Adds `emoji`, replacing one of the same name.
export function keep(emoji: CustomEmoji) {
  save([...library().filter((e) => e.name !== emoji.name), emoji]);
}

export function forget(name: string) {
  save(library().filter((e) => e.name !== name));
}

/// The custom emoji `text` names that `known` holds, each once, in the
/// order first named; at most `MAX_EMOJI`.
export function named(text: string, known: CustomEmoji[]): CustomEmoji[] {
  const byName = new Map(known.map((e) => [e.name, e]));
  const out = new Map<string, CustomEmoji>();
  for (const m of text.matchAll(/:([A-Za-z0-9_]{2,32}):/g)) {
    const e = byName.get(m[1]);
    if (e && !out.has(e.name) && out.size < MAX_EMOJI) out.set(e.name, e);
  }
  return [...out.values()];
}

/// The image of a custom emoji, as an address an <img> can show; null where
/// it isn't painted (paint.ts).
export function emojiUrl(e: { image: string }): string | null {
  return smallData(standard(e.image), EMOJI_SIDE);
}

/// The same of a link's picture.
export function previewUrl(image: string): string | null {
  return smallData(standard(image), FACE_SIDE);
}

function standard(b64url: string): string {
  const s = b64url.replace(/-/g, "+").replace(/_/g, "/");
  return s + "=".repeat((4 - (s.length % 4)) % 4);
}

export function toB64url(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/// Draws `file` into a small image no larger than `maxBytes`, so no
/// metadata or other bytes of the original travel with it. Throws a
/// message for the person when the file isn't an image this can read, or
/// can't be made small enough.
export async function shrink(
  file: Blob,
  side = SIDE,
  maxBytes = MAX_EMOJI_BYTES,
): Promise<{ type: string; image: string }> {
  const bitmap = await chosenPicture(file);
  if (!bitmap) throw new Error(`That file isn't an image ${APP} can read.`);
  const scale = Math.min(1, side / Math.max(bitmap.width, bitmap.height));
  const width = Math.max(1, Math.round(bitmap.width * scale));
  const height = Math.max(1, Math.round(bitmap.height * scale));
  const canvas = new OffscreenCanvas(width, height);
  const context = canvas.getContext("2d");
  if (!context) throw new Error("This device can't draw images.");
  context.drawImage(bitmap, 0, 0, width, height);
  bitmap.close();
  for (const [type, quality] of [
    ["image/webp", 0.9],
    ["image/webp", 0.7],
    ["image/png", undefined],
    ["image/jpeg", 0.8],
    ["image/jpeg", 0.5],
  ] as const) {
    const blob = await canvas.convertToBlob({ type, quality });
    // A browser that can't write a type writes PNG instead.
    if (blob.type !== type || blob.size > maxBytes) continue;
    return { type, image: toB64url(new Uint8Array(await blob.arrayBuffer())) };
  }
  throw new Error("That image is too detailed to make small enough. Try a simpler one.");
}
