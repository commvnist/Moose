// The account's passkeys in Settings: adding and removing one takes a way
// into the account besides this device, and every other device is told.

import { useEffect, useState, type FormEvent } from "react";
import { full } from "./dates";
import { Cancelled, makePasskey, passkeysLikely, type MadePasskey } from "./passkey";
import type { HomeScreen, OwnPasskeys } from "./protocol";
import { client } from "./session";
import { useRun } from "./Settings";
import { phonePasskey } from "./phonePasskey";
import { inApp } from "./system";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";
import { useWayIn } from "./WayIn";

export function Passkeys({ home, onClose }: { home: HomeScreen; onClose: () => void }) {
  const [own, setOwn] = useState<OwnPasskeys | null | undefined>(undefined);
  const [canMake, setCanMake] = useState(false);
  const [step, setStep] = useState<{ remove: string } | { adding: string; passkey: MadePasskey } | null>(null);
  const { busy, error, run } = useRun();
  const read = () => client.request<OwnPasskeys | null>({ op: "passkeys" }).then(setOwn);
  useEffect(() => {
    void run(read);
    void passkeysLikely().then((likely) => setCanMake(likely && (!inApp || !!phonePasskey)));
  }, []);
  const make = () =>
    run(async () => {
      const { ceremony, options } = await client.request<{ ceremony: string; options: Parameters<typeof makePasskey>[0] }>({
        op: "addPasskeyStart",
      });
      try {
        setStep({ adding: ceremony, passkey: await makePasskey(options) });
      } catch (e) {
        if (e instanceof Cancelled) throw new Error("The passkey prompt was closed. Try again.");
        throw e;
      }
    });
  if (step) {
    const done = () => {
      setStep(null);
      void run(read);
    };
    return <Confirm step={step} home={home} onDone={done} onClose={() => setStep(null)} />;
  }
  const only = own && !own.password && own.passkeys.length === 1;
  return (
    <Dialog title="Passkeys" onClose={onClose}>
      <div className="stack">
        <p className="muted">A passkey signs you in with your phone, computer or security key, with nothing to type.</p>
        {own === null && <p>Your server can't show your passkeys yet. Whoever runs it needs to update it.</p>}
        {own?.passkeys.length === 0 && <p>You have none.</p>}
        {!!own?.passkeys.length && (
          <ul className="people">
            {own.passkeys.map((p) => (
              <li key={p.id}>
                <span className="who">
                  <strong>Passkey</strong>
                  <small className="muted">Added {full(p.created)}</small>
                </span>
                {!only && (
                  <button type="button" onClick={() => setStep({ remove: p.id })}>
                    Remove…
                  </button>
                )}
              </li>
            ))}
          </ul>
        )}
        {only && <p className="fine">This is your only way to sign in, so it can't be removed. Set a password or add another passkey first.</p>}
        {own && !canMake && <p className="fine">To add one, open {location.host} in a browser and sign in there.</p>}
        {error && <Notice kind="error">{error}</Notice>}
        {own && canMake ? (
          <FormEnd action="Add a passkey…" busy={busy && "Waiting for your passkey…"} onAction={() => void make()} onCancel={onClose} cancel="Done" />
        ) : (
          <FormEnd action="Done" onAction={onClose} />
        )}
      </div>
    </Dialog>
  );
}

/// Asks for a way in, then adds the passkey made or removes the one chosen.
function Confirm({
  step,
  home,
  onDone,
  onClose,
}: {
  step: { remove: string } | { adding: string; passkey: MadePasskey };
  home: HomeScreen;
  onDone: () => void;
  onClose: () => void;
}) {
  const removing = "remove" in step;
  const way = useWayIn(home.noPassword === true);
  const { busy, error, run } = useRun();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    void run(async () => {
      const shown = await way.show();
      await client.request(
        removing
          ? { op: "removePasskey", id: step.remove, way: shown }
          : { op: "addPasskeyFinish", adding: step.adding, passkey: step.passkey, way: shown },
      );
      say(removing ? "That passkey doesn't sign in any more. Delete it where it's saved, too." : "You can sign in with your new passkey now.");
      onDone();
    });
  };
  return (
    <Dialog title={removing ? "Remove this passkey?" : "Is this you?"} onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <p>
          {removing
            ? "It can't sign in to your account any more. Your devices stay signed in and are told."
            : "One more step, so that nobody who finds this device open can add a passkey of theirs. Your other devices are told."}
        </p>
        {!removing && home.noPassword && <p className="fine">Use a passkey you had before, not the new one.</p>}
        {way.fields(busy)}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action={removing ? "Remove" : "Add passkey"}
          danger={removing}
          busy={busy && (removing ? "Removing…" : "Adding…")}
          disabled={!way.ready}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}
