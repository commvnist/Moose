// Taking a device off the account that was there before this one, or erasing
// one already off, which takes the recovery key.

import { useState } from "react";
import { client } from "./session";
import { useRun } from "./settingsState";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice } from "./ui/Notice";

/// Takes a device off that was on the account before this one, or erases
/// one already `off`: only the recovery key has it delete what it kept,
/// since whoever learned the password could be on this one.
/// `first`: done before that, as the person chose.
export function RemoveEarlier({ device, name, off, first, onClose }: { device: string; name: string; off: boolean; first?: () => Promise<void>; onClose: () => void }) {
  const [recovery, setRecovery] = useState("");
  const { busy, error, run } = useRun();
  const erases = off || recovery.trim() !== "";
  return (
    <Dialog title={off ? `Erase ${name}?` : `Remove ${name} from your account?`} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(event) => {
          event.preventDefault();
          void run(async () => {
            await first?.();
            await client.request({ op: off ? "eraseOther" : "removeDevice", device, recovery });
            onClose();
          });
        }}
      >
        <p>
          {off
            ? "It was on your account before this device, so erasing it takes your recovery key."
            : "It's signed out everywhere. It was on your account before this device, so it keeps the messages it has, unless you enter your recovery key: then it deletes them the next time it's online."}
        </p>
        <label>
          <span>{off ? "Recovery key" : "Recovery key (only to erase it too)"}</span>
          <input
            value={recovery}
            onChange={(e) => setRecovery(e.target.value)}
            autoComplete="off"
            spellCheck={false}
            disabled={busy}
            autoFocus data-autofocus
          />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action={off ? "Erase" : erases ? "Remove and erase" : "Remove"}
          danger
          busy={busy && (erases ? "Erasing…" : "Removing…")}
          disabled={off && !recovery.trim()}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}
