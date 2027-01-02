// The bridges the Android app's WebView puts on the page (MainActivity.java
// and the *Bridge.java beside it), each read here and nowhere else, at the
// moment its caller asks. Absent on the website and in the desktop app.
//
// Kept apart from android.ts, which imports the modules that use these: they
// would import each other.

import type { AppServers, OtherServer } from "../appServers";
import type { MooseFinger } from "../finger";
import type { PhoneCall } from "../phoneCall";
import type { MooseMove } from "../phoneMove";
import type { MoosePasskey } from "../phonePasskey";
import type { MoosePush } from "../phonePush";

/// The Android app's bridge for saving files into Downloads, whose WebView
/// ignores download links: a save opened by name and type, written in
/// pieces of at most 1 MB as base64, then finished or aborted. Each call
/// answers what it gives, or "!" and why it failed.
export interface SaveBridge {
  open(name: string, type: string): string;
  write(handle: string, base64: string): string;
  finish(handle: string): string;
  abort(handle: string): void;
}

/// What the window of an account that moves says to the app.
export interface MooseMoving {
  postMessage(message: string): void;
}

/// The Android app's list of servers (ServersBridge.java). `list` has it tell
/// the others by the event `mooseservers`, as it does after each change.
export interface MooseServers extends Omit<AppServers, "list"> {
  list(): void;
}

export function serversBridge(): AppServers | undefined {
  const app = (globalThis as { mooseServers?: MooseServers }).mooseServers;
  if (!app) return undefined;
  return {
    signedIn: () => app.signedIn(),
    signedOut: () => app.signedOut(),
    called: (name) => app.called(name),
    list(listener) {
      const heard = (event: Event) => listener(JSON.parse(String((event as CustomEvent).detail)) as OtherServer[]);
      addEventListener("mooseservers", heard);
      app.list();
      return () => removeEventListener("mooseservers", heard);
    },
    open: (link) => app.open(link),
    show: (server) => app.show(server),
  };
}

export const fingerBridge = (): MooseFinger | undefined => (globalThis as { mooseFinger?: MooseFinger }).mooseFinger;
export const filesBridge = (): SaveBridge | undefined => (globalThis as { mooseFiles?: SaveBridge }).mooseFiles;
export const callBridge = (): PhoneCall | undefined => (globalThis as { mooseCall?: PhoneCall }).mooseCall;
export const moveBridge = (): MooseMove | undefined => (globalThis as { mooseMove?: MooseMove }).mooseMove;
export const movingBridge = (): MooseMoving | undefined => (globalThis as { mooseMoving?: MooseMoving }).mooseMoving;
export const passkeyBridge = (): MoosePasskey | undefined => (globalThis as { moosePasskey?: MoosePasskey }).moosePasskey;
export const pushBridge = (): MoosePush | undefined => (globalThis as { moosePush?: MoosePush }).moosePush;
