// Counts, as shown and as said.



/// A number of unread messages or mentions, as a badge; its words are in
/// the label of what it marks.
export function Count({ n }: { n: number }) {
  return n > 0 ? <span className="count" aria-hidden="true">{n > 99 ? "99+" : n}</span> : null;
}

/// "3 mentions", for labels.
export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}
