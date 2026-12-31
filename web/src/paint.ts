// Which pictures are painted, and the addresses the page paints them from.
// What a picture takes once painted has nothing to do with the size of its
// file, so every picture's address is made here, by the size it says it has,
// or it isn't shown.

import { useLayoutEffect, useState, type RefObject } from "react";
import { bytesOf } from "./shared/bytes";
import { desktop } from "./desktop";
import { pictureSize, type PictureSize } from "./pictureSize";
import { IMAGE_MAX } from "./shared/protocol";

/// The types painted from others: a browser runs nothing in any of them, as
/// it does in SVG.
const FROM_OTHERS: string[] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// The sides at most of an emoji, and of a link's or a person's picture: twice
/// and more what the app makes them of, which doesn't move. A screen can be
/// full of them, dozens to a message.
export const EMOJI_SIDE = 128;
export const FACE_SIDE = 256;
/// Points of a picture attached to a message: a camera of 50 megapixels makes
/// up to 8192 x 6144. And of one that moves, all of which is drawn anew many
/// times a second.
const LARGE = 52_000_000;
const MOVING = 4_000_000;
const MOST_FRAMES = 10_000;
/// Browsers draw no picture longer than about this.
const LONGEST = 32_000;
/// A camera's or a program's JPEG has about ten.
const MOST_PASSES = 64;
/// Points of a picture people choose themselves, to make a small one of: more
/// than the largest cameras' usual pictures have.
const CHOSEN = 120_000_000;
const CHOSEN_BYTES = 250_000_000;
/// A picture of more points than this is shown in a conversation by a copy
/// with this longer side: as sharp as its room there (pictures.ts) can be on a
/// phone.
const COPIED = 2_000_000;
const COPY_SIDE = 1024;

/// A picture that isn't painted, and why, in words for a person.
export class NotPainted extends Error {}

const UNREADABLE = "This file isn't a picture that can be shown here.";
const TOO_LARGE = "This picture is too large to show here.";

const points = (s: PictureSize) => s.width * s.height;
const isSmall = (s: PictureSize | null, side: number): s is PictureSize => !!s && FROM_OTHERS.includes(s.type) && Math.max(s.width, s.height) <= side && s.frames === 1 && s.passes <= MOST_PASSES;
const isSane = (s: PictureSize, most: number) => points(s) <= most && Math.max(s.width, s.height) <= LONGEST && s.passes <= MOST_PASSES;

/// The address of a small picture given as base64, at most `side` wide and
/// high, or null for one that isn't painted.
export function smallData(base64: string, side: number): string | null {
  let bytes;
  try {
    bytes = bytesOf(atob(base64));
  } catch {
    return null;
  }
  const size = pictureSize(bytes);
  // Said to be what it is: a browser goes by that for SVG alone.
  return isSmall(size, side) ? `data:${size.type};base64,${base64}` : null;
}

/// The address of a person's picture, likewise, to be revoked once it no longer shows.
export function smallUrl(bytes: Uint8Array<ArrayBuffer>): string | null {
  const size = pictureSize(bytes);
  return isSmall(size, FACE_SIDE) ? URL.createObjectURL(new Blob([bytes], { type: size.type })) : null;
}

/// An address to paint from, and how much is painted.
export interface Painted {
  url: string;
  points: number;
  /// A copy for where it shows small.
  small?: { url: string; points: number };
}

async function sized(file: Blob): Promise<{ whole: Painted; size: PictureSize }> {
  if (file.size > IMAGE_MAX) throw new NotPainted(TOO_LARGE);
  const size = pictureSize(new Uint8Array(await file.arrayBuffer()));
  if (!size || !FROM_OTHERS.includes(size.type)) throw new NotPainted(UNREADABLE);
  const moves = size.frames > 1;
  if (!isSane(size, moves ? MOVING : LARGE) || size.frames > MOST_FRAMES) throw new NotPainted(TOO_LARGE);
  // The picture before and after is there with one that moves.
  return { whole: { url: URL.createObjectURL(new Blob([file], { type: size.type })), points: points(size) * (moves ? 3 : 1) }, size };
}

/// The address of a picture attached to a message, to be revoked once it no
/// longer shows. Rejects with `NotPainted`.
export const largeUrl = async (file: Blob): Promise<Painted> => (await sized(file)).whole;

/// The same for a conversation, with a small copy of one that would take much
/// more than it needs there. `wanted`: whether it is on the page still.
export async function shownUrl(file: Blob, wanted: () => boolean): Promise<Painted> {
  const { whole, size } = await sized(file);
  if (size.frames > 1 || whole.points <= COPIED || Math.max(size.width, size.height) > 3 * Math.min(size.width, size.height)) return whole;
  const small = await inTurn(whole.points, wanted, () => copyOf(file, size)).catch(() => null);
  return small ? { ...whole, small } : whole;
}

