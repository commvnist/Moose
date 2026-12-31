// The platform port: what differs between the browser, the desktop app and
// the Android app, asked as capabilities rather than as a platform name.
// Features ask the page for these; the worker never calls a shell's bridge.

import type { KeyStoreAnswer, KeyStoreCall } from "../shared/keyStore";

export interface Platform {
  /// Which of the three implementations this is, for diagnostics only.
  readonly name: "browser" | "electron" | "android";
  /// Whether this is one of the apps, not the website.
  readonly inApp: boolean;
  /// Whether this is the Android app, whose worker is handed its files.
  readonly inPhoneApp: boolean;
  /// Asks the system's key store, as the page's wrapper does. May reject;
  /// the page catches and reports it.
  askKeyStore(call: KeyStoreCall, bytes?: Uint8Array): Promise<KeyStoreAnswer>;
}
