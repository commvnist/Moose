import { useEffect, useState } from "react";

/// `rows` in the order they had as a press on their list began, until it
/// ends, and what the list needs for it: a row that moves away between the
/// press and its release gets no click, and what was pressed doesn't open.
/// One that came meanwhile stands last.
export function useHeldOrder<Row extends { key: string }>(rows: Row[]): [Row[], { onPointerDownCapture: () => void }] {
  const [held, setHeld] = useState<string[] | null>(null);
  useEffect(() => {
    if (!held) return;
    // The click comes after the release.
    const ends = () => setTimeout(() => setHeld(null));
    const over = ["pointerup", "pointercancel", "blur"];
    for (const type of over) addEventListener(type, ends);
    return () => {
      for (const type of over) removeEventListener(type, ends);
    };
  }, [held]);
  const place = ({ key }: Row) => (held!.indexOf(key) + 1 || held!.length + 1);
  return [held ? [...rows].sort((a, b) => place(a) - place(b)) : rows, { onPointerDownCapture: () => setHeld(rows.map((r) => r.key)) }];
}
