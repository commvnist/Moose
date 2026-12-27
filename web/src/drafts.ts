// What is written and not yet sent, by place, channel and thread. A draft
// is the plaintext of an end-to-end encrypted message: the device keeps it
// only sealed, as it keeps its messages (store.ts), so that a restart or a
// crash loses at most the last second of it.

import type { ChatMessage, Draft } from "./protocol";
import { client } from "./session";

const drafts = new Map<string, Draft>();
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
    if (JSON.stringify(drafts.get(key)) === JSON.stringify(draft)) return;
    drafts.set(key, draft);
    changed.add(key);
    if (!timer) timer = window.setTimeout(store, STORED_AFTER_MS);
  } else if (drafts.delete(key)) {
    changed.add(key);
    store();
  }
}

/// Forgets the draft under `key` as it is sent. It is erased on the device
/// once the message is kept there in its place (worker.ts `saveAlong`).
export function sentDraft(key: string) {
  drafts.delete(key);
  changed.delete(key);
}

function store() {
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

client.onDrafts((kept) => {
  for (const [key, draft] of Object.entries(kept)) if (!drafts.has(key)) drafts.set(key, draft);
});
/// Edits under way when their channel was left, by place and message:
/// they are there again when the person comes back, and only for as long as the
/// page is open.
const leftEdits = new Map<string, { ref: string | undefined; text: string }>();
type Edited = Pick<ChatMessage, "id" | "ref" | "disappearsAfter">;
const editAt = (where: string, id: number) => `${where}\u0000${id}`;
/// What was written for `m`. A number can come to name another message, whose
/// words these never become.
export function leftEdit(where: string, m: Edited): string | undefined {
  const at = editAt(where, m.id);
  const left = leftEdits.get(at);
  if (left && (left.ref !== m.ref || m.disappearsAfter)) leftEdits.delete(at);
  return leftEdits.get(at)?.text;
}
export function leaveEdit(where: string, { id, ref }: Edited, text: string | null) {
  if (text === null) leftEdits.delete(editAt(where, id));
  else leftEdits.set(editAt(where, id), { ref, text });
}

client.onRemoved(() => {
  leftEdits.clear();
  drafts.clear();
  changed.clear();
});
