// Read and unread: what the page shows and whether it is seen, how far each
// place was read, and the badges that follow from it.

import { changes } from "../shared/expiry";
import type { Badge, ChatMessage, HomeScreen } from "../shared/protocol";
import { numberOf } from "../shared/rich";
import { channelPlace, isMuted } from "../shared/levels";
import type { ReadMarks } from "../shared/store";
import { conns, findSpace, saved, sessionIn, active, atHome, selected, judged } from "./state";
import { type Keeper, type Space, type Unsettled, serverNow } from "./conn";
import { blocked } from "./people";
import { hub } from "./hub";
import type { NoticesService } from "./notices";

/// What reading asks of worker.ts.
interface Doors {
  notices: Pick<NoticesService, "placesNow" | "follows" | "levelOf">;
  unsettledIn: (where: string, k: Keeper, channel: number) => Unsettled | null;
}
let doors: Doors;

/// Sets up reading; before this, nothing is counted or marked.
export function startReading(from: Doors) {
  doors = from;
}

/// What the page shows and whether it is seen, as it last said.
export let viewing: { place: string | null; channel: number | null; visible: boolean } = {
  place: null,
  channel: null,
  visible: false,
};
export function setViewing(to: typeof viewing) {
  viewing = to;
}
/// Read marks moved since they were last saved: saved a little later, so
/// a busy channel shown doesn't save the account at every message.
export let readTimer: ReturnType<typeof setTimeout> | null = null;
export function setReadTimer(to: typeof readTimer) {
  readTimer = to;
}

function readSoon() {
  readTimer ??= setTimeout(() => {
    readTimer = null;
    void hub.persist();
  }, 2000);
}

/// Places first counted before the server's time was known, by this device's
/// clock alone: put right once it is.
const unclocked = new Set<string>();

export function marksOf(place: string, k: Keeper): ReadMarks | null {
  if (!saved) return null;
  saved.read ??= {};
  const ahead = k.screen.view?.serverAhead ?? null;
  let marks = saved.read[place];
  if (!marks) {
    marks = saved.read[place] = { since: Math.floor(serverNow(k)), channels: {} };
    // Counted anew by the server's time, it needs no putting right.
    if (ahead === null) unclocked.add(place);
    else unclocked.delete(place);
    readSoon();
  } else if (ahead !== null && unclocked.delete(place)) {
    marks.since += Math.floor(ahead);
    readSoon();
  }
  return marks;
}

/// Marks read what the page shows while it is seen: the channel shown on
/// the server shown, or every channel of the conversation shown.
export function markSeen() {
  if (!viewing.visible || !viewing.place) return;
  const place = atHome ? selected : active;
  if (place !== viewing.place) return;
  const k = atHome ? findSpace(place) : conns.get(place);
  const marks = k && marksOf(place, k);
  if (!k || !marks) return;
  const channels = atHome ? Object.keys(k.screen.messages).map(Number) : viewing.channel === null ? [] : [viewing.channel];
  for (const channel of channels) {
    const anew = doors.unsettledIn(place, k, channel);
    if (anew) {
      // How far the person read of what came since; the mark itself waits.
      const { read } = saved!.anew![place];
      const last = Math.max(...(anew.fresh.get(channel) ?? []));
      if (last > (read[channel] ?? -1)) {
        read[channel] = last;
        readSoon();
      }
      continue;
    }
    const newest = k.screen.messages[channel]?.at(-1)?.id;
    if (newest !== undefined && (marks.channels[channel] ?? -1) < newest) {
      marks.channels[channel] = newest;
      readSoon();
    }
  }
}

/// Whether `m` counts as read while its channel is unsettled: from before by
/// the mark from before (`last`, or `since`), what came since only as the
/// person read it here.
function isReadAnew(where: string, anew: Unsettled, last: number | undefined, since: number, m: ChatMessage): boolean {
  if (anew.fresh.get(m.channel)?.has(m.id) && !anew.had.has(`${m.channel}:${m.id}`)) return m.id <= (saved!.anew![where].read[m.channel] ?? -1);
  // By the number it had, though another has that now.
  return last === undefined ? m.serverTime <= since : numberOf(m) <= last;
}

/// The unread messages of a community or conversation by channel, and
/// in all. A message is unread when another member sent it after the
/// channel's read mark, or, in a channel never shown, after the place was
/// first counted: one that arrives with history after a time offline
/// counts as much as one that arrives live.
export function badges(place: string, k: Keeper): { channels: Record<number, Badge>; count: number; mentions: number } {
  const out = { channels: {} as Record<number, Badge>, count: 0, mentions: 0 };
  const me = k.screen.view?.me;
  const marks = me ? marksOf(place, k) : null;
  if (!me || !marks) return out;
  const session = k.screen.view?.community ? sessionIn(k) : null;
  const now = Date.now();
  // A conversation's own mute is shown on its row (`conversationBadge`).
  const all = conns.has(place) && isMuted(doors.notices.placesNow().get(place), now);
  for (const [key, list] of Object.entries(k.screen.messages)) {
    const channel = Number(key);
    const last = marks.channels[channel];
    const anew = doors.unsettledIn(place, k, channel);
    const muted = all || isMuted(doors.notices.placesNow().get(channelPlace(place, channel)), now);
    if (session) {
      list.forEach((m, i) => {
        if (m.mention !== undefined) return;
        const mention = m.sender !== me && session.mentions_me(channel, m.sender, m.text, Date.now());
        list[i] = { ...m, mention };
        if (judged.has(m)) judged.add(list[i]);
      });
    }
    let badge: Badge | null = null;
    for (let i = list.length - 1; i >= 0; i--) {
      const m = list[i];
      // Read before it was sent again.
      if (m.was?.read) continue;
      if (anew) {
        if (isReadAnew(place, anew, last, marks.since, m)) continue;
      } else if (last === undefined ? m.serverTime <= marks.since : m.id <= last) break;
      // Reactions and edits change messages already counted; a call
      // declined was told to its caller as it happened.
      if (m.sender === me || changes(m) !== undefined || m.deleted || m.call === "declined" || blocked().has(m.sender)) continue;
      badge ??= out.channels[channel] = { count: 0, mentions: 0, ...(muted ? { muted } : {}) };
      badge.count += 1;
      if (m.mention || (m.thread && !muted && doors.notices.follows(place, k, channel, m.thread))) badge.mentions += 1;
    }
    if (badge) {
      if (!muted) out.count += badge.count;
      out.mentions += badge.mentions;
    }
  }
  return out;
}

export function conversationBadge(
  key: string,
  space: Space | null,
): Pick<HomeScreen["conversations"][number], "unread" | "count" | "mentions" | "muted" | "heard"> {
  const muted = isMuted(doors.notices.placesNow().get(key), Date.now());
  if (!space) return { unread: false, count: 0, mentions: 0, muted, heard: false };
  const b = badges(key, space);
  const unread = b.count > 0 && !(atHome && selected === key);
  return { unread, count: b.count, mentions: b.mentions, muted, heard: !muted && doors.notices.levelOf(key, true) === "all" };
}
