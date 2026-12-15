// What the desktop app's preload script (desktop/src/preload.cjs) adds to
// the page: absent on the website and in the Android app.

export interface DesktopBridge {
  /// Makes `hotkey` (voice.ts) a shortcut that works across the whole
  /// computer, the app in the background too, in place of any before; null
  /// removes it. False if the system refused it (another app holds it).
  setMuteKey(hotkey: string | null): Promise<boolean>;
  /// Calls `listener` on each press of the mute key, until the returned
  /// function is called.
  onMuteKey(listener: () => void): () => void;
}

export const desktop: DesktopBridge | undefined = (globalThis as { comvoipDesktop?: DesktopBridge }).comvoipDesktop;
