// The platform port: what differs between the browser, the desktop app and
// the Android app, asked as capabilities rather than as a platform name.
// Features ask the page for these; the worker never calls a shell's bridge.

import type { AppServers } from "../appServers";
import type { LinkPage } from "../desktop";
import type { FingerBridge } from "../finger";
import type { PhonePasskey } from "../phonePasskey";
import type { PhonePush } from "../phonePush";
import type { KeyStoreAnswer, KeyStoreCall } from "../shared/keyStore";

/// How the app was built and which bridges the page can see. The flags are
/// the page's existing app-vs-browser distinctions, kept apart from the
/// platform implementation so a bridge in a test doesn't change them.
export interface PlatformEnvironment {
  readonly packaged: boolean;
  readonly inApp: boolean;
  readonly inPhoneApp: boolean;
  readonly servers: AppServers | undefined;
}

export interface Platform extends PlatformEnvironment {
  /// Which of the three implementations this is, for diagnostics only.
  readonly name: "browser" | "electron" | "android";

  /// Asks the system's key store, as the page's wrapper does. May reject;
  /// the page catches and reports it.
  askKeyStore(call: KeyStoreCall, bytes?: Uint8Array): Promise<KeyStoreAnswer>;

  /// Tells the app's own windows what theme the page chose.
  chooseTheme(theme: "system" | "light" | "dark"): void;

  /// Whether the system can hold global call keys, and how to ask it.
  readonly globalHotkeys: boolean;
  onMuteKey(listener: () => void): (() => void) | null;
  setMuteKey(hotkey: string | null): Promise<boolean> | null;

  /// Puts the unread count on the app's icon, where a platform can.
  setUnreadBadge(count: number): void;

  /// Seconds since this computer was last used, where the system tells.
  systemIdle(): Promise<number | null>;

  /// Whether the app can end and open again by itself for an update.
  readonly canRestart: boolean;
  restartable(can: boolean, busy: boolean, call: boolean): void;

  /// Whether this app can fetch a link's preview, and that fetch.
  readonly canPreview: boolean;
  preview(url: string): Promise<LinkPage | null>;

  /// Whether this app can report the room on its disk.
  readonly canCheckDisk: boolean;
  freeSpace(): Promise<number | null>;

  /// Whether this device is a phone-like layout, for picture memory.
  phoneLayout(): boolean;

  /// Whether the primary pointer is a touch screen with no hover, for the
  /// short phone idleness rule. Never true on the desktop app.
  phonePointer(): boolean;

  /// The Android app's own window about updates, where it has one.
  readonly updates: { open(): void } | null;
  readonly finger: FingerBridge | null;
  readonly passkey: PhonePasskey | null;
  readonly push: PhonePush | null;

  /// Opens the window an account move runs in, with the door kept at its end
  /// where the app reads one.
  openMoveWindow(url: string, link: string, ended: () => void): Promise<Window | null>;
  /// Whether the app's own window handles the move's end (Android).
  readonly moveWindowHandled: boolean;
  moveWindowDone(told: boolean): void;
  sayMoveMaking(how: "making" | "failed" | "unsure"): void;
  sayMoveUsed(): void;
  moveUsed(): number;
}
