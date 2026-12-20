// The recovery key in the settings: whether it opens what the account's
// server keeps for it, and trying the one you saved.

import { useEffect, useState, type FormEvent } from "react";
import type { Client } from "./client";
import { Dialog, Setting } from "./Manage";
import type { Screen } from "./protocol";

export function RecoverySetting({
  client,
  screen,
  onCheck,
  onReplace,
}: {
  client: Client;
  screen: Screen | null;
  onCheck: () => void;
  onReplace: () => void;
}) {
  // Another device may have changed either since: offline, it shows what
  // was last known.
  useEffect(() => void client.request({ op: "refreshRecovery" }).catch(() => {}), [client]);
  const stuck = screen?.stuckIn ?? [];
  return (
    <>
      <Setting
        name="Recovery key"
        about={
          screen?.vaultLocked === "yes"
            ? "Locks out a lost device that someone else may be using, and opens what your server keeps for you."
            : screen?.vaultLocked === "signedOut"
              ? "Sign in again on this device, so your recovery key can open what your server keeps for you."
              : "Locks out a lost device that someone else may be using. Connect to your server to see whether it also opens what is kept there."
        }
      >
        <div className="row">
          <button type="button" aria-label="Check recovery key…" onClick={onCheck}>
            Check…
          </button>
          <button type="button" aria-label="Replace recovery key…" onClick={onReplace}>
            Replace…
          </button>
        </div>
      </Setting>
      {stuck.length > 0 && (
        <p className="fine">
          Changing your keys doesn't lock a lost device out of {new Intl.ListFormat("en").format(stuck)}, because your recovery
          key was replaced by an older version of the app. To fix that, leave and join again with a new invite.
        </p>
      )}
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
          <div className="actions">
            <button type="button" className="primary" onClick={onClose}>
              Done
            </button>
          </div>
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="Check your recovery key" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <p>Type or paste the key you saved, to see that it's the right one. It isn't sent anywhere.</p>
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
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" type="submit" disabled={state === "checking" || !typed.trim()}>
            {state === "checking" ? "Checking…" : "Check"}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
