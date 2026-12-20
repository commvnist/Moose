// Makes every icon from web/mark.svg. Without an argument it checks, and is
// part of `npm run check`: that each icon written as text follows the mark.
// The pictures need a browser (Playwright's: npx playwright install
// chromium), so only --write makes them.
//
//   node scripts/mark.mjs            check
//   node scripts/mark.mjs --write    make the icons again (`npm run mark`)
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { fileURLToPath } from "node:url";

const at = (path) => fileURLToPath(new URL(`../../${path}`, import.meta.url));
const read = (path) => readFileSync(at(path), "utf8").replace(/\r\n/g, "\n");
const source = read("web/mark.svg");
/// The text `pattern` finds in the mark, which must hold it.
const part = (pattern, text = source) => {
  const found = text.match(pattern);
  if (!found) throw new Error(`web/mark.svg holds nothing like ${pattern}`);
  return found[1];
};
/// On one line, as it goes into other files.
const flat = (svg) => svg.replace(/\s*\n\s*/g, "").replace(/ \/>/g, "/>");

const tile = flat(part(/(<rect [^>]*rx="14"[^>]*\/>)/));
const colour = part(/fill="(#[0-9a-f]{6})"/, tile);
const glyph = flat(part(/<g id="mark" ([^]*?<\/g>)/)).replace(/^/, "<g ");
const small = (size) => flat(part(new RegExp(`<svg id="at${size}" viewBox="0 0 ${size} ${size}">([^]*?)</svg>`)));

const svg = (box, size, inner) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box}"${size ? ` width="${size}" height="${size}"` : ""}>${inner}</svg>`;
/// The mark as an app's icon at `size` pixels.
const icon = (size) => (size === 16 || size === 20 ? svg(`0 0 ${size} ${size}`, size, small(size)) : svg("0 0 48 48", size, tile + glyph));
/// On a ground that fills the square, for a system that cuts its own shape.
const full = (size, scale) =>
  svg("0 0 48 48", size, `<rect width="48" height="48" fill="${colour}"/><g transform="translate(24 24) scale(${scale}) translate(-24 -24)">${glyph}</g>`);
/// Alone, for a system that keeps only its shape.
const alone = (size) => svg("6 6 36 36", size, glyph);

// Android's 108 canvas shows its middle 72, and always its middle 66 circle.
const ANDROID_SCALE = 0.56;
const path = part(/ d="([^"]+)"/, glyph);
const [, cx, cy, r] = glyph.match(/<circle cx="([\d.]+)" cy="([\d.]+)" r="([\d.]+)"/);
const round = (n) => Number(n.toFixed(2));
const NOTE = "Made from web/mark.svg by web/scripts/mark.mjs: change that and run it.";
const VECTOR = `<?xml version="1.0" encoding="utf-8"?>
<!-- ${NOTE}
     White, so a themed icon, which keeps only the shape, uses it too. -->
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="48"
    android:viewportHeight="48">
    <group
        android:pivotX="24"
        android:pivotY="24"
        android:scaleX="${ANDROID_SCALE}"
        android:scaleY="${ANDROID_SCALE}">
        <path
            android:pathData="${path}"
            android:strokeColor="#FFFFFF"
            android:strokeWidth="${part(/stroke-width="([\d.]+)"/, glyph)}"
            android:strokeLineCap="round" />
        <path
            android:fillColor="#FFFFFF"
            android:pathData="M${round(cx - r)},${cy}a${r},${r} 0,1 1 ${round(2 * r)},0a${r},${r} 0,1 1 ${round(-2 * r)},0z" />
    </group>
</vector>
`;
const GROUND = `<?xml version="1.0" encoding="utf-8"?>
<!-- ${NOTE} -->
<shape xmlns:android="http://schemas.android.com/apk/res/android" android:shape="rectangle">
    <solid android:color="${colour.toUpperCase()}" />
</shape>
`;
const setup = read("desktop/src/setup/index.html");
const texts = {
  // A browser's tab asks for it at 16 and 20 pixels: CSS chooses the drawing.
  "web/public/favicon.svg":
    svg(
      "0 0 48 48",
      0,
      "<style>@media(max-width:20px){.l{display:none}.s{display:inline}}</style>" +
        `<g class="l">${tile}${glyph}</g><svg class="s" display="none" viewBox="0 0 16 16">${small(16)}</svg>`,
    ) + "\n",
  // The setup page's policy lets no picture load, so its mark is drawn in it.
  "desktop/src/setup/index.html": setup.replace(/<svg class="logo"[^]*?<\/svg>/, () =>
    `<svg class="logo" viewBox="0 0 48 48" width="48" height="48" aria-hidden="true">${tile}${glyph}</svg>`,
  ),
  "android/native/app/src/main/res/drawable/ic_launcher_foreground.xml": VECTOR,
  "android/native/app/src/main/res/drawable/ic_launcher_background.xml": GROUND,
};

