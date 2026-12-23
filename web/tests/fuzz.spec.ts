// What others wrote, changed at random: reading it takes no time and gives
// only what the app expects of it. scripts/mutate.mjs says how to run a
// failure again.

import { test, expect } from "@playwright/test";
import { fuzz, mutated, quickest } from "../../scripts/mutate.mjs";
import { looks, visible, webLink } from "../src/clean";
import { parseHost, parseInvite } from "../src/links";
import { claimedName, readable, unnamedGroup, withNames } from "../src/names";
import type { View } from "../src/protocol";
import { MAX_FORMATTED, parse, type Inline } from "../src/markdown";

const WRITTEN = [
  "**bold** __under *both*__ ~~gone~~ ||hidden|| _it_ `code` :wave: \\* https://example.com/a?b#c.",
  "# Title\n## Smaller\n- one\n- two\n1. first\n2. second\n> said\n> again\n```js\nlet a = 1;\n```\nend",
  "[text](https://example.com) <https://user:pass@example.com:8443/x> http://[::1]/",
  "Ana\u202egnp\u200b \u0645\u06cc\u200c\u062e\u0648\u0627\u0647\u0645 \u{1f469}\u200d\u{1f469}\u200d\u{1f467} e\u0301\u0301\u0301\u0301\u0301\u0301",
  "\u0430\u0440\u0440\u04cf\u0435 paypaI rn vv \u0391\u039d\u039d\u0391",
];
const LINKS = [
  "https://chat.example.org/invite#AQEBAQEBAQEBAQEBAQEBAQE.c29tZXJvb3Q.7",
  "https://chat.example.org:8443/invite#code",
  "https://user:pass@b\u00fccher.example/a/b?c=d#e",
  "http://xn--bcher-kva.example/",
  "chat.example.org:8443",
  "javascript:alert(1)//https://example.com",
];
/// How long one reader may take over one text, in milliseconds.
const MOST = 100;

const isWeb = (href: string) => ["http:", "https:"].includes(new URL(href).protocol);

function quick(what: string, run: (attempt: number) => void) {
  const took = quickest(run, MOST);
  if (took >= MOST) throw new Error(`${what} took ${Math.round(took)} ms`);
}

function links(nodes: Inline[]): string[] {
  return nodes.flatMap((n) => (typeof n === "string" || n.t === "code" || n.t === "emoji" ? [] : n.t === "link" ? [n.href] : links(n.c)));
}

/// A name without the joiners between its letters, each letter whole.
const letters = (name: string) => name.replace(/[\u200c\u200d\ufe0f]/g, "").normalize("NFC");

// links.ts reads the address this app came from.
test.beforeAll(() => {
  Object.assign(globalThis, { location: { protocol: "https:" } });
});
test.afterAll(() => {
  Reflect.deleteProperty(globalThis, "location");
});

test("a message is formatted in no time, and links only to the web", () => {
  fuzz((next) => {
    const text = mutated(next, WRITTEN, MAX_FORMATTED);
    quick("parse", () => parse(text));
    for (const block of parse(text)) {
      const lines = block.t === "pre" ? [] : block.t === "h" ? [block.c] : "items" in block ? block.items : block.lines;
      for (const href of lines.flatMap(links)) expect(isWeb(href)).toBe(true);
    }
  });
});

test("a name is cleaned in no time, and a second time keeps its letters", () => {
  fuzz((next) => {
    const name = mutated(next, WRITTEN, MAX_FORMATTED);
    quick("visible", () => visible(name));
    // It keeps the last answers: each try asks for a new one.
    quick("looks", (attempt) => looks(name + " ".repeat(attempt)));
    expect(letters(visible(visible(name)))).toBe(letters(visible(name)));
  });
});

test("a device's name stands in a sentence as one short line without quotes", () => {
  fuzz((next) => {
    const label = mutated(next, WRITTEN, MAX_FORMATTED);
    quick("claimedName", () => claimedName(label));
    const name = claimedName(label);
    expect([...name].length).toBeLessThanOrEqual(40);
    expect(name).not.toMatch(/["\u201c\u201d\u201e\n\r\u2028\u2029\u202a-\u202e\u2066-\u2069]/);
    unnamedGroup([label, name, label]);
  });
});

test("an invite gains the names key once, and names without one say so", () => {
  const seen = (namesKey: string, name: string) =>
    ({ community: { namesKey, channels: [{ name }], categories: [], roles: [{ name: "\u2026" }] } }) as unknown as View;
  fuzz((next) => {
    const link = mutated(next, LINKS, MAX_FORMATTED);
    const once = withNames(link, seen("bmFtZXM", ""));
    expect(once.startsWith(link)).toBe(true);
    expect(withNames(once, seen("bmFtZXM", ""))).toBe(once);
    const shown = readable(seen("", link)).community;
    expect(shown?.channels[0]?.name).toBe(link);
    expect(shown?.roles[0]?.name).toBe("Loading\u2026");
  });
});

test("a link is read in no time, and opens only the web", () => {
  fuzz((next) => {
    const text = mutated(next, LINKS, MAX_FORMATTED);
    quick("webLink", () => webLink(text));
    quick("parseInvite", () => parseInvite(text));
    quick("parseHost", () => parseHost(text));
    const link = webLink(text);
    if (link) expect(isWeb(link.href)).toBe(true);
    const invite = parseInvite(text);
    if (invite) expect(parseHost(invite.host)).toBe(invite.host);
    const host = parseHost(text);
    if (host) expect(parseHost(host)).toBe(host);
  });
});
