// The recovery key in the settings: whether it opens what the account's
// server keeps for it, and trying the one you saved.

import { useState, type FormEvent } from "react";
import type { Client } from "./client";
import { Setting } from "./ui/Setting";
import { dayOf } from "./shared/dates";
import type { Screen } from "./shared/protocol";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice } from "./ui/Notice";

/// Beside a field that takes the recovery key, where this device can show it.
export const KEY_HERE = "This device still has it: “Save…” under Settings › Privacy and security shows it.";

const HELPS = "Make a new one under “Advanced” below: with your password it counts after 7 days.";

/// Whether this device can still show a recovery key that nobody saved.
export const isUnsaved = ({ recoveryState }: Screen) => recoveryState === "plain" || recoveryState === "copy";

export function ReplaceRecoveryKey({ unsaved, onReplace }: { unsaved: boolean; onReplace: () => void }) {
  return (
    <Setting
      name="New recovery key"
      about={
        unsaved
          ? "Make a new one if someone else may have seen this key. This key then stops working."
          : "Make a new one if someone else may have seen your key. With the old one it counts at once, with your password alone after 7 days. The old one then stops working."
      }
    >
      <button type="button" aria-label="Replace recovery key…" onClick={onReplace}>
        Replace…
      </button>
    </Setting>
  );
}

export function RecoverySetting({
  screen,
  onSave,
  onCheck,
}: {
  screen: Screen;
  onSave: () => void;
  onCheck: () => void;
}) {
  const state = screen.recoveryState;
  const unsaved = isUnsaved(screen);
  const typed = screen.recoveryTyped;
  const next = screen.home?.newKey;
  const left = next && !next.counts ? `A new one counts from ${dayOf(next.due)}. Until then the old one does.` : {
    plain: `${typed ? "You typed it here, but haven't said that you saved it." : "Not saved yet. It gets you back in if you lose your password and your devices."} Once the app was closed, your password shows it.`,
    copy: `${typed ? "You typed it here, but haven't said that you saved it." : "Not saved yet."} This device has a copy that your password opens, which doesn't help if you lose that.`,
    shut: `Never saved. The copy on this device can't be opened any more, as your password changed. ${HELPS}`,
    gone: `Never saved, and not on this device any more. ${HELPS}`,
    held: null,
    unknown: "This device doesn't know whether you saved it. It gets you back in if you lose your password and your devices.",
  }[state];
  return (
    <>
      <Setting
        name="Recovery key"
        about={
          left ?? "Saved. It gets you back in if you lose your password and your devices, and opens what your server keeps for you."
        }
      >
        {unsaved ? (
          <button type="button" aria-label="Save recovery key…" onClick={onSave}>
            Save…
          </button>
        ) : (
          <button type="button" aria-label="Check recovery key…" onClick={onCheck}>
            Check…
          </button>
        )}
      </Setting>
    </>
  );
}

/// Tries the recovery key someone saved on what their server keeps.
export function CheckRecoveryKey({ client, onClose }: { client: Client; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [state, setState] = useState<"form" | "checking" | "right">("form");
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!typed.trim()) return;
    setState("checking");
    setError(null);
    try {
      await client.request({ op: "checkRecovery", recovery: typed });
      setTyped("");
      setState("right");
    } catch (e) {
      setError((e as Error).message);
      setState("form");
    }
  }

  if (state === "right") {
    return (
      <Dialog title="Check your recovery key" onClose={onClose}>
        <div className="stack">
          <p role="status">This is your recovery key, and it opens what your server keeps for you. Keep it where it is.</p>
          <FormEnd action="Done" onAction={onClose} />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="Check your recovery key" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <p>Type or paste the key you saved, to see that it's the right one. It isn't sent anywhere.</p>
        <p className="muted">If you don't have it, there is nothing to check: make a new one instead, under “Advanced”.</p>
        <label>
          <span>Recovery key</span>
          <input
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            autoComplete="off"
            spellCheck={false}
            disabled={state === "checking"}
          />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Check" busy={state === "checking" && "Checking…"} disabled={!typed.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
