// What the page and the worker say to each other of the system's key store
// (desktop/src/keys.js, android/.../KeyBridge.java), and its names.

export type KeyStoreKind = "windows" | "android" | "keyring";

/// Why a call to it gave nothing:
///   refused  a call the app wouldn't take, which is a fault of the app's
///   none     this run of the app has no such store
///   later    it didn't answer properly this time
///   lost     it works, and what it is given doesn't open with it
export type KeyStoreError = "refused" | "none" | "later" | "lost";

/// These aren't about keys, but go by the same bridge: `freeSpace`, the room on
/// the disk, what a full one left of the databases (desktop/src/mend.js), and what
/// the page itself notes of an account that leaves (leaving.ts).
export type SystemCall = "freeSpace" | "mendStart" | "mendAgain" | "mendKeep" | "mendAnyway" | "mendOver" | `mendTold ${number}` | "mendLost" | "mendNew" | `mendLeaves ${string}` | "mendStays" | `mendGone ${string}` | "mendDrop" | "mendKept" | `mendTime ${number}` | "leavingRead" | `leavingNote ${string}` | `leavingOver ${string}`;
export type KeyStoreCall = "keyStore" | "sealKey" | "openKey" | SystemCall;

/// Its answer to any of the calls.
export interface KeyStoreAnswer {
  kind?: string;
  run?: string;
  blob?: Uint8Array;
  secret?: Uint8Array;
  again?: boolean;
  bytes?: number;
  mended?: number;
  whole?: boolean;
  back?: number;
  kept?: string;
  made?: number;
  until?: number;
  healthy?: boolean;
  going?: boolean;
  /// The mark of the sign-in that left; true where the note of it can't be read.
  out?: string | true;
  note?: string;
  takes?: number;
  error?: string;
}

/// Whether a call about the databases came to nothing, for now: something has
/// them open ("later"), they couldn't be read or written ("unread"), or the
/// disk is full.
export const mendFailed = (error?: string) => error === "later" || error === "unread" || error === "full";

/// The kinds a device starts to use. One that is left out still opens the
/// devices that use it, and the others are told nothing of it.
export const KEY_STORES_OFFERED: readonly KeyStoreKind[] = ["android", "keyring"];

/// Who keeps the key, as in "Windows keeps the key".
export const KEEPER: Record<KeyStoreKind, string> = { windows: "Windows", android: "Android", keyring: "your keyring" };
/// The store itself, as in "Stop using Windows key storage".
export const KEY_STORAGE: Record<KeyStoreKind, string> = {
  windows: "Windows key storage",
  android: "Android key storage",
  keyring: "keyring storage",
};

/// The key store this system would have, where the app didn't say.
export function likelyStore(): KeyStoreKind | null {
  const { userAgent } = navigator;
  if (/Android/.test(userAgent)) return "android";
  if (/Windows/.test(userAgent)) return "windows";
  return /Linux/.test(userAgent) ? "keyring" : null;
}

/// The app looks for a keyring once, as it starts.
export const KEYRING_AWAY = "Your keyring wasn't available when the app started. Unlock it, quit the app and open it again.";

/// What a person is told of a store that has to answer first.
export function keeperFailed(told: KeyStoreKind | null, error: KeyStoreError): string {
  const kind = told ?? likelyStore();
  const keeper = kind ? KEEPER[kind] : "this device's key storage";
  if (error === "lost") return `${upper(keeper)} can't open this device's data any more. Quit the app and open it again to choose another way.`;
  if (error === "none") return kind === "keyring" ? KEYRING_AWAY : `${upper(keeper)} didn't answer. Quit the app and open it again.`;
  return `${upper(keeper)} didn't answer. Try again in a moment.`;
}

/// "Free up about 2.3 GB", for `bytes` that are missing.
export const freeUp = (bytes: number) => `Free up about ${(Math.ceil(bytes / 1e8) / 10).toLocaleString()} GB`;

export const upper = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);
