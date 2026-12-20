// Names others chose, as they may stand beside the app's own words.

/// `name` without what would let it pass for something else: marks that turn
/// the direction of the text around it ("gpj.exe" for "exe.jpg"), and marks
/// stacked so high that they cover other lines. No language stacks more
/// than four.
export function legible(name: string): string {
  return name.replace(/[\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069]/g, "").replace(/(\p{M}{4})\p{M}+/gu, "$1");
}
