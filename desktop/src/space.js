// @ts-check
// How much room this user has on the disk that holds the app's data, for the
// page to know before it writes much of that anew (web/src/shared/store.ts): where a
// disk fills up in the middle, Chromium may not open the data again, and what
// it tells a page of storage (navigator.storage) isn't the disk's free space.

/**
 * The free bytes, or `later` where the system doesn't say: never a guess, and
 * no word on where the disk is or why.
 * @param {(folder: string) => Promise<{ bavail: number, bsize: number }>} statfs
 * @param {string} folder
 * @returns {Promise<{ bytes: number } | { error: "later" }>}
 */
export async function freeSpace(statfs, folder) {
  try {
    const { bavail, bsize } = await statfs(folder);
    const bytes = bavail * bsize;
    // A disk that doesn't know its blocks says 0 for their size.
    return bavail >= 0 && bsize > 0 && Number.isFinite(bytes) ? { bytes } : { error: "later" };
  } catch {
    return { error: "later" };
  }
}
