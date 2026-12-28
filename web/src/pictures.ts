// The room kept for a picture or video before it is fetched, so nothing
// moves when it comes.

import { largeUrl } from "./paint";

/// The most a picture takes in a conversation, in pixels, and the least a
/// side of it has, which is also the least that can be tapped.
export const ROOM = { width: 352, height: 304 };
const LEAST = 44;
/// The room of one whose size isn't known.
export const UNKNOWN = { width: 320, height: 240 };
/// Beyond this a side is no picture's.
const MOST = 100_000;

/// The room for a picture said to be `width` by `height` pixels. Both are
/// another person's word: what is no size, and a shape too thin to show,
/// gives null, and it gets the room of one that isn't known. The picture is
/// fitted whole into its room, so one that is of another shape than said
/// stands in it with bars, and moves nothing.
export function roomFor(width: unknown, height: unknown): { width: number; height: number } | null {
  if (!usable(width) || !usable(height)) return null;
  const scale = Math.min(1, ROOM.width / width, ROOM.height / height);
  const room = { width: Math.round(width * scale), height: Math.round(height * scale) };
  if (Math.min(width, height) * scale < 1) return null;
  return { width: Math.max(room.width, LEAST), height: Math.max(room.height, LEAST) };
}

function usable(side: unknown): side is number {
  return typeof side === "number" && Number.isInteger(side) && side > 0 && side <= MOST;
}

/// The size of the picture or video in `file` as this browser shows it,
/// turned as the camera was held; null where it can't tell.
export async function sizeOf(file: File): Promise<{ width: number; height: number } | null> {
  const video = file.type.startsWith("video/");
  if (!video && !file.type.startsWith("image/")) return null;
  // One that isn't shown needs no room.
  const url = video ? URL.createObjectURL(file) : await largeUrl(file).then((p) => p.url, () => null);
  if (!url) return null;
  try {
    const size = await new Promise<{ width: number; height: number } | null>((resolve) => {
      setTimeout(() => resolve(null), 3000);
      if (video) {
        const v = document.createElement("video");
        v.preload = "metadata";
        v.onloadedmetadata = () => resolve({ width: v.videoWidth, height: v.videoHeight });
        v.onerror = () => resolve(null);
        v.src = url;
      } else {
        const i = new Image();
        i.onload = () => resolve({ width: i.naturalWidth, height: i.naturalHeight });
        i.onerror = () => resolve(null);
        i.src = url;
      }
    });
    return size && size.width > 0 && size.height > 0 ? size : null;
  } finally {
    URL.revokeObjectURL(url);
  }
}
