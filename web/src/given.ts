// What the worker of the Android app runs besides its own script. There the
// page reads these files, which the app answers from its own, and hands them
// to the worker: the worker asks for none itself, so all it runs is the
// app's. On the website and in the desktop app the worker reads them itself.

/// The `name` of a worker that is handed its files.
export const GIVEN = "given";

export interface GivenFiles {
  /// The engine (wasm/moose_wasm_bg.wasm).
  engine: ArrayBuffer;
  /// The most common passwords (password.ts).
  common: string;
}

/// What such a worker is told once, before or after the first requests.
export type Given = GivenFiles | { missing: true };

/// The code of a failure that comes of a part that isn't there: another try may
/// find it.
export const NO_PART = "NO_PART";

/// Said where a part of the website's or the desktop app's didn't load.
export const NOT_LOADED = "Part of the app didn't load. Check your connection, then reload the page.";

export const NOT_WHOLE = "The app couldn't read all of its own files. Quit it and open it again. If that doesn't help, update it.";
