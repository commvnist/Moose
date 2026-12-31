// What follows once a device that isn't in the person's hands was signed out:
// new keys, which alone make a copy of the old ones useless, or without the
// recovery key the honest rest.

import { useState } from "react";
import type { HomeScreen } from "./shared/protocol";
import { KEY_HERE } from "./recovery";
import { ChangeKeys } from "./changeKeys";
import { ChangePassword } from "./SignIn";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";

/// `lost`: the name of a device the person no longer has; without it, a
/// stranger had signed in. `erases`: the lost one deletes what it kept once
/// it is online. `before`: the stranger's sign-in was over already. `onDone`: the person went as far as they could.
export function ShutOut({
  lost,
  erases,
  before,
  home,
  keyHere,
  onDone,
  onClose,
}: {
  lost?: string;
  erases?: boolean;
  before?: boolean;
  home: HomeScreen;
  keyHere: boolean;
  onDone?: () => void;
  onClose: () => void;
}) {
  const [step, setStep] = useState<"ask" | "keys" | "without" | "password">("ask");
  const done = () => {
    onDone?.();
    onClose();
  };
  if (step === "keys") return <ChangeKeys onChanged={onDone} onClose={onClose} />;
  if (step === "password") return <ChangePassword home={home} onChanged={onDone} onClose={onClose} />;
  if (step === "ask") {
    return (
      <Dialog title={lost ? "It's signed out. Make new keys too?" : `${before ? "That sign-in is over already" : "It's signed out"}. Do you have your recovery key?`} onClose={onClose}>
        <div className="stack">
          <p>
            {lost
              ? "A lost device still knows your account's keys. New keys make those useless to whoever has it."
              : "Whoever signed in may have copied your account's keys. New keys make that copy useless."}{" "}
            For that you need your recovery key. {keyHere && KEY_HERE}
          </p>
          <FormEnd action="Make new keys…" onAction={() => setStep("keys")} onCancel={() => setStep("without")} cancel="I don't have the key" />
        </div>
      </Dialog>
    );
  }
  const later = " If you find your recovery key, change your keys under Settings › Privacy and security.";
  if (lost) {
    return (
      <Dialog title={`What ${lost} can still do`} onClose={onClose}>
        <div className="stack">
          <p>
            It can't sign in to your account any more. {erases ? "It deletes its messages the next time it's online." : "It keeps the messages it has."}
          </p>
          <p>
            Whoever has it and can open it may {erases && "until then "}read those messages. With the keys on it they could also read new ones and
            write as you. Only new keys stop that.{later}
          </p>
          <FormEnd action="OK" onAction={done} />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="The stranger may still hold your old keys" onClose={onClose}>
      <div className="stack">
        <p>With them they could read new messages and write as you. Only new keys stop that.{later}</p>
        {home.noPassword ? (
          <>
            <p>
              You sign in with a passkey, so they had your passkey or your recovery key. Secure the account your passkeys are saved in, such as
              your phone's or browser's.
            </p>
            <FormEnd action="OK" onAction={done} />
          </>
        ) : (
          <>
            <p>A new password at least keeps them from signing in again.</p>
            <FormEnd action="Set a new password…" onAction={() => setStep("password")} onCancel={onClose} cancel="Not now" />
          </>
        )}
      </div>
    </Dialog>
  );
}
