// Locks out every other device, for one that may be in someone else's hands:
// new keys, and a new password in place of the old one.

import { useEffect, useState, type FormEvent } from "react";
import { WorkerError } from "./client";
import { passwordProblem } from "./password";
import { NewPassword } from "./NewPassword";
import { Compared, KEY_HERE } from "./recovery";
import { showLast } from "./Setup";
import { client } from "./session";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say, wordsOf } from "./ui/Notice";

/// Locks out every other device, for one that may be in someone else's
/// hands: new keys, and a new password in place of the old one.
export function ChangeKeys({ onChanged, onClose }: { onChanged?: () => void; onClose: () => void }) {
  const [recovery, setRecovery] = useState("");
  const [password, setPassword] = useState("");
  const [needs, setNeeds] = useState<{ names: string[]; keyHere: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /// The server left out some of the account's lists: asked again, the
  /// change goes on without them.
  const [lost, setLost] = useState(false);
  const [compared, setCompared] = useState(false);
  useEffect(() => {
    client.request<{ names: string[]; keyHere: boolean }>({ op: "keyChangeNeeds" }).then(setNeeds, (e: Error) => setError(e.message));
  }, []);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!needs) return;
    setError(null);
    const problem = await passwordProblem(password, needs.names).catch(wordsOf);
    if (problem) {
      setError(problem);
      return;
    }
    setBusy(true);
    try {
      const left = await client.request<string | null>({ op: "changeKeys", recovery, compared, password, anyway: lost });
      onChanged?.();
      onClose();
      if (left) showLast({ key: left, after: "Your keys were changed" });
      say(`Your keys were changed. Every other device was signed out and deletes what it kept. Your account code is new, too.`);
    } catch (e) {
      setBusy(false);
      setLost(e instanceof WorkerError && e.code === "LISTS_OLDER");
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <Dialog title="Change keys" onClose={onClose}>
      <form onSubmit={submit} className="stack">
        <p>
          If a device you no longer have may be in someone else's hands, change your keys. Every other device is
          signed out and deletes what it kept, and your old password stops working: you choose a new one now.
        </p>
        <label>
          <span>Recovery key</span>
          <input
            value={recovery}
            onChange={(e) => setRecovery(e.target.value)}
            autoComplete="off"
            spellCheck={false}
            disabled={busy}
            autoFocus data-autofocus
          />
          <small className="muted">
            You need your recovery key to change keys. {needs?.keyHere && `${KEY_HERE} `}Without it, remove the device and change your password.
          </small>
        </label>
        <Compared client={client} recovery={recovery} value={compared} disabled={busy} onChange={setCompared} />
        {needs && (
          <NewPassword hint="changed-password-hint" value={password} onChange={setPassword} names={needs.names} disabled={busy} />
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <FormEnd
          action={lost ? "Go on anyway" : "Change keys"}
          busy={busy && "Changing keys…"}
          disabled={!needs || !recovery.trim() || !password}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}
