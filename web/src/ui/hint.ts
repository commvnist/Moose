import { useLayoutEffect, useState, type RefObject } from "react";

/// Firefox cuts the hint of a field with several lines without a word of it,
/// whatever a style sheet says; the others draw dots there.
const CUTS_BARE = CSS.supports("-moz-appearance", "none");

let ruler: CanvasRenderingContext2D | null = null;

/// `text` as far as it fits in `room` pixels in `font`, with dots if not all.
function cutTo(text: string, room: number, font: string): string {
  ruler ??= document.createElement("canvas").getContext("2d");
  if (!ruler || room <= 0) return text;
  ruler.font = font;
  const fits = (what: string) => ruler!.measureText(what).width <= room;
  if (fits(text)) return text;
  // By what is seen as one letter, so that no emoji is cut in two.
  const letters = [...new Intl.Segmenter().segment(text)].map((s) => s.segment);
  let [most, over] = [0, letters.length];
  while (over - most > 1) {
    const half = (most + over) >> 1;
    if (fits(`${letters.slice(0, half).join("").trimEnd()}…`)) most = half;
    else over = half;
  }
  return `${letters.slice(0, most).join("").trimEnd()}…`;
}

/// The hint for `field` that says `text`, as far as it is wide.
export function useHint(field: RefObject<HTMLTextAreaElement | null>, text: string): string {
  const [cut, setCut] = useState(text);
  useLayoutEffect(() => {
    const e = field.current;
    if (!CUTS_BARE || !e) return;
    const fit = () => {
      const { font, paddingLeft, paddingRight } = getComputedStyle(e);
      setCut(cutTo(text, e.clientWidth - parseFloat(paddingLeft) - parseFloat(paddingRight), font));
    };
    fit();
    const watch = new ResizeObserver(fit);
    watch.observe(e);
    void document.fonts.ready.then(fit);
    return () => watch.disconnect();
  }, [field, text]);
  return CUTS_BARE ? cut : text;
}
