// What is written and not yet sent, by place, channel and thread. A draft
// is the plaintext of an end-to-end encrypted message: the device keeps it
// only sealed, as it keeps its messages (store.ts), so that a restart or a
// crash loses at most the last second of it.

import { useSyncExternalStore } from "react";
import type { ChatMessage, Draft } from "./shared/protocol";
import { client } from "./session";

const drafts = new Map<string, Draft>();
/// Those written since the app was opened.
const begun = new Set<string>();
/// Those to be stored as they now are.
const changed = new Set<string>();
let timer = 0;

/// A draft is stored this long after it changes, with all that is typed
/// meanwhile.
const STORED_AFTER_MS = 1000;

/// The key a composer's draft is kept under.
export function draftKey(where: string, channel: number, thread: number | null | undefined): string {
  return `${where}\u0000${channel}\u0000${thread ?? ""}`;
}

export const ANSWERS_ANOTHER = "The message you took back was a reply to another message than the one in this field. It will go as part of this one.";

/// The field that holds `now` once `words`, a message, are back in it: what is
/// there stays. Two titles can't both be one, so the second goes with the
/// text; `lost` where it answered another message than the field does.
export function backTo(now: Draft | undefined, words: Draft): { draft: Draft; lost: boolean } {
  const title = now?.title || words.title;
  const replyTo = now?.replyTo ?? words.replyTo;
  const files = (now?.files ?? 0) + (words.files ?? 0);
  const tags = now?.tags?.length ? now.tags : words.tags;
  const text = [now?.text, words.title !== title && words.title, words.text].filter(Boolean).join("\n");
  return {
    draft: { text, ...(title ? { title } : {}), ...(tags?.length ? { tags } : {}), ...(replyTo ? { replyTo } : {}), ...(files ? { files } : {}) },
    lost: !!words.replyTo && replyTo?.id !== words.replyTo.id,
  };
}

/// What a draft needs of the message it answers.
export function answered(m: ChatMessage): NonNullable<Draft["replyTo"]> {
  return { id: m.id, sender: m.sender, ...(m.ref ? { ref: m.ref } : {}), ...(m.webhook != null ? { webhook: m.webhook } : {}), ...(m.webhookGone ? { webhookGone: true } : {}) };
}

export function keptDraft(key: string): Draft | undefined {
  return drafts.get(key);
}

/// Keeps `draft` under `key`; one that says nothing is forgotten, on the
/// device too, at once: what was sent must not come back.
export function keepDraft(key: string, draft: Draft) {
  if (draft.text || draft.title || draft.replyTo || draft.files) {
    const was = drafts.get(key);
    if (JSON.stringify(was) === JSON.stringify(draft)) return;
    drafts.set(key, draft);
    changed.add(key);
    begun.add(key);
    if (!was) told();
    if (!timer) timer = window.setTimeout(store, STORED_AFTER_MS);
  } else if (drafts.delete(key)) {
    changed.add(key);
    store();
    told();
  }
}

/// Forgets the draft under `key` as it is sent with `text`. It is erased on the
/// device once the message is kept there in its place (worker.ts `saveAlong`).
export function sentDraft(key: string, text: string) {
  drafts.delete(key);
  changed.delete(key);
  told();
  elsewhere.postMessage({ key, text } satisfies SentDraft);
}

/// A tab opened with the same words in its field would send them once more.
interface SentDraft {
  key: string;
  text: string;
}
const elsewhere = new BroadcastChannel("moose-sent-drafts");
const hearSent = new Set<(sent: SentDraft) => void>();
elsewhere.onmessage = ({ data }: MessageEvent<SentDraft>) => {
  const { key, text } = data;
  const mine = drafts.get(key);
  if (mine && !mine.files && mine.text.trim() === text) {
    drafts.delete(key);
    changed.delete(key);
    told();
  }
  for (const hear of hearSent) hear(data);
};
/// Calls `hear` where another tab sent what was a draft.
export function onDraftSent(hear: (sent: SentDraft) => void): () => void {
  hearSent.add(hear);
  return () => void hearSent.delete(hear);
}

/// Hands the worker what was typed since, to be kept.
export function store() {
  clearTimeout(timer);
  timer = 0;
  if (changed.size === 0) return;
  const now = Object.fromEntries([...changed].map((key) => [key, drafts.get(key) ?? null]));
  changed.clear();
  client.request({ op: "keepDrafts", drafts: now }).catch((e: unknown) => console.error("moose: a draft wasn't stored:", e));
}

// A phone may end the page once it is out of sight.
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "hidden") store();
});

// -- Edits under way --------------------------------------------------------

/// Kept with the drafts, each as one that names its message, under the place,
/// the channel and this with the message's number.
const EDITING = "\u0000editing ";
/// Those whose editor went as their channel was left or the app closed, by the
/// same key: they are there again when the person comes back.
const leftEdits = new Map<string, { ref: string | undefined; text: string; title?: string; began: number | undefined; here: boolean }>();
type Edited = Pick<ChatMessage, "id" | "channel" | "sender" | "ref" | "disappearsAfter">;
const editAt = (where: string, { channel, id }: Pick<Edited, "channel" | "id">) => `${where}\u0000${channel}${EDITING}${id}`;