/// A picture someone chose themselves, to draw a small one from: `close` it.
/// Null where it is none this browser reads. Throws `NotPainted` for one too
/// large to open.
export async function chosenPicture(file: Blob): Promise<ImageBitmap | null> {
  const large = () => new NotPainted("That picture is too large to open here. Make it smaller first, or choose another.");
  if (file.size > CHOSEN_BYTES) throw large();
  const size = pictureSize(new Uint8Array(await file.arrayBuffer()));
  if (!size) return null;
  if (!isSane(size, CHOSEN)) throw large();
  return createImageBitmap(file).catch(() => null);
}

async function copyOf(file: Blob, size: PictureSize): Promise<Painted> {
  // Its height follows, also of one that was turned as it was taken.
  const bitmap = await createImageBitmap(file, { resizeWidth: Math.round((size.width * COPY_SIDE) / Math.max(size.width, size.height)), resizeQuality: "medium" });
  try {
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    canvas.getContext("2d")!.drawImage(bitmap, 0, 0);
    const copy = await canvas.convertToBlob({ type: size.type === "image/jpeg" ? "image/jpeg" : "image/webp", quality: 0.9 });
    return { url: URL.createObjectURL(copy), points: bitmap.width * bitmap.height };
  } finally {
    bitmap.close();
  }
}

/// Those waiting to be copied. One at a time, as each is whole in memory
/// meanwhile.
const copies: { points: number; wanted(): boolean; go(): void }[] = [];
let copying = false;

async function inTurn<T>(points: number, wanted: () => boolean, work: () => Promise<T>): Promise<T> {
  if (copying) await new Promise<void>((go) => copies.push({ points, wanted, go }));
  copying = true;
  try {
    return await work();
  } finally {
    // Those still on the page before those scrolled past, the smallest first,
    // so that few wait for a huge one.
    copies.sort((a, b) => Number(b.wanted()) - Number(a.wanted()) || a.points - b.points);
    const next = copies.shift();
    if (next) next.go();
    else copying = false;
  }
}

// -- Together ---------------------------------------------------------------------

/// Points of the attached pictures painted at once, wherever they are on the
/// page: on a computer 200 million, 800 MB. A phone's system ends an app that
/// takes so much, and `memory`, in GB, isn't what is free. One of the largest
/// always fits. One being copied comes on top for as long as that takes.
export function mostTogether(memory: number | undefined, phone: boolean): number {
  if (phone || (memory ?? 8) <= 2) return 60_000_000;
  return (memory ?? 8) < 8 ? 120_000_000 : 200_000_000;
}

let most = 0;
const together = () =>
  (most ||= mostTogether(
    (navigator as { deviceMemory?: number }).deviceMemory,
    // Some phones say they hover, for their pen, and a tablet that it is a computer.
    !desktop && (/Android|Mobi/.test(navigator.userAgent) || matchMedia("(pointer: coarse) and (hover: none)").matches),
  ));

interface Wish {
  from: string;
  points: number;
  /// Whether it is in view.
  seen: boolean;
  tell(has: boolean): void;
}
/// The attached pictures on the page, the first there first.
const wishes = new Map<Element, Wish>();

/// Those in view come first. Room is shared between those who sent them, each
/// one's smallest first: a picture waits behind all that take less together
/// with its sender's smaller ones. So however many one person sends, others'
/// first ones show.
function share() {
  const sums = new Map<string, number>();
  const ranked = [...wishes.values()]
    .sort((a, b) => Number(b.seen) - Number(a.seen) || a.points - b.points)
    .map((wish) => {
      const sum = (sums.get(wish.from) ?? 0) + wish.points;
      sums.set(wish.from, sum);
      return { wish, sum };
    })
    .sort((a, b) => Number(b.wish.seen) - Number(a.wish.seen) || a.sum - b.sum);
  let left = together();
  for (const { wish } of ranked) {
    left -= wish.points;
    wish.tell(left >= 0);
  }
}

let watcher: IntersectionObserver | null = null;
const watch = () =>
  (watcher ??= new IntersectionObserver((all) => {
    for (const e of all) {
      const wish = wishes.get(e.target);
      if (wish) wish.seen = e.isIntersecting;
    }
    share();
  }));

/// Whether a picture of so many points that `from` sent may be painted now in
/// `box`, beside the others on the page. Null: it isn't there yet, or no
/// longer.
export function useRoomToPaint(from: string, points: number | null, box: RefObject<Element | null>): boolean {
  const [has, setHas] = useState(false);
  // Before anything is painted.
  useLayoutEffect(() => {
    if (points === null) return;
    const at = box.current!;
    wishes.set(at, { from, points, seen: false, tell: setHas });
    watch().observe(at);
    share();
    return () => {
      watch().unobserve(at);
      wishes.delete(at);
      share();
    };
  }, [from, points, box]);
  return has && points !== null;
}
