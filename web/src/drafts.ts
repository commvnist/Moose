/// Unsent drafts by place, channel and thread, for this tab's life only:
/// a draft is the plaintext of an end-to-end encrypted message, so it is
/// never written to storage the device keeps.
const drafts = new Map<string, string>();

/// The key a composer's draft is kept under.
export function draftKey(where: string, channel: number, thread: number | null | undefined): string {
  return `${where}\u0000${channel}\u0000${thread ?? ""}`;
}

export function keptDraft(key: string): string {
  return drafts.get(key) ?? "";
}

/// Keeps `text` under `key`; empty forgets it.
export function keepDraft(key: string, text: string) {
  if (text) drafts.set(key, text);
  else drafts.delete(key);
}
