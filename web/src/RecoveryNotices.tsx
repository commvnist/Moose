// What the app says by itself about getting back in: that a recovery key
// isn't saved, that one is gone, and that this browser deletes what is here.

import { useEffect, useSyncExternalStore } from "react";
import { date } from "./dates";
import { forgetsUnvisited } from "./keep";
import { APP } from "./name";
import { notices, useNotice } from "./notices";
import type { Screen } from "./protocol";
import { goesSoon, laterFor } from "./savedKey";
import { client } from "./session";
import { openSettings } from "./Settings";
import { SaveRecoveryKey } from "./Setup";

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

/// Puts these in the queue of notices; once, in the app.
export function RecoveryNotices({ screen }: { screen: Screen }) {
  useNotice(
    screen.recoveryLost && {
      id: "recovery-key-gone",
      level: "ask",
      name: "Recovery key",
      text: "This device can't show your recovery key any more. If you never saved it, nobody can make you another: keep your password or passkey safe, and stay signed in on a second device.",
      actions: [
        { label: "OK", run: () => client.request({ op: "copyEndSeen" }) },
        {
          label: "Open settings",
          run: () => {
            openSettings("account");
            return client.request({ op: "copyEndSeen" });
          },
        },
      ],
    },
  );
  useNotice(
    forgetsUnvisited && {
      id: "forgets-unvisited",
      level: "ask",
      name: "This device's data",
      text: `This browser deletes what is here, your messages too, after 7 days without a visit. To keep it, add ${APP} to your Home Screen or Dock and sign in there.`,
      actions: [{ label: "See how", run: () => openSettings("devices") }],
      later: laterFor,
    },
  );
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
