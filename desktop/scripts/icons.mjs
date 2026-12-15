// Renders the app icons from the web app's logo (web/public/favicon.svg):
// build/icon.png at 1024px, which electron-builder turns into the Windows
// .ico and macOS .icns, and build/icons/<n>x<n>.png, the sizes Linux icon
// themes look up. Run with `npm run icons` after the logo changes; the
// browser is Playwright's (npx playwright install chromium).
import { readFile, mkdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";

const root = new URL("..", import.meta.url);
const logo = await readFile(new URL("../web/public/favicon.svg", root), "utf8");
const linuxSizes = [16, 24, 32, 48, 64, 128, 256, 512];

const browser = await chromium.launch();
try {
  const page = await browser.newPage({ deviceScaleFactor: 1 });
  /** @param {number} size @param {string} path relative to desktop/ */
  const render = async (size, path) => {
    await page.setViewportSize({ width: size, height: size });
    await page.setContent(
      `<body style="margin:0">${logo.replace("<svg ", `<svg width="${size}" height="${size}" `)}</body>`,
    );
    await page.locator("svg").screenshot({ path: fileURLToPath(new URL(path, root)), omitBackground: true });
  };
  await render(1024, "build/icon.png");
  await mkdir(new URL("build/icons", root), { recursive: true });
  for (const size of linuxSizes) await render(size, `build/icons/${size}x${size}.png`);
} finally {
  await browser.close();
}
