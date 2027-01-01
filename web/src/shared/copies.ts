// The private copies of files on their way to the downloads (log/save.ts),
// where a browser can't write into a file the person picks. They are as
// readable as the download itself, so none outlives this device's account.

const COPIES = "saving";

/// The folder they are in; fails where a browser keeps no private files.
export const copiesFolder = async (create: boolean) => (await navigator.storage.getDirectory()).getDirectoryHandle(COPIES, { create });

/// Removes every one of them, also one a download is not done with yet.
export async function forgetCopies(): Promise<void> {
  try {
    await copiesFolder(false);
  } catch {
    // None was ever made here, or none can be.
    return;
  }
  await (await navigator.storage.getDirectory()).removeEntry(COPIES, { recursive: true });
}
