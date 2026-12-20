// Keeps every colour, size and time of the interface in web/src/tokens.css.
// Without an argument it checks, and is part of `npm run check`: that no
// other style states a value of its own, that every token used exists, and
// that the copies the desktop app's own pages load are up to date.
//
//   node scripts/styles.mjs            check
//   node scripts/styles.mjs --write    write the copies again
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const at = (path) => fileURLToPath(new URL(`../../${path}`, import.meta.url));
const read = (path) => readFileSync(at(path), "utf8").replace(/\r\n/g, "\n");
const SOURCE = "web/src/tokens.css";
const CARD = "web/src/card.css";

/// The arguments of a CSS function, split at its own commas.
function args(text) {
  const parts = [""];
  let depth = 0;
  for (const ch of text) {
    if (ch === "," && depth === 0) parts.push("");
    else parts[parts.length - 1] += ch;
    depth += ch === "(" ? 1 : ch === ")" ? -1 : 0;
  }
  return parts.map((p) => p.trim());
}

/// `css` with each light-dark() read as `theme` (0 light, 1 dark).
function themed(css, theme) {
  for (let i; (i = css.indexOf("light-dark(")) !== -1; ) {
    let end = i + "light-dark(".length;
    for (let depth = 1; depth > 0; end++) depth += css[end] === "(" ? 1 : css[end] === ")" ? -1 : 0;
    css = css.slice(0, i) + args(css.slice(i + "light-dark(".length, end - 1))[theme] + css.slice(end);
  }
  return css;
}

/// The tokens for pages served as written, with no build to make them fit
/// older browsers: light, then dark under its media query. They follow the
/// system: the choice of a theme is the web app's.
function copy(css) {
  const rules = css.replace(/[ \t]*\/\*[\s\S]*?\*\/\n?/g, "").replace(/:root\[data-theme[^}]*\}\n*/g, "");
  const dark = rules.split("\n").filter((l) => l.includes("light-dark(")).map((l) => `  ${themed(l, 1)}`);
  const out = `${themed(rules, 0).trim()}\n\n@media (prefers-color-scheme: dark) {\n  :root {\n${dark.join("\n")}\n  }\n}\n`;
  return `/* Written by web/scripts/styles.mjs from ${SOURCE}: change that, then\n   run \`node scripts/styles.mjs --write\` in web/. */\n${out.replace(/^\s*\n(?=\s*(--|color))/gm, "")}`;
}

const tokens = read(SOURCE);
const COPIES = {
  "desktop/src/setup/tokens.css": copy(tokens),
  "desktop/src/picker/tokens.css": copy(tokens),
  "desktop/src/setup/card.css": `/* Written by web/scripts/styles.mjs from ${CARD}: change that, then\n   run \`node scripts/styles.mjs --write\` in web/. */\n\n${read(CARD).replace(/^\/\*[^]*?\*\/\n+/, "")}`,
};
if (process.argv.includes("--write")) for (const [path, text] of Object.entries(COPIES)) writeFileSync(at(path), text);

const wrong = [];
for (const [path, text] of Object.entries(COPIES)) {
  let now = "";
  try {
    now = read(path);
  } catch {}
  if (now !== text) wrong.push(`${path} isn't as made from web/src: run "node scripts/styles.mjs --write" in web/`);
}

