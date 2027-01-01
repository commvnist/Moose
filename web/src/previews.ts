// Link previews, made on the sender's device as they write and sealed into
// the message, so readers never fetch a link. Only the desktop app can
// fetch other sites (desktop/src/preview.js); a browser's page can't read
// them, so the website and the Android app send links without previews.

import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { parse, type Inline } from "./shared/markdown";
import { shrink } from "./emoji";
import type { LinkPreview } from "./shared/protocol";
import { platform } from "./platform";
import { hasDoor } from "./shared/links";
import { PREVIEWS } from "./shared/storageNames";

/// Whether this app can make previews at all.
export const canPreview = platform.canPreview;

/// Link previews one message carries at most (crates/client/src/messages/rich.rs).
const MAX_PREVIEWS = 3;
/// The largest preview image, in bytes (rich.rs MAX_PREVIEW_IMAGE_BYTES).
const MAX_IMAGE_BYTES = 16 * 1024;
/// How long writing pauses before its links are fetched.
const SETTLE_MS = 700;

const listeners = new Set<() => void>();
let allowed = canPreview && localStorage.getItem(PREVIEWS) === "on";

/// Whether the person lets this device fetch the links they write: not until
/// they turn it on, as the sites see this device's address.
export function usePreviewSetting(): boolean {
  return useSyncExternalStore(
    (changed) => {
      listeners.add(changed);
      return () => listeners.delete(changed);
    },
    () => allowed,
  );
}

export function setPreviewSetting(on: boolean) {
  allowed = canPreview && on;
  // Off is what it is where nothing is kept, which full storage can't refuse.
  if (!on) localStorage.removeItem(PREVIEWS);
  else {
    try {
      localStorage.setItem(PREVIEWS, "on");
    } catch {
      // Kept for this page only.
    }
  }
  for (const l of listeners) l();
}

/// The web links `text` holds, as written, each once.
function links(text: string): string[] {
  const out = new Set<string>();
  const walk = (nodes: Inline[]) => {
    for (const n of nodes) {
      if (typeof n === "string") continue;
      // The desktop would ask a private server itself, with its door.
      if (n.t === "link") hasDoor(n.text) || out.add(n.text);
      else if ("c" in n) walk(n.c);
    }
  };
  for (const b of parse(text)) {
    if (b.t === "p" || b.t === "quote") b.lines.forEach(walk);
    else if (b.t === "h") walk(b.c);
    else if (b.t === "ul" || b.t === "ol") b.items.forEach(walk);
  }
  return [...out];
}

async function made(url: string): Promise<LinkPreview | null> {
  const got = (await platform.preview(url).catch(() => null)) ?? null;
  if (!got) return null;
  let image = { imageType: "", image: "" };
  if (got.image) {
    try {
      const small = await shrink(new Blob([got.image.bytes as BlobPart], { type: got.image.type }), 160, MAX_IMAGE_BYTES);
      image = { imageType: small.type, image: small.image };
    } catch {
      // Sent without its image.
    }
  }
  return { url, title: got.title, description: got.description, site: got.site, ...image };
}

/// Fetches previews of the links in `draft` once writing settles, and
/// answers those ready for a text being sent.
export function useLinkPreviews(draft: string): (text: string) => LinkPreview[] {
  const on = usePreviewSetting();
  const cache = useRef(new Map<string, LinkPreview | null | "pending">());
  const [, setVersion] = useState(0);
  useEffect(() => {
    if (!on || !draft) return;
    const timer = setTimeout(() => {
      for (const url of links(draft).slice(0, MAX_PREVIEWS)) {
        if (cache.current.has(url)) continue;
        cache.current.set(url, "pending");
        void made(url).then((p) => {
          cache.current.set(url, p);
          setVersion((v) => v + 1);
        });
      }
    }, SETTLE_MS);
    return () => clearTimeout(timer);
  }, [draft, on]);
  return (text) => {
    if (!on) return [];
    return links(text)
      .slice(0, MAX_PREVIEWS)
      .flatMap((url) => {
        const p = cache.current.get(url);
        return p && p !== "pending" ? [p] : [];
      });
  };
}
