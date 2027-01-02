// What the app says by itself about getting back in: that a recovery key
// isn't saved, that one is gone, and that this browser deletes what is here.

import { useEffect, useState, useSyncExternalStore } from "react";
import { date } from "./shared/dates";
import { forgetsUnvisited } from "./keep";
import { localSettings } from "./localSettings";
import { APP } from "./shared/name";
import { notices, useNotice } from "./notices";
import type { Screen } from "./shared/protocol";
import { goesSoon, laterFor } from "./savedKey";
import { client } from "./session";
import { openSettings } from "./settingsState";
import { SaveRecoveryKey } from "./Setup";
import { NewRecoveryKey } from "./profiles";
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

/// A new recovery key, then its saving.
function MakeNew({ first, onClose }: { first: Screen; onClose: () => void }) {
  const screen = useSyncExternalStore(client.subscribeScreen, client.screen) ?? first;
  const [made, setMade] = useState(false);
  if (made) return <SaveIt first={screen} onClose={onClose} />;
  return <NewRecoveryKey client={client} state={screen.recoveryState} onMade={() => setMade(true)} onClose={onClose} />;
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
      text: "This device can't show your recovery key any more. If you never saved it, nobody can make you another: keep your passkey, or your password and account code, safe, and stay signed in on a second device.",
      actions: [
        { label: "OK", run: () => client.request({ op: "copyEndSeen" }) },
        {
          label: "Open settings",
          run: () => {
            openSettings("keys");
            return client.request({ op: "copyEndSeen" });
          },
        },
      ],
    },
  );
  useForgets();
  useKeyAsk(screen);
  const unsaved = screen.recoveryState === "plain" || screen.recoveryState === "copy";
  const ending = goesSoon(screen);
  // A new key is asked for as the first one was.
  const held = screen.recoveryState === "held";
  useEffect(() => {
    if (held) for (const id of ["recovery-key", "recovery-key:ends"]) notices.forget(id);
  }, [held]);
  useNotice(
    unsaved &&
      // Not before the first message: until then there is little to lose.
      (screen.wrote || ending) && {
        id: ending ? "recovery-key:ends" : "recovery-key",
        level: "ask",
        name: "Recovery key",
        text: `Save your recovery key: it gets you back in if you lose your password and your devices.${
          ending ? ` This device keeps it only until ${date(Math.floor(screen.recoveryUntil / 1000))}.` : ""
        }`,
        actions: [{ label: "Show key", dialog: (close) => <SaveIt first={screen} onClose={close} /> }],
        later: ending ? () => DAY_MS : laterFor,
      },
  );
  return null;
}