const EM = /^[\d.]+em$/;
const STEP = /^(var\(--space-\d+\)|0|auto|-?1px|calc\(.*\)|max\(.*\)|env\(.*\))$/;
const words = (v) => v.match(/(?:[^\s(]+\([^()]*(?:\([^()]*(?:\([^()]*\)[^()]*)*\)[^()]*)*\)|[^\s]+)/g) ?? [];
/// What a declaration may say, by the property. `em` sizes follow the text
/// they stand in (code and emoji inside a message).
const RULES = [
  [/^font-size$/, (v) => /^(var\(--text-\w+\)|inherit|calc\(100% \* var\(--text-scale\)\))$/.test(v) || EM.test(v), "a --text- size"],
  [/^line-height$/, (v) => /^(var\(--line-\w+\)|inherit|1)$/.test(v), "a --line- height"],
  [/^font-weight$/, (v) => /^(var\(--(regular|medium|strong)\)|inherit)$/.test(v), "a weight token"],
  [/^font(-family)?$/, (v) => /^(var\(--(font|mono)\)|inherit)$/.test(v), "--font or --mono"],
  [/^letter-spacing$/, (v) => /^(var\(--caps\)|normal|0\.3em)$/.test(v), "--caps"],
  [/^border(-\w+)*-radius$/, (v) => words(v).every((w) => /^(var\(--corner-\w+\)|0|50%|inherit)$/.test(w)), "a --corner- token"],
  [/^(margin|padding|gap|row-gap|column-gap)(-\w+)*$/, (v) => words(v).every((w) => STEP.test(w)), "--space- steps"],
  [/^box-shadow$/, (v) => /^(none|var\(--shadow-\w+\)|(inset )?(-?\d+(px)? )+var\(--[\w-]+\)|0 0 0 6px color-mix\(.*)$/.test(v), "a --shadow- token, or a mark in a token's colour"],
  [/^(transition|animation)(-duration)?$/, (v) => !/(^|[\s(])[\d.]+m?s\b/.test(v) || /infinite$/.test(v), "a --motion- time"],
];
const COLOUR = /#[0-9a-f]{3,8}\b|\b(rgb|hsl|hwb|lab|lch|oklab|oklch)a?\(|(?<![\w-])(white|black|red|green|blue|gr[ae]y|orange|yellow)(?![\w-])/i;

const sheets = [
  ...readdirSync(at("web/src"), { recursive: true }).filter((f) => f.endsWith(".css")).map((f) => `web/src/${f.replaceAll("\\", "/")}`),
  "desktop/src/setup/setup.css",
  "desktop/src/picker/picker.css",
].filter((f) => f !== SOURCE);
const named = new Set([...tokens.matchAll(/(--[\w-]+)\s*:/g)].map((m) => m[1]));
const code = readdirSync(at("web/src"), { recursive: true }).filter((f) => f.endsWith(".tsx")).map((f) => [`web/src/${f.replaceAll("\\", "/")}`, read(`web/src/${f}`)]);
for (const [, text] of code) for (const m of text.matchAll(/setProperty\(\s*"(--[\w-]+)"/g)) named.add(m[1]);
const blank = (css) => css.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "));
for (const path of sheets) for (const m of blank(read(path)).matchAll(/(--[\w-]+)\s*:/g)) named.add(m[1]);
for (const path of sheets) {
  const css = blank(read(path));
  for (const m of css.matchAll(/(?<=[{;]\s*)([\w-]+)\s*:\s*([^;{}]+)(?=[;}])/g)) {
    const line = css.slice(0, m.index).split("\n").length, value = m[2].replace(/\s+/g, " ").trim();
    const say = (what) => wrong.push(`${path}:${line}: ${m[1]}: ${value} (use ${what})`);
    if (COLOUR.test(value)) say("a colour token");
    for (const [property, fits, what] of RULES) if (property.test(m[1]) && !fits(value)) say(what);
    for (const [, name] of value.matchAll(/var\((--[\w-]+)/g)) if (!named.has(name)) say(`a token that exists, not ${name}`);
  }
}
// Icons are 16 in rows and 20 in bars; larger ones stand for a whole screen.
for (const [path, text] of code)
  for (const m of text.matchAll(/Icon\b[^>]*\bsize=\{(\d+)\}/g))
    if (!["16", "20"].includes(m[1])) wrong.push(`${path}:${text.slice(0, m.index).split("\n").length}: an icon of ${m[1]} (use 16 in rows, 20 in bars)`);

if (wrong.length) {
  console.error(wrong.join("\n"));
  process.exit(1);
}
console.log(`styles: ${sheets.length} sheets take every value from ${SOURCE}`);
