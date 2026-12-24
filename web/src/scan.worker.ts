// Finds a QR code in the camera's pictures, for the Android app, whose
// WebView can't. In a worker of its own: what a stranger's code does to the
// reader ends here, away from the account's.

import init, { qr_read } from "./wasm/moose_wasm.js";

export type ScanPicture = { engine: ArrayBuffer } | { width: number; height: number; light: Uint8Array };
/// `failed`: the reader broke, and is of no more use.
export type ScanFound = { text: string | null; failed?: boolean };

let ready: Promise<unknown>;

onmessage = async ({ data }: MessageEvent<ScanPicture>) => {
  if ("engine" in data) {
    ready = init({ module_or_path: data.engine });
    // Said with the first picture.
    ready.catch(() => {});
    return;
  }
  try {
    await ready;
    postMessage({ text: qr_read(data.width, data.height, data.light) ?? null } satisfies ScanFound);
  } catch {
    postMessage({ text: null, failed: true } satisfies ScanFound);
  }
};
