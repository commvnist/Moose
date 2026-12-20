// Signing out of the device in use, and changing the account's password.

import { useEffect, useState, type FormEvent } from "react";
import { WorkerError } from "./client";
import { unsubscribe } from "./notify";
import { passwordProblem } from "./password";
import { PasswordHint } from "./PasswordHint";
import type { HomeScreen, Screen } from "./protocol";
import { client } from "./session";
import { SaveRecoveryKey } from "./Setup";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";

const others = (home: HomeScreen) => home.devices.filter((d) => !d.current).length;

/// Says what goes and what stays, then signs this device out.
export function SignOut({ home, screen, onClose }: { home: HomeScreen; screen: Screen; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /// The home couldn't be told: this device would stay on the list.
  const [untold, setUntold] = useState(false);
  const [saving, setSaving] = useState(false);
  const alone = others(home) === 0;
  async function signOut() {
    setBusy(true);
    setError(null);
    try {
      await client.request({ op: "signOutHere", anyway: untold });
    } catch (e) {
      setUntold(e instanceof WorkerError && e.code === "STILL_LISTED");
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
      return;
    }
    await unsubscribe().catch(() => {});
    // This browser's own choices too: they name people and places.
    localStorage.clear();
    location.replace("/");
  }
  return (
    <Dialog title="Sign out of this device?" onClose={onClose} start="dialog">
      <div className="stack">
        <p>
          {alone
            ? "The messages and files kept here are deleted. This is your only device, so no other has them and they can't be read again."
            : "The messages and files kept here are deleted. Your other devices keep theirs."}
        </p>
        <p>
          Your account, friends and servers stay. To come back you need your password or passkey: no one can reset it for
          you.
        </p>
        {screen.recovery && (
          <Notice
            kind="warning"
            still
            action={
              <button type="button" disabled={busy} onClick={() => setSaving(true)}>
                Save recovery key…
              </button>
            }
          >
            {alone
              ? "You haven't saved your recovery key, and it is only on this device. If you lose your password or passkey too, your account is lost."
              : "You haven't saved your recovery key, and it is only on this device. Without it you can't lock out a lost device."}
          </Notice>
        )}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action={untold ? "Sign out anyway" : "Sign out"}
          busy={busy && "Signing out…"}
          danger
          onAction={() => void signOut()}
          onCancel={onClose}
        />
      </div>
      {saving && screen.recovery && <SaveRecoveryKey recovery={screen.recovery} onClose={() => setSaving(false)} />}
    </Dialog>
  );
}

export function ChangePassword({ home, onClose }: { home: HomeScreen; onClose: () => void }) {
  const [needs, setNeeds] = useState<{ password: boolean; names: string[] } | null>(null);
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [out, setOut] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    client
      .request<{ password: boolean; names: string[] }>({ op: "keyChangeNeeds" })
      .then(setNeeds, (e: Error) => setError(e.message));
  }, []);
  async function submit(event: FormEvent) {
    event.preventDefault();
    setError(null);
    setBusy(true);
    try {
      const problem = next === current ? "That's the password you have now." : await passwordProblem(next, needs?.names ?? []);
      if (problem) throw new Error(problem);
      await client.request({ op: "changePassword", current, next, signOutOthers: out });
      onClose();
      say(out ? "Your password was changed, and your other devices were signed out." : "Your password was changed.");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  }
  if (needs && !needs.password) {
    return (
      <Dialog title="Change password" onClose={onClose}>
        <p>You sign in with a passkey, so there is no password to change. Your device or password manager keeps it.</p>
        <FormEnd action="Done" onAction={onClose} />
      </Dialog>
    );
  }
  return (
    <Dialog title="Change password" onClose={onClose}>
      <form className="stack" onSubmit={(e) => void submit(e)}>
        {/* So a password manager knows whose password it replaces. */}
        <input type="text" autoComplete="username" value={home.address} readOnly hidden />
        <label>
          <span>Current password</span>
          <input
            type="password"
            value={current}
            onChange={(e) => setCurrent(e.target.value)}
            autoComplete="current-password"
            disabled={busy}
            data-autofocus
          />
        </label>
        <label>
          <span>New password</span>
          <input
            type="password"
            value={next}
            onChange={(e) => setNext(e.target.value)}
            placeholder="At least 12 characters"
            autoComplete="new-password"
            aria-describedby="next-password-hint"
            disabled={busy}
          />
          <PasswordHint id="next-password-hint" password={next} names={needs?.names ?? []} />
        </label>
        {others(home) > 0 && (
          <label className="toggle">
            <input type="checkbox" checked={out} onChange={(e) => setOut(e.target.checked)} disabled={busy} />
            <span>
              <strong>Sign out my other devices</strong>
              <small className="muted">They delete what they kept, and need the new password.</small>
            </span>
          </label>
        )}
        <p className="fine">If someone may have used your old password, change your keys too, under Account.</p>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action="Change"
          busy={busy && "Changing…"}
          disabled={!needs || !current || !next}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}
