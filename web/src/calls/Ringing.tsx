// A call coming in, wherever the app is.

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { RING_MS } from "../call";
import { PhoneIcon, PhoneOffIcon } from "../icons";
import type { ConversationTab } from "../protocol";
import { client } from "../session";
import { startRing } from "../sounds";
import { Avatar } from "../ui/Avatar";
import { calls, setRings, useCall } from "./live";
import { useView } from "./view";
import "../calls.css";

/// Keeps the card above what people press while it shows: what stands below
/// a log (the composer, with what is attached or replied to) and a call's
/// controls. The card alone moves.
function useClear() {
  const card = useRef<HTMLElement>(null);
  // A call that fills the window brings its controls to the foot of it.
  useView();
  // After every render, since the app may have opened another page.
  useLayoutEffect(() => {
    const at = card.current;
    if (!at) return;
    const logs = [...document.querySelectorAll(".messages")];
    const controls = [...document.querySelectorAll(".stage-foot")];
    const place = () => {
      at.removeAttribute("data-low");
      let own = at.getBoundingClientRect();
      let top = innerHeight;
      const clear = (e: Element | undefined) => {
        const r = e?.getBoundingClientRect();
        if (r && r.height > 0 && r.left < own.right && r.right > own.left) top = Math.min(top, r.top);
      };
      for (const log of logs) {
        let below = log.nextElementSibling;
        while (below && below.getBoundingClientRect().height === 0) below = below.nextElementSibling;
        clear(below ?? undefined);
      }
      controls.forEach(clear);
      const gap = parseFloat(getComputedStyle(at).right);
      // The picture goes first where the card is too high to stand above.
      if (own.height + 2 * gap > top) {
        at.setAttribute("data-low", "");
        own = at.getBoundingClientRect();
      }
      // On a screen still too low for both, the whole card shows.
      const room = innerHeight - own.height - 2 * gap;
      at.style.setProperty("--clear", `${Math.max(0, Math.min(innerHeight - top, room))}px`);
    };
    place();
    // A log gives way to whatever grows below it.
    const size = new ResizeObserver(place);
    for (const e of [...logs, ...controls]) size.observe(e);
    addEventListener("resize", place);
    return () => {
      size.disconnect();
      removeEventListener("resize", place);
    };
  });
  return card;
}

/// A conversation's call rings for a minute after it starts, until this
/// account joins it on any device or declines it: a direct call on any
/// device, a group's here.
export function Ringing({ conversations }: { conversations: ConversationTab[] }) {
  const card = useClear();
  const live = useCall((v) => v.call?.where);
  const liveTitle = useCall((v) => v.call?.title);
  // Calls that no longer ring here, by conversation and start.
  const [done, setDone] = useState<Set<string>>(new Set());
  const [now, setNow] = useState(Date.now());
  const ringing = conversations.filter(
    (c) =>
      c.call &&
      !c.call.mine &&
      c.call.canConnect &&
      c.call.startedAt !== null &&
      now - c.call.startedAt < RING_MS &&
      !done.has(`${c.key} ${c.call.startedAt}`) &&
      live !== c.key,
  );
  const next = Math.min(...ringing.map((c) => c.call!.startedAt! + RING_MS));
  useEffect(() => {
    if (!Number.isFinite(next)) return;
    const t = setTimeout(() => setNow(Date.now()), Math.max(0, next - Date.now()) + 50);
    return () => clearTimeout(t);
  }, [next]);
  // Screens arrive often; take the time afresh with each.
  useEffect(() => setNow(Date.now()), [conversations]);
  // Declined on another of this account's devices.
  useEffect(
    () =>
      client.onCall((where, event) => {
        if (event.type !== "callDeclined" || !event.mine) return;
        const call = conversations.find((c) => c.key === where)?.call;
        if (call) setDone((d) => new Set(d).add(`${where} ${call.startedAt}`));
      }),
    [conversations],
  );
  // A call this account has been in doesn't ring once it has left it.
  useEffect(() => {
    const been = conversations.filter((c) => c.call && (c.call.mine || live === c.key)).map((c) => `${c.key} ${c.call!.startedAt}`);
    setDone((d) => (been.every((k) => d.has(k)) ? d : new Set([...d, ...been])));
  }, [conversations, live]);
  const on = ringing.length > 0;
  useEffect(() => {
    if (!on) return;
    calls.warm();
    return startRing();
  }, [on]);
  const c = ringing[0];
  // The header leaves the offer to join to this card.
  const shown = c?.key ?? null;
  useLayoutEffect(() => {
    setRings(shown);
    return () => setRings(null);
  }, [shown]);
  const call = c?.call ?? null;
  const caller = call?.names[0] ?? "Someone";
  // The announcement goes to a live region that is always there, since a
  // region added with its text may not be read out.
  const announce = (
    <div className="visually-hidden" aria-live="assertive">
      {!c ? "" : c.kind === "group" ? `${caller} is calling ${c.name}` : `${caller} is calling`}
    </div>
  );
  if (!c || !call) return announce;
  const decline = () => {
    setDone((d) => new Set(d).add(`${c.key} ${call.startedAt}`));
    // A group's call goes on for the others, who aren't told.
    if (c.kind === "direct") {
      client
        .request({ op: "callNote", where: c.key, channel: call.channel, note: "declined" })
        .catch((e: unknown) => console.error("the caller couldn't be told that the call was declined", e));
    }
  };
  const answer = () => {
    void client.request({ op: "home", conversation: c.key });
    const { channel, canSpeak, canVideo, canShareScreen } = call;
    void calls.join({ where: c.key, channel, title: c.name, kind: c.kind, underWay: true, canSpeak, canVideo, canShareScreen });
  };
  return (
    // Not a modal dialog: it takes no focus from what the person is typing.
    <>
      {announce}
      <section ref={card} className="ringing" role="region" aria-label="Incoming call">
        <div className="ringing-who">
          <Avatar name={c.kind === "group" ? c.name : caller} of={c.kind === "group" ? c.key : call.address} size="large" />
          <div>
            <strong>{c.kind === "group" ? c.name : caller}</strong>
            <span className="muted">{c.kind === "group" ? `${caller} is calling` : "Incoming call"}</span>
          </div>
        </div>
        {liveTitle !== undefined && <p className="fine">Answering leaves your call in {liveTitle}.</p>}
        <div className="call-ways">
          <button className="danger" onClick={decline}>
            <PhoneOffIcon size={16} />
            Decline
          </button>
          <button className="primary accept" onClick={answer}>
            <PhoneIcon size={16} />
            Answer
          </button>
        </div>
      </section>
    </>
  );
}
