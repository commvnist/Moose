// The recovery key in the settings: whether it opens what the account's
// server keeps for it, and trying the one you saved.

import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import type { Client } from "./client";
import { date } from "./shared/dates";
import { Setting } from "./ui/Setting";
import type { Screen } from "./shared/protocol";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, quietly } from "./ui/Notice";

/// Whether this device can show the recovery key.
export const keyHere = (screen: Screen) => screen.recoveryState === "plain" || screen.recoveryState === "copy";

/// Beside a field that takes the recovery key, where this device can show it.
export const KEY_HERE = "This device still has it: “Save…” under Settings › Privacy and security shows it.";

const HELPS = "Nobody can make you another. Keep your passkey, or your password and account code, safe, and stay signed in on a second device.";

/// Whether this device can still show a recovery key that nobody saved.
export const isUnsaved = ({ recoveryState }: Screen) => recoveryState === "plain" || recoveryState === "copy";

export function ReplaceRecoveryKey({ unsaved, onReplace }: { unsaved: boolean; onReplace: () => void }) {
  return (
    <Setting
      name="New recovery key"
      about={
        unsaved
          ? "Make a new one if someone else may have seen this key. This key then stops working."
          : "Make a new one if someone else may have seen your key. You need the old one for this, which then stops working. If you lost it, nobody can give you a new one."
      }
    >
      <button type="button" aria-label="Replace recovery key…" onClick={onReplace}>
        Replace…
      </button>
    </Setting>
  );
}

export function RecoverySetting({
  client,
  screen,
  onSave,
  onCheck,
}: {
  client: Client;
  screen: Screen;
  onSave: () => void;
  onCheck: () => void;
}) {
  // Another device may have changed either since: offline, it shows what
  // was last known.
  useEffect(() => quietly(client.request({ op: "refreshRecovery" })), [client]);
  const stuck = screen.stuckIn;
  const state = screen.recoveryState;
  const unsaved = isUnsaved(screen);
  const typed = screen.recoveryTyped;
  const left = {
    plain: `${typed ? "You typed it here, but haven't said that you saved it." : "Not saved yet. It gets you back in if you lose your password and your devices."} This device keeps it until ${date(Math.floor(screen.recoveryUntil / 1000))}.`,
    copy: `${typed ? "You typed it here, but haven't said that you saved it." : "Never saved."} This device has a copy that your password or passkey opens, which doesn't help if you lose that.`,
    shut: `Never saved. The copy on this device can't be opened any more, as your password or passkey changed. ${HELPS}`,
    gone: `Never saved, and gone from this device. ${HELPS}`,
    held: null,
    unknown: "This device doesn't know whether you saved it. It gets you back in if you lose your password and your devices.",
  }[state];
  return (
    <>
      <Setting
        name="Recovery key"
        about={
          left && !(state === "unknown" && screen.vaultLocked === "signedOut")
            ? left
            : screen.vaultLocked === "yes"
              ? "Saved. It gets you back in, locks out a lost device, and opens what your server keeps for you."
              : screen.vaultLocked === "signedOut"
                ? "Sign in again on this device, so your recovery key can open what your server keeps for you."
                : "Locks out a lost device that someone else may be using. Connect to your server to see whether it also opens what is kept there."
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
      {stuck.length > 0 && (
        <p className="fine">
          Changing your keys doesn't lock a lost device out of {new Intl.ListFormat("en").format(stuck)}, because
          your new recovery key doesn't count there. To fix that, leave and join again with a new invite.
        </p>
      )}
    </>
  );
}

/// Asks whether the person compared safety numbers, once the `recovery` key is
/// typed and nothing shows that this is the account it was made for. What
/// they are doing goes on without waiting for this.
export function Compared({ client, recovery, value, disabled, onChange }: { client: Client; recovery: string; value: boolean; disabled: boolean; onChange: (value: boolean) => void }) {
  const screen = useSyncExternalStore(client.subscribeScreen, client.screen);
  const unsure = !!screen?.accountUnsure;
  const [asks, setAsks] = useState(false);
  useEffect(() => {
    if (!unsure || !recovery.trim()) return;
    let on = true;
    // Out of reach, there is nothing to ask about yet.
    quietly(client.request<boolean>({ op: "askCompared", recovery }).then((answer) => on && setAsks(answer)));
    return () => {
      on = false;
    };
  }, [client, recovery, unsure]);
  if (!unsure || !asks) return null;
  return <ComparedBox value={value} disabled={disabled} onChange={onChange} />;
}

function ComparedBox({ value, disabled, onChange }: { value: boolean; disabled: boolean; onChange: (value: boolean) => void }) {
  return (
    <label className="toggle">
      <input type="checkbox" checked={value} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
      <span>
        <strong>I compared safety numbers with a friend, and they match</strong>
        <small className="muted">
          Nothing has shown this device yet that this is the account your recovery key was made for. Tick this once you have compared them, and a sign-in
          with the key won't warn you of it. You can go on without this.
        </small>
      </span>
    </label>
  );
}

/// Tries the recovery key someone saved on what their server keeps.
export function CheckRecoveryKey({ client, onClose }: { client: Client; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [compared, setCompared] = useState(false);
  const [state, setState] = useState<"form" | "checking" | "right">("form");
  /// The key is right, and nothing shows whose account this is: asked there
  /// too, as the check may be over before the form could.
  const [asks, setAsks] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!typed.trim()) return;
    setState("checking");
    setError(null);
    try {
      const unsure = await client.request<boolean>({ op: "checkRecovery", recovery: typed, compared });
      if (!unsure) setTyped("");
      setAsks(unsure);
      setState("right");
    } catch (e) {
      setError((e as Error).message);
      setState("form");
    }
  }

  async function finish() {
    if (asks && compared) {
      setBusy(true);
      setError(null);
      try {
        await client.request({ op: "checkRecovery", recovery: typed, compared });
      } catch (e) {
        setError((e as Error).message);
        setBusy(false);
        return;
      }
    }
    onClose();
  }

  if (state === "right") {
    return (
      <Dialog title="Check your recovery key" onClose={onClose}>
        <div className="stack">
          <p role="status">This is your recovery key, and it opens what your server keeps for you. Keep it where it is.</p>
          {asks && <ComparedBox value={compared} disabled={busy} onChange={setCompared} />}
          {error && <Notice kind="error">{error}</Notice>}
          <FormEnd action="Done" busy={busy && "Saving…"} onAction={() => void finish()} />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="Check your recovery key" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <p>Type or paste the key you saved, to see that it's the right one. It isn't sent anywhere.</p>
        <p className="muted">If you don't have it, there is nothing to check: nobody can make you another.</p>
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
        <Compared client={client} recovery={typed} value={compared} disabled={state === "checking"} onChange={setCompared} />
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Check" busy={state === "checking" && "Checking…"} disabled={!typed.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
