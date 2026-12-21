// @ts-check
// Reads a page for its preview, in a process of its own (main.js
// `describeApart`), so a page that takes long holds up nothing else.

import { describePage } from "./preview.js";

process.parentPort.once("message", ({ data }) => {
  const { image, ...text } = describePage(data.html, new URL(data.url));
  process.parentPort.postMessage({ ...text, image: image && image.href });
});
