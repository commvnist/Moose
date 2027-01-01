// What the first line of the Privacy and security page says: that the person
// is protected, or the one thing to do, or that something isn't known. It
// never says the first while anything is left or unknown.

import type { NoticeItem } from "./notices";
import type { KeyStoreState, Screen, SignedIn, SystemState } from "./shared/protocol";

export type Fix = "save" | "check" | "link" | "devices" | "device" | "lists";

/// One thing the line depends on.
export interface Check {
  id: string;
  state: "ok" | "todo" | "unknown";
  /// What to do, or what isn't known and why.
  text: string;
  /// Where the button beside it leads.
  fix?: Fix;
}

export interface Facts {
  screen: Pick<Screen, "recoveryState" | "vaultLocked" | "home" | "servers">;
  /// Where the account is signed in, as its server said just now; null where
  /// it didn't.
  signIns: SignedIn[] | null;
  /// How the system's key store stands: undefined until it is known, null
  /// where there is none to use, as on the website.
  system: SystemState | null | undefined;
  /// Whether the app asks for something each time it opens; undefined until
  /// that is known.
  asks: boolean | undefined;
  /// Whether this browser deletes what a site keeps after days without a visit.
  forgets: boolean;
}

/// What the person can do for the system's key store to protect this device.
const STORE_TODO: Partial<Record<KeyStoreState, string>> = {
  waits: "Quit Moose and open it again, so your system protects what's stored here.",
  signedOut: "Sign in again, so your system protects what's stored here.",
  password: "Let your system protect what's stored on this device.",
  own: "Let your system protect what's stored on this device.",
  noPassword: "Set a device password, so your system can protect what's stored here.",
  room: "Free up some space on this device, so your system can protect what's stored here.",
};

const check = (id: string, state: Check["state"], text = "", fix?: Fix): Check => ({ id, state, text, ...(fix ? { fix } : {}) });

export function checksOf({ screen, signIns, system, asks, forgets }: Facts): Check[] {
  const { home, recoveryState, vaultLocked } = screen;
  if (!home) return [check("account", "unknown", "Your home server hasn't been reached yet, so nothing could be checked.")];
  // A second device, or enough friends chosen for it, is a way back in.
  const alone = home.devices.length < 2 && !(home.helpers?.set && !home.helpers.lapsed);
  const recovery: Check =
    recoveryState === "held"
      ? check("recovery", "ok")
      : recoveryState === "plain" || recoveryState === "copy"
        ? check("recovery", "todo", "Save your recovery key. It's the way back in if you lose your password or this device.", "save")
        : recoveryState === "unknown"
          ? check("recovery", "unknown", "This device doesn't know whether you saved your recovery key. Check it once.", "check")
          : alone
            ? check("recovery", "todo", "Your recovery key is gone. Link a second device, so you have another way in.", "link")
            : check("recovery", "ok");
  const vault: Check =
    recoveryState !== "held" || vaultLocked === "yes"
      ? check("vault", "ok")
      : vaultLocked === "signedOut"
        ? check("vault", "todo", "Sign in again on this device, so your recovery key can open what your server keeps for you.")
        : check("vault", "unknown", "Whether your recovery key opens what your server keeps for you couldn't be checked yet.");
  const online = screen.servers.find((s) => s.home)?.connection === "online";
  const strangers = signIns?.some((s) => s.device === null && !s.current);
  const devices: Check =
    !signIns || !online
      ? check("devices", "unknown", "Your server can't be reached, so where you're signed in couldn't be checked.")
      : strangers
        ? check("devices", "todo", "Look at a sign-in that isn't one of your devices.", "devices")
        : check("devices", "ok");
  const store =
    system === undefined
      ? check("store", "unknown", "Whether your system protects what's stored here isn't known yet.")
      : system?.state === "none" && !asks
        ? asks === undefined
          ? check("store", "unknown", "Whether this device is locked isn't known yet.")
          : check("store", "todo", "Lock this device with a PIN or password: your system can't protect what's stored here.", "device")
      : system && STORE_TODO[system.state]
        ? check("store", "todo", STORE_TODO[system.state], "device")
        : system?.state === "failed"
          ? check("store", "unknown", "Your system's key storage didn't answer, so it may not protect what's stored here. Quit Moose and open it again.", "device")
          : check("store", "ok");
  return [
    recovery,
    vault,
    devices,
    store,
    forgets
      ? check("browser", "todo", "Add Moose to your Home Screen or Dock. This browser deletes everything after 7 days without a visit.", "device")
      : check("browser", "ok"),
    home.lacking
      ? check("lists", "todo", "Some of your saved lists aren't complete. Open Moose on your other devices.", "devices")
      : check("lists", "ok"),
  ];
}

export type Headline =
  | { is: "protected" }
  | { is: "notice"; notice: NoticeItem }
  | { is: "todo" | "unknown"; check: Check };

/// The one thing to say: what stands already first, as it was put in order;
/// then what is left to do, then what isn't known. A tip asks for nothing.
export function headline(standing: NoticeItem[], checks: Check[]): Headline {
  const notice = standing.find((n) => n.level !== "tip");
  if (notice) return { is: "notice", notice };
  const left = checks.find((c) => c.state === "todo") ?? checks.find((c) => c.state !== "ok");
  if (left) return { is: left.state === "todo" ? "todo" : "unknown", check: left };
  // Nothing was looked at.
  if (checks.length === 0) return { is: "unknown", check: check("none", "unknown", "Nothing could be checked yet.") };
  return { is: "protected" };
}
