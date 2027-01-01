// What the desktop app's preload script (desktop/src/preload.cjs) adds to
// the page: absent on the website and in the Android app. The app brings the
// page along, so each has what the other knows.

import type { AppServers } from "./appServers";
import { desktopBridge } from "./platform/electron";
import type { KeyStoreError } from "./shared/keyStore";

export interface DesktopBridge {
  /// Makes `hotkey` (voice.ts) a shortcut that works across the whole
  /// computer, the app in the background too, in place of any before; null
  /// removes it. False if the system refused it (another app holds it).
  setMuteKey(hotkey: string | null): Promise<boolean>;
  /// Calls `listener` on each press of the mute key, until the returned
  /// function is called.
  onMuteKey(listener: () => void): () => void;
  /// What the page at `url` describes itself as, fetched by this device
  /// (desktop/src/preview.js), or null.
  preview(url: string): Promise<LinkPage | null>;
  /// Shows `count` (unread, a whole number; 0 clears it) on the app's icon
  /// and in its tray. False where the system has no count on its icon
  /// (Windows still shows it in the tray).
  setBadge(count: number): Promise<boolean>;
  /// The system's key store in this run of the app, and the run's own id.
  keyStore(): Promise<{ kind: "windows" | "keyring" | "none"; run: string } | KeyError>;
  /// `secret`, 32 bytes, sealed by the system for this origin.
  sealKey(secret: Uint8Array): Promise<{ blob: Uint8Array } | KeyError>;
  /// What `sealKey` sealed; `again` when it should be sealed anew.
  openKey(blob: Uint8Array): Promise<{ secret: Uint8Array; again: boolean } | KeyError>;
  /// The room on the disk that holds this app's data.
  freeSpace(): Promise<{ bytes: number } | KeyError>;
  /// Mends what a full disk left of the databases (desktop/src/mend.js).
  /// `whole`: no write in them is broken now;
  /// `back`: something that was stored went with a broken one, or may have,
  /// when the copy that has it was made; `kept`: where the copies are, the
  /// newest `made` then; `healthy`: they are of nothing damaged; `going`: one
  /// was to be deleted and couldn't be. "full": the copy `takes` so many bytes.
  /// "told" names the `back` that was read of.
  mend(when: "start" | "again" | "keep" | "anyway" | "over" | `told ${number}` | "lost" | "new" | `leaves ${string}` | "stays" | `gone ${string}` | "drop" | "kept" | `time ${number}`): Promise<{ mended: number; whole?: boolean; back?: number; kept?: string; made?: number; until?: number; healthy?: boolean; going?: boolean; out?: string | true } | { error: string; takes?: number }>;
  /// Seconds since the computer was last used, locked counting as unused;
  /// null where the system doesn't tell.
  systemIdle(): Promise<number | null>;
  /// Whether the app may end and open again by itself, for an update
  /// (restart.ts), whether it is `busy`, so that it asks nothing by itself now,
  /// and whether in a `call`.
  restartable(can: boolean, busy: boolean, call: boolean): void;
  servers: AppServers;
}

/// What went wrong with the system's key store (desktop/src/keys.js).
export type KeyError = { error: KeyStoreError };

/// A page's title, description, site name and image, as a link preview
/// shows them.
export interface LinkPage {
  title: string;
  description: string;
  site: string;
  image: { type: string; bytes: Uint8Array } | null;
}

export const desktop: DesktopBridge | undefined = desktopBridge();