/// A number for `text`, to tell whether a message still says the same. Its
/// words themselves aren't kept: it may have been edited to be rid of them.
export function saying(text: string): number {
  let [a, b] = [0xdeadbeef, 0x41c6ce57];
  for (let i = 0; i < text.length; i++) {
    a = Math.imul(a ^ text.charCodeAt(i), 2654435761);
    b = Math.imul(b ^ text.charCodeAt(i), 1597334677);
  }
  return ((b ^ (a >>> 16)) & 0x1fffff) * 2 ** 32 + ((a ^ (b >>> 13)) >>> 0);
}

/// What the message said, as `saying` has it, when what was left for it was
/// begun.
export const leftBegan = (where: string, m: Edited) => leftEdits.get(editAt(where, m))?.began;

/// What was written for `m`, which says `says`, a forum post titled `titled`.
/// A number can come to name another message, whose words these never become.
export function leftEdit(where: string, m: Edited, says: string, titled = ""): string | undefined {
  const left = leftEdits.get(editAt(where, m));
  return left && left.ref === m.ref && !m.disappearsAfter && (left.text !== says || (!!left.title && left.title !== titled)) ? left.text : undefined;
}

/// The title that was written for `m`, where that was changed.
export function leftTitle(where: string, m: Edited): string | undefined {
  const left = leftEdits.get(editAt(where, m));
  return left && left.ref === m.ref && !m.disappearsAfter ? left.title : undefined;
}

/// Keeps `text`, what is written for `m` as its editor stands open, on the
/// device; null, or one that disappears, is forgotten there. `began`: what
/// `m` said then, as `saying` has it.
export function writeEdit(where: string, m: Edited, text: string | null, began?: number, title?: string) {
  keepDraft(editAt(where, m), text === null || m.disappearsAfter ? { text: "" } : { text, ...(title ? { title } : {}), replyTo: { id: m.id, sender: m.sender, ref: m.ref }, began });
}

/// Keeps `text` for when the person comes back to `m`; null forgets it.
export function leaveEdit(where: string, m: Edited, text: string | null, began?: number, title?: string) {
  writeEdit(where, m, text, began, title);
  const at = editAt(where, m);
  if (text === null || m.disappearsAfter) {
    if (!leftEdits.delete(at)) return;
  } else leftEdits.set(at, { ref: m.ref, text, title, began, here: true });
  told();
}

/// The messages in `channel` of `where` with an edit that was left.
export function editsLeftIn(where: string, channel: number): number[] {
  const here = `${where}\u0000${channel}${EDITING}`;
  return [...leftEdits.keys()].flatMap((key) => (key.startsWith(here) ? [Number(key.slice(here.length))] : []));
}

/// An edit that was left, or the draft of a message.
export interface Left {
  key: string;
  kind: "edit" | "draft";
  where: string;
  channel: number;
  /// Left since the app was opened, so its channel was here then.
  here: boolean;
}
let allLeft: Left[] = [];
const hearing = new Set<() => void>();
function told() {
  const of = (kind: Left["kind"], key: string, here: boolean): Left => {
    const [where, channel] = key.split("\u0000");
    return { key, kind, where, channel: Number(channel), here };
  };
  allLeft = [
    ...[...leftEdits].map(([key, { here }]) => of("edit", key, here)),
    ...[...drafts.keys()].filter((key) => !key.includes(EDITING)).map((key) => of("draft", key, begun.has(key))),
  ];
  for (const hear of hearing) hear();
}
export const useLeft = () =>
  useSyncExternalStore(
    (hear) => {
      hearing.add(hear);
      return () => void hearing.delete(hear);
    },
    () => allLeft,
  );

/// The words left under `key`, as they are now.
export function wordsLeft(key: string): string {
  const { title, text } = leftEdits.get(key) ?? drafts.get(key) ?? { text: "" };
  return [title, text].filter(Boolean).join("\n");
}

/// The person has read what is left under `key`.
export function forgetLeft(key: string) {
  keepDraft(key, { text: "" });
  if (leftEdits.delete(key)) told();
}

client.onDrafts((kept) => {
  let some = false;
  for (const [key, draft] of Object.entries(kept)) {
    if (drafts.has(key)) continue;
    drafts.set(key, draft);
    some = true;
    if (!key.includes(EDITING) || !draft.replyTo) continue;
    leftEdits.set(key, { ref: draft.replyTo.ref, text: draft.text, title: draft.title, began: draft.began, here: false });
  }
  if (some) told();
});

// A message that was deleted or is over takes what was written for it along.
// What stands in an open editor goes to the message field (log/Messages.tsx).
client.onNotice((n) => {
  if (n.type !== "unnotify") return;
  for (const key of [...drafts.keys()]) {
    if (key.startsWith(`${n.place}\u0000`) && key.endsWith(`${EDITING}${n.message}`)) forgetLeft(key);
  }
});

client.onRemoved(() => {
  leftEdits.clear();
  drafts.clear();
  changed.clear();
  told();
});
