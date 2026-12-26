// What the desktop app's preload script (desktop/src/preload.cjs) adds to
// the page: absent on the website and in the Android app.

import type { AppServers } from "./appServers";
import type { KeyStoreError } from "./keyStore";

export interface DesktopBridge {
  /// Makes `hotkey` (voice.ts) a shortcut that works across the whole
  /// computer, the app in the background too, in place of any before; null
  /// removes it. False if the system refused it (another app holds it).
  setMuteKey(hotkey: string | null): Promise<boolean>;
  /// Calls `listener` on each press of the mute key, until the returned
  /// function is called.
  onMuteKey(listener: () => void): () => void;
  /// What the page at `url` describes itself as, fetched by this device
  /// (desktop/src/preview.js), or null. Absent from desktop apps from
  /// before link previews.
  preview?(url: string): Promise<LinkPage | null>;
  /// Shows `count` (unread, a whole number; 0 clears it) on the app's icon
  /// and in its tray. False where the system has no count on its icon
  /// (Windows still shows it in the tray). Absent from desktop apps from
  /// before the tray.
  setBadge?(count: number): Promise<boolean>;
  /// The system's key store in this run of the app, and the run's own id.
  /// This and the next two are absent from desktop apps up to 0.9.2.
  keyStore?(): Promise<{ kind: "windows" | "keyring" | "none"; run: string } | KeyError>;
  /// `secret`, 32 bytes, sealed by the system for this origin.
  sealKey?(secret: Uint8Array): Promise<{ blob: Uint8Array } | KeyError>;
  /// What `sealKey` sealed; `again` when it should be sealed anew.
  openKey?(blob: Uint8Array): Promise<{ secret: Uint8Array; again: boolean } | KeyError>;
  /// The room on the disk that holds this app's data.
  freeSpace?(): Promise<{ bytes: number } | KeyError>;
  /// Seconds since the computer was last used, locked counting as unused;
  /// null where the system doesn't tell. Absent up to 0.9.2.
  systemIdle?(): Promise<number | null>;
  /// Whether the app may end and open again by itself, for an update
  /// (restart.ts), whether it is `busy`, so that it asks nothing by itself now,
  /// and whether in a `call`.
  restartable?(can: boolean, busy: boolean, call: boolean): void;
  servers?: AppServers;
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

export const desktop: DesktopBridge | undefined = (globalThis as { mooseDesktop?: DesktopBridge }).mooseDesktop;
