// What the settings show in the Android app only.

import { useEffect, useState } from "react";
import type { Client } from "./client";
import { NoFinger } from "./fingerError";
import { platform } from "./platform";
import type { LockState } from "./shared/protocol";
import { Setting } from "./ui/Setting";
import { FormEnd } from "./ui/FormEnd";
import { Notice } from "./ui/Notice";

const updates = platform.updates;
const phonePasskey = platform.passkey;
const finger = platform.finger;

/// Opens the app's own window about its updates, which alone can change
/// anything about them. Null outside the Android app.
export function AppUpdates() {
  if (!updates) return null;
  return (
    <Setting name="App updates" about="Whether new versions install by themselves.">
      <button type="button" onClick={() => updates.open()}>
        Open…
      </button>
    </Setting>
  );
}

/// Opening this device with a finger or face, beside its PIN or password.
/// Null where that isn't asked for at each start, and where the phone can't.
export function FingerprintLock({ client, state, onChanged }: { client: Client; state: LockState; onChanged: () => unknown }) {
  const [can, setCan] = useState<"yes" | "enrol" | "no">("no");
  const [asking, setAsking] = useState(false);
  const [current, setCurrent] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!finger) return;
    const phone = finger;
    const look = () => void phone.state().then(setCan);
    look();
    // A finger may have been added in Android's settings meanwhile.
    document.addEventListener("visibilitychange", look);
    return () => document.removeEventListener("visibilitychange", look);
  }, []);
  if (!finger || !state.pin || !state.asks || (can === "no" && !state.finger)) return null;
  const phone = finger;
  const close = () => {
    setAsking(false);
    setCurrent("");
    setError(null);
  };
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    const proof = { pin: current };
    try {
      if (state.finger) {
        await client.request({ op: "lockFinger", current: proof, finger: null });
        await phone.off();
      } else {
        // A wrong PIN is refused before the finger is asked for.
        await client.request({ op: "lockCheck", current: proof });
        await client.request({ op: "lockFinger", current: proof, finger: await phone.make() });
      }
      close();
      await onChanged();
    } catch (err) {
      setError(err instanceof NoFinger && err.cancelled ? "Your finger or face wasn't used. Nothing changed." : (err as Error).message);
    } finally {
      setBusy(false);
    }
  };
  const about = state.finger
    ? "Opens the app. Your PIN or password works too."
    : can === "enrol"
      ? "Add a fingerprint in Android's settings first."
      : "Opens the app without typing. Anyone whose finger or face opens it can read your messages.";
  if (!asking) {
    return (
      <Setting name="Fingerprint or face" about={about}>
        <button type="button" aria-label={state.finger ? "Turn off fingerprint or face…" : "Turn on fingerprint or face…"} disabled={!state.finger && can !== "yes"} onClick={() => setAsking(true)}>
          {state.finger ? "Turn off…" : "Turn on…"}
        </button>
      </Setting>
    );
  }
  return (
    <form onSubmit={(e) => void submit(e)} className="stack">
      <label>
        <span>Current PIN or password</span>
        <input type="password" inputMode={state.digits ? "numeric" : undefined} value={current} onChange={(e) => setCurrent(e.target.value)} autoComplete="off" autoFocus disabled={busy} />
      </label>
      {phonePasskey && !state.finger && (
        <p className="fine">If you keep a passkey for this account on this phone too, whoever knows the phone's own PIN may be able to sign in with it.</p>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <FormEnd action={state.finger ? "Turn off" : "Turn on"} busy={busy && "Saving…"} disabled={!current} onCancel={close} />
    </form>
  );
}
