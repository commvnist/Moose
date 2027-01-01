// Sounds for what arrives, and telling what is being looked at.

import { useEffect, useRef } from "react";
import { useBlocked } from "../Blocking";
import { calls } from "../calls/live";
import { client } from "../session";
import { quietly } from "../ui/Notice";
import { play } from "../sounds";
import { isDndNow } from "../Status";
import { isQuiet } from "../PlaceMenu";
import { changes } from "../shared/expiry";
import type { ChatMessage, Screen, View } from "../shared/protocol";

/// The chime of a message arriving, unless this device is deafened in a
/// call, which hears nothing, or the account is at Do not disturb.
function chime() {
  if (!isDndNow() && !calls.snapshot().call?.deafened) play("messageIn");
}

/// How recent a message must be to chime: older ones arriving are history
/// being caught up on, not news.
const FRESH_SECONDS = 60;

/// Chimes for a message from someone else that lands in a channel of
/// `messages` other than the one `shown`, or in any while the app is in the
/// background. Only a channel's newest message counts, and only once it
/// replaces the newest seen before, so loading history never chimes.
export function useIncomingSound(where: string, messages: Record<number, ChatMessage[]>, view: View | null | undefined, shown: number | null) {
  const me = view?.me;
  const blocked = useBlocked();
  const newest = useRef<Map<number, number> | null>(null);
  useEffect(() => {
    const before = newest.current;
    const now = new Map<number, number>();
    let arrived = false;
    for (const [key, list] of Object.entries(messages)) {
      const m = list.at(-1);
      if (!m) continue;
      const channel = Number(key);
      now.set(channel, m.id);
      if (!before || before.get(channel) === m.id || m.sender === me || changes(m) !== undefined || m.deleted || blocked.has(m.sender) || isQuiet(where, channel)) continue;
      // By the server's clock, as this device's may be wrong.
      if (Date.now() / 1000 + (view?.serverAhead ?? 0) - m.serverTime > FRESH_SECONDS) continue;
      if (channel !== shown || document.hidden || !document.hasFocus()) arrived = true;
    }
    newest.current = now;
    if (arrived) chime();
  }, [messages, me, shown]);
}

/// Tells the worker what is shown, a channel of a server or a
/// conversation, and whether the page is seen, so what is seen is read.
export function useViewing(place: string, channel: number | null) {
  useEffect(() => {
    const say = () =>
      quietly(
        client.request({
          op: "viewing",
          place,
          channel,
          visible: document.visibilityState === "visible" && document.hasFocus(),
        }),
      );
    say();
    document.addEventListener("visibilitychange", say);
    window.addEventListener("focus", say);
    window.addEventListener("blur", say);
    return () => {
      document.removeEventListener("visibilitychange", say);
      window.removeEventListener("focus", say);
      window.removeEventListener("blur", say);
      quietly(client.request({ op: "viewing", place: null, channel: null, visible: false }));
    };
  }, [place, channel]);
}

/// Chimes when a server or conversation the person isn't looking at gets
/// new messages: as its unread mark appears.
export function useUnreadSound(screen: Screen) {
  const marked =
    screen.servers.filter((s) => s.unread && s.heard).length + (screen.home?.conversations.filter((c) => c.unread && c.heard).length ?? 0);
  const before = useRef(marked);
  useEffect(() => {
    if (marked > before.current) chime();
    before.current = marked;
  }, [marked]);
}
