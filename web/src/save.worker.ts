// Writes a download's copy in the browser's private files (log/save.ts). Only
// a worker may write there a piece at a time.

interface Writing {
  write(bytes: Uint8Array, options: { at: number }): number;
  flush(): void;
  close(): void;
}

let copy: { file: Writing; at: number } | null = null;

export type SaveAsk = { open: string } | { write: ArrayBuffer } | { close: true };

async function does(ask: SaveAsk) {
  if ("open" in ask) {
    const root = await navigator.storage.getDirectory();
    const dir = await root.getDirectoryHandle("saving", { create: true });
    const handle = await dir.getFileHandle(ask.open, { create: true });
    copy = { file: await (handle as unknown as { createSyncAccessHandle(): Promise<Writing> }).createSyncAccessHandle(), at: 0 };
  } else if ("write" in ask) {
    const bytes = new Uint8Array(ask.write);
    // A disk that is full may take a part and say nothing more.
    if (copy!.file.write(bytes, { at: copy!.at }) !== bytes.length) throw new DOMException("No room.", "QuotaExceededError");
    copy!.at += bytes.length;
  } else {
    copy?.file.flush();
    copy?.file.close();
    copy = null;
  }
}

onmessage = ({ data }: MessageEvent<SaveAsk>) => {
  does(data).then(
    () => postMessage({}),
    (e: unknown) => postMessage({ failed: e instanceof Error || e instanceof DOMException ? { name: e.name, message: e.message } : { name: "Error", message: String(e) } }),
  );
};
