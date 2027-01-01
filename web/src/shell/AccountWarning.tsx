// What is wrong with the account on this server, and a name changed there.

import { useState } from "react";
import { NewPassword } from "../NewPassword";
import { WorkerError } from "../client";
import { client } from "../session";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { useListsHere } from "../ui/listsHere";
import { Notice, quietly } from "../ui/Notice";
import { useNotice } from "../notices";
import { RepairMessages } from "../RepairMessages";
import { useRun } from "../settingsState";
import type { Screen } from "../shared/protocol";
import { SignIn } from "../entry/SignInForms";
import { StartFresh } from "../entry/StartedOver";

/// Where the account's name was taken, after a move or as it was made: the
/// name it has instead, which the person types to sign in.
export function useRenamed(renamed: Screen["renamed"]) {
  useNotice(
    renamed && {
      id: "renamed",
      level: "ask",
      name: renamed.moved ? "Your new name" : "The name you sign in with",
      text: renamed.moved ? (
        <>
          Your address is now <strong>{renamed.address}</strong>. Someone here already has the name “{renamed.from}”: perhaps
          you, with an account from before. Sign in with the new name from now on.
        </>
      ) : (
        <>
          You sign in here as <strong>{renamed.address.split("@")[0]}</strong>, because someone already has the name “
          {renamed.from}”.
        </>
      ),
      actions: [{ label: "Got it", run: () => client.request({ op: "renamedRead" }) }],
    },
  );
}

/// The account's standing problem, which the app hears of once it was on
/// screen. On a device that keeps an account its home
/// doesn't know it is signed in to, or doesn't have any more, with the way
/// out.
export function AccountWarning({ screen }: { screen: Screen }) {
  const [open, setOpen] = useState<"again" | "anew" | "renamed" | "fresh" | null>(null);
  const close = () => setOpen(null);
  const address = screen.home?.address;
  const signIn = address ? screen.signIn : null;
  const { warning, repairable } = screen;
  const lacking = screen.home?.lacking;
  useNotice(
    !!warning && {
      id: screen.storageFails ? "storage" : signIn ? "signed-out" : "warning",
      level: "act",
      name: signIn ? "You're signed out" : "Warning",
      text: warning,
      short: screen.storageFails ? `${screen.storageFails === "full" ? "Device full" : "Can't save"}: nothing is sent.` : undefined,
      actions: [
        ...(screen.warningEnds ? [{ label: "OK", run: () => client.request({ op: "warningDone" }) }] : []),
        ...(screen.warningEnds && lacking ? [{ label: "Use what this device has…", run: () => useListsHere(lacking) }] : []),
        ...(repairable ? [{ label: "Repair…", dialog: (close: () => void) => <RepairMessages of={repairable} onClose={close} /> }] : []),
        ...(signIn ? [{ label: signIn === "anew" ? "Make it again…" : "Sign in again…", run: () => setOpen(signIn) }] : []),
        ...(signIn && screen.startedOver ? [{ label: "Start fresh…", run: () => setOpen("fresh") }] : []),
      ],
      onShown: () => quietly(client.request({ op: "warningSeen", warning })),
    },
  );
  return (
    <>
      {open === "fresh" && (
        <Dialog title="Start fresh?" onClose={close}>
          <StartFresh screen={screen} next={null} onKeep={close} keep="Cancel" />
        </Dialog>
      )}
      {open === "again" && address && (
        <Dialog title="Sign in again" onClose={close}>
          <SignIn own={address.slice(0, address.lastIndexOf("@"))} onDone={close} />
        </Dialog>
      )}
      {open === "anew" && address && (
        <SignUpAgain address={address} onClose={close} onRenamed={() => setOpen("renamed")} />
      )}
      {open === "renamed" && (
        <Dialog title="Sign in again" onClose={close}>
          <p>
            Your account is on your server again, under another name, since its old one was taken. The device where you
            made it again shows the new name.
          </p>
          <SignIn own="" onDone={close} />
        </Dialog>
      )}
    </>
  );
}

function SignUpAgain({ address, onClose, onRenamed }: { address: string; onClose: () => void; onRenamed: () => void }) {
  const [password, setPassword] = useState("");
  // The address before and after, where the name was taken.
  const [renamed, setRenamed] = useState<{ from: string; to: string } | null>(null);
  const { busy, error, run } = useRun();
  const name = (of: string) => of.slice(0, of.lastIndexOf("@"));
  if (renamed) {
    return (
      <Dialog title="Your account has a new name" onClose={onClose}>
        <p>
          The name {name(renamed.from)} is taken on your server now, so your address is <strong>{renamed.to}</strong>.
          Sign in with the name {name(renamed.to)} from now on, also on your other devices.
        </p>
        <FormEnd action="Done" onAction={onClose} />
      </Dialog>
    );
  }
  const make = () =>
    client.request<string | null>({ op: "signUpAgain", password }).then(
      (to) => (to ? setRenamed({ from: address, to }) : onClose()),
      (err: Error) => {
        if (!(err instanceof WorkerError) || err.code !== "RENAMED") throw err;
        onRenamed();
      },
    );
  return (
    <Dialog title="Make your account again" onClose={onClose}>
      <form
        className="stack"
        onSubmit={(event) => {
          event.preventDefault();
          if (password) void run(make);
        }}
      >
        <p>
          It's the same account, with the friends, servers and conversations this device has. If you use other devices,
          open the app there afterwards and sign in again with the password you choose here.
        </p>
        <NewPassword label="Choose a password" hint="again-password-hint" value={password} onChange={setPassword} names={[name(address)]} disabled={busy} autoFocus />
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Make account" busy={busy && "Making it…"} disabled={!password} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
