// What the app says by itself about getting back in: that a recovery key
// isn't saved, that one is gone, and that this browser deletes what is here.

import { useEffect, useState, useSyncExternalStore } from "react";
import { forgetsUnvisited } from "./keep";
import { localSettings } from "./localSettings";
import { APP } from "./shared/name";
import { notices, useNotice } from "./notices";
import type { Screen } from "./shared/protocol";
import { laterFor } from "./savedKey";
import { client } from "./session";
import { openSettings } from "./settingsState";
import { SaveRecoveryKey } from "./Setup";
import { quietly } from "./ui/Notice";
import { Renew } from "./renew";
import { FORGETS_TOLD } from "./shared/storageNames";

const DAY_MS = 24 * 60 * 60 * 1000;
/// Its dialog, with what is on the screen by then: another tab may have
/// saved the key.
function SaveIt({ first, onClose }: { first: Screen; onClose: () => void }) {
  const screen = useSyncExternalStore(client.subscribeScreen, client.screen) ?? first;
  const held = screen.recoveryState === "held";
  useEffect(() => {
    if (held) onClose();
  }, [held]);
  return <SaveRecoveryKey screen={screen} onClose={onClose} />;
}

const told = localSettings<{ since: number; seen: boolean }>(FORGETS_TOLD, (saved) => {
  const { since, seen } = (saved ?? {}) as { since?: unknown; seen?: unknown };
  return { since: typeof since === "number" ? since : 0, seen: seen === true };
});
/// "Later" on it: back before 7 days are over, then more seldom.
const forgetsLater = (times: number) => Math.min(5 * 2 ** times, 30) * DAY_MS;

/// That this browser deletes what isn't visited. It goes behind all that can be
/// done with, but whoever left that standing on their first day, and so never
/// saw this, sees it first when they come back.
function useForgets() {
  const [unseen] = useState(() => {
    const { since, seen } = told.get();
    return !seen && since > 0 && Date.now() - since > DAY_MS;
  });
  useEffect(() => {
    if (forgetsUnvisited && !told.get().since) told.set({ since: Date.now() });
  }, []);
  useNotice(
    forgetsUnvisited && {
      id: "forgets-unvisited",
      level: "ask",
      name: "This device's data",
      text: `This browser deletes what is here, your messages too, after 7 days without a visit. To keep it, add ${APP} to your Home Screen or Dock and sign in there.`,
      actions: [{ label: "See how", run: () => openSettings("device") }],
      later: forgetsLater,
      place: unseen ? "forgets-unseen" : undefined,
      onShown: () => told.get().seen || told.set({ seen: true }),
    },
  );
}

/// A new recovery key, with the devices as they are by then.
function MakeNew({ first, onDone, onClose }: { first: Screen; onDone?: () => void; onClose: () => void }) {
  const { home } = useSyncExternalStore(client.subscribeScreen, client.screen) ?? first;
  return home && <Renew why="recovery" home={home} onDone={onDone} onClose={onClose} />;
}

/// Whether the time `at` (Unix ms) has come, also while the app stays open.
function useCome(at: number | undefined) {
  const [, look] = useState(0);
  const come = at !== undefined && at <= Date.now();
  useEffect(() => {
    if (at === undefined || come) return;
    const timer = setTimeout(() => look((n) => n + 1), Math.min(at - Date.now(), DAY_MS));
    return () => clearTimeout(timer);
  });
  return come;
}

/// Asks now and then whether the key that was saved is still at hand.
function useKeyAsk(screen: Screen) {
  const at = screen.home?.keyAskAt;
  const due = useCome(at);
  // Answered, here or on another device: "Later" starts over next time.
  useEffect(() => {
    if (at !== undefined && !due) notices.forget("recovery-key-ask");
  }, [at, due]);
  useNotice(
    due && {
      id: "recovery-key-ask",
      level: "ask",
      name: "Recovery key",
      text: "Do you still have your recovery key? Look where you saved it.",
      actions: [
        { label: "Yes", run: () => client.request({ op: "keyAsked" }) },
        { label: "I can't find it", dialog: (close) => <MakeNew first={screen} onClose={close} /> },
      ],
      later: laterFor,
    },
  );
}

/// Puts these in the queue of notices; once, in the app.
export function RecoveryNotices({ screen }: { screen: Screen }) {
  useNotice(
    screen.recoveryLost && {
      id: "recovery-key-gone",
      level: "ask",
      name: "Recovery key",
      text: "This device can't show your recovery key any more. If you never saved it, make a new one with your password: it counts after 7 days.",
      actions: [
        { label: "Make a new one…", dialog: (close) => <MakeNew first={screen} onDone={() => quietly(client.request({ op: "copyEndSeen" }))} onClose={close} /> },
        { label: "OK", run: () => client.request({ op: "copyEndSeen" }) },
      ],
    },
  );
  useForgets();
  useKeyAsk(screen);
  const unsaved = screen.recoveryState === "plain" || screen.recoveryState === "copy";
  // A new key is asked for as the first one was.
  const held = screen.recoveryState === "held";
  useEffect(() => {
    if (held) notices.forget("recovery-key");
  }, [held]);
  useNotice(
    unsaved &&
      // Not before the first message: until then there is little to lose.
      screen.wrote && {
        id: "recovery-key",
        level: "ask",
        name: "Recovery key",
        text: "Save your recovery key: it gets you back in if you lose your password and your devices.",
        actions: [{ label: "Show key", dialog: (close) => <SaveIt first={screen} onClose={close} /> }],
        later: laterFor,
      },
  );
  return null;
}