if (!process.argv.includes("--write")) {
  const behind = Object.entries(texts).filter(([file, text]) => read(file) !== text).map(([file]) => file);
  if (behind.length) {
    console.error(`These differ from web/mark.svg; make them again with \`npm run mark\`:\n  ${behind.join("\n  ")}`);
    process.exit(1);
  }
  console.log("mark: every icon written as text follows web/mark.svg");
  process.exit(0);
}

const save = (file, data) => {
  mkdirSync(dirname(at(file)), { recursive: true });
  writeFileSync(at(file), data);
};
for (const [file, text] of Object.entries(texts)) save(file, text);

const { chromium } = await import("@playwright/test");
const browser = await chromium.launch({ channel: process.env.MARK_BROWSER });
try {
  const page = await browser.newPage({ deviceScaleFactor: 1 });
  /// `drawing` as a PNG of its own size.
  const png = async (drawing, size) => {
    await page.setViewportSize({ width: size, height: size });
    await page.setContent(`<body style="margin:0">${drawing.replace("<svg ", '<svg style="display:block" ')}</body>`);
    return page.screenshot({ omitBackground: true });
  };
  const web = { "icon-192": icon(192), "icon-512": icon(512), "icon-maskable": full(512, 0.84), "apple-touch-icon": full(180, 1), badge: alone(96) };
  for (const [name, drawing] of Object.entries(web)) {
    save(`web/public/${name}.png`, await png(drawing, Number(part(/ width="(\d+)"/, drawing))));
  }
  save("desktop/build/icon.png", await png(icon(1024), 1024));
  for (const size of [16, 24, 32, 48, 64, 128, 256, 512]) save(`desktop/build/icons/${size}x${size}.png`, await png(icon(size), size));
  // The tray's, by the screen's scale (Electron picks by the @ in a name).
  for (const [scale, size] of [["", 16], ["@1.25x", 20], ["@1.5x", 24], ["@2x", 32], ["@3x", 48]]) {
    save(`desktop/build/tray/tray${scale}.png`, await png(icon(size), size));
  }
  // Windows' own file, each size drawn for itself: a header, an entry a
  // picture, then the pictures as PNG.
  const sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
  const pictures = [];
  for (const size of sizes) pictures.push(await png(icon(size), size));
  const head = Buffer.alloc(6 + 16 * sizes.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(sizes.length, 4);
  let offset = head.length;
  sizes.forEach((size, i) => {
    const entry = 6 + 16 * i;
    head[entry] = head[entry + 1] = size % 256;
    head.writeUInt16LE(1, entry + 4);
    head.writeUInt16LE(32, entry + 6);
    head.writeUInt32LE(pictures[i].length, entry + 8);
    head.writeUInt32LE(offset, entry + 12);
    offset += pictures[i].length;
  });
  save("desktop/build/icon.ico", Buffer.concat([head, ...pictures]));
} finally {
  await browser.close();
}
