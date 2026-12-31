// Settings › Appearance: light or dark, and the size of text, on this
// device. Loaded before the app draws, so nothing changes under the eye.

import { localSettings } from "./localSettings";
import { APPEARANCE } from "./shared/storageNames";

/// The Android app's own windows and what is behind the system's bars
/// follow the page (Themes.java); the desktop app looks by itself.
const phone = (globalThis as { mooseTheme?: { chosen(theme: Theme): void } }).mooseTheme;

const THEMES = ["system", "light", "dark"] as const;
const SIZES = ["small", "normal", "large", "largest"] as const;
export type Theme = (typeof THEMES)[number];
export type TextSize = (typeof SIZES)[number];

const store = localSettings<{ theme: Theme; text: TextSize }>(APPEARANCE, (saved) => {
  const s = (saved ?? {}) as { theme?: Theme; text?: TextSize };
  return {
    theme: THEMES.includes(s.theme!) ? s.theme! : "system",
    text: SIZES.includes(s.text!) ? s.text! : "normal",
  };
});

/// What each means is in tokens.css.
function show() {
  const { theme, text } = store.get();
  const root = document.documentElement.dataset;
  if (theme === "system") delete root.theme;
  else root.theme = theme;
  if (text === "normal") delete root.text;
  else root.text = text;
  phone?.chosen(theme);
}

show();
store.subscribe(show);

export const useAppearance = store.use;
export const setAppearance = store.set;
