// Locks out every other device, for one that may be in someone else's hands:
// new keys, a new passkey or password in place of every old one.

import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import { WorkerError } from "./client";
import { Cancelled, NoPrf, makePasskey, passkeysLikely } from "./passkey";
import { passwordProblem } from "./password";
import { NewPassword } from "./NewPassword";
import { Compared, KEY_HERE } from "./recovery";
import { ChooseHelpers } from "./chooseHelpers";
import { showLast } from "./Setup";
import { client } from "./session";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say, wordsOf } from "./ui/Notice";

/// Locks out every other device, for one that may be in someone else's
/// hands: new keys, a new passkey or password in place of every old one.
export function ChangeKeys({ onChanged, onClose }: { onChanged?: () => void; onClose: () => void }) {
  const [recovery, setRecovery] = useState("");
  const [password, setPassword] = useState("");
  const [needs, setNeeds] = useState<{ password: boolean; passkey: boolean; names: string[]; keyHere: boolean } | null>(null);
  const [stage, setStage] = useState<"form" | "working" | "passkey">("form");
  const [error, setError] = useState<string | null>(null);
  /// The server left out some of the account's lists: asked again, the
  /// change goes on without them.
  const [lost, setLost] = useState(false);
  const [compared, setCompared] = useState(false);
  const screen = useSyncExternalStore(client.subscribeScreen, client.screen);
  const [chosen] = useState(() => !!screen?.home?.helpers?.set || !!screen?.home?.helpers?.ended);
  /// The new keys ended what the friends had, while the recovery key is here.
  const [again, setAgain] = useState(false);
  useEffect(() => {
    Promise.all([client.request<{ password: boolean; names: string[]; keyHere: boolean }>({ op: "keyChangeNeeds" }), passkeysLikely()])
      .then(([account, passkey]) => setNeeds({ password: account.password || !passkey, passkey, names: account.names, keyHere: account.keyHere }))
      .catch((e: Error) => setError(e.message));
  }, []);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!needs) return;
    setError(null);
    const problem = needs.password ? await passwordProblem(password, needs.names).catch(wordsOf) : null;
    if (problem) {
      setError(problem);
      return;
    }
    setStage("working");
    try {
      const options = await client.request<Parameters<typeof makePasskey>[0] | null>({
        op: "changeKeysStart",
        recovery,
        compared,
        passkey: needs.passkey,
        password: needs.password ? password : null,
        anyway: lost,
      });
      let passkey = null;
      if (needs.passkey && options) {
        setStage("passkey");
        passkey = await makePasskey(options);
        setStage("working");
      }
      const left = await client.request<string | null>({ op: "changeKeysFinish", passkey });
      onChanged?.();
      if (chosen) setAgain(true);
      else onClose();
      if (left) showLast({ key: left, after: "Your keys were changed" });
      say(`Your keys were changed. Every other device was signed out and deletes what it kept.${needs?.password ? " Your account code is new, too." : ""}`);
    } catch (e) {
      setStage("form");
      setLost(e instanceof WorkerError && e.code === "LISTS_OLDER");
      if (e instanceof NoPrf) {
        // A password replaces the passkey this browser can't use.
        setNeeds({ ...needs, password: true, passkey: false });
        setError("Your browser's passkeys can't protect an encrypted account here. Choose a password instead.");
      } else if (e instanceof Cancelled) {
        setError("The passkey prompt was closed. Try again.");
      } else {
        setError(e instanceof Error ? e.message : String(e));
      }
    }
  }

  const busy = stage !== "form";
  if (again && screen?.home) return <ChooseHelpers screen={screen} home={screen.home} recovery={recovery} onClose={onClose} />;
  return (
    <Dialog title="Change keys" onClose={onClose}>
      <form onSubmit={submit} className="stack">
        <p>
          If a device you no longer have may be in someone else's hands, change your keys. Every other device is
          signed out and deletes what it kept, and your old passkeys and password stop working: you make new ones now.
        </p>
        {needs?.passkey && (
          <p className="muted">
            If your passkeys sync through an account someone else could open, such as a keychain on a stolen phone,
            secure that account too: it will hold your new passkey as well.
          </p>
        )}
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
            You need your recovery key to change keys. {needs?.keyHere && `${KEY_HERE} `}Without it, remove the device and change your passkey
            provider's and password's own security.
          </small>
        </label>
        <Compared client={client} recovery={recovery} value={compared} disabled={busy} onChange={setCompared} />
        {needs?.password && (
          <>
            <NewPassword hint="changed-password-hint" value={password} onChange={setPassword} names={needs.names} disabled={busy} />
          </>
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <FormEnd
          action={lost ? "Go on anyway" : "Change keys"}
          busy={stage === "passkey" ? "Waiting…" : stage === "working" ? "Changing keys…" : busy && "Change keys"}
          disabled={!needs || !recovery.trim()}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}
