// Signing in with the recovery key, signing out of the device in use,
// changing the account's password and deleting the account.

import { useEffect, useState, type FormEvent } from "react";
import { WorkerError } from "./client";
import { noteAccount, notingFirst } from "./keep";
import { clearBrowser } from "./notify";
import { passwordProblem } from "./password";
import { ShowAccountCode } from "./AccountCode";
import { NewPassword } from "./NewPassword";
import type { Deleted, HomeScreen, Screen } from "./shared/protocol";
import { Leaving, useOnceLeft, useStays } from "./Leaving";
import { client } from "./session";
import { KEY_HERE } from "./recovery";
import { DeviceTicks } from "./renew";
import { SaveRecoveryKey } from "./Setup";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, quietly } from "./ui/Notice";

const others = (home: HomeScreen) => home.devices.filter((d) => !d.current).length;

/// Says what goes and what stays, then signs this device out.
export function SignOut({ home, screen, onClose }: { home: HomeScreen; screen: Screen; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /// The home couldn't be told: this device would stay on the list.
  const [untold, setUntold] = useState(false);
  /// Signed out, but what is stored here isn't deleted yet.
  const [out, waitForIt] = useOnceLeft(() => leave());
  const [saving, setSaving] = useState(false);
  const alone = others(home) === 0;
  const [unsent, setUnsent] = useState(0);
  useEffect(() => {
    client.request<number | null>({ op: "unsentCount" }).then(
      (n) => setUnsent(n ?? 0),
      (e: unknown) => console.error("the messages not sent couldn't be counted", e),
    );
  }, []);
  async function signOut() {
    setBusy(true);
    setError(null);
    try {
      await notingFirst(() => client.request({ op: "signOutHere", anyway: untold }));
    } catch (e) {
      setUntold(e instanceof WorkerError && e.code === "STILL_LISTED");
      if (e instanceof WorkerError && e.code === "UNDELETED") return waitForIt();
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
      return;
    }
    await leave();
  }
  async function leave() {
    await clearBrowser();
    location.replace("/");
  }
  if (out) {
    return (
      <Dialog title="You're signed out">
        <div className="stack">
          <Leaving />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="Sign out of this device?" onClose={onClose} start="dialog">
      <div className="stack">
        <p>
          {alone
            ? "The messages and files kept here are deleted. This is your only device, so no other has them and they can't be read again."
            : "The messages and files kept here are deleted. Your other devices keep theirs."}
        </p>
        {unsent > 0 && (
          <p>
            <strong>{unsent === 1 ? "1 message you wrote hasn't been sent, and is deleted too." : `${unsent} messages you wrote haven't been sent, and are deleted too.`}</strong>
          </p>
        )}
        <p>
          Your account, friends and servers stay. To come back, sign in as <strong>{home.address}</strong> with your
          password and account code, or with your recovery key: no one can reset them for you.
        </p>
        <ShowAccountCode />
        {(screen.recoveryState === "plain" || screen.recoveryState === "copy") && (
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
              ? "You haven't saved your recovery key, and it is only on this device. If you lose your password or its account code, too, your account is lost."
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
      {saving && <SaveRecoveryKey screen={screen} onClose={() => setSaving(false)} />}
    </Dialog>
  );
}

/// What someone can still do who can't sign in with a password, the easiest
/// first, down to starting again.
export function ForgotPassword({ onRecovery, onBack }: { onRecovery: () => void; onBack: () => void }) {
  const [none, setNone] = useState(false);
  if (none) {
    return (
      <div className="stack sign-in">
        <p>
          Then nobody can open that account again, not even whoever runs this server: only you had its keys. Your messages stay with the
          people you wrote to.
        </p>
        <p>
          Start again with a new account: open an invite link to a community here, or ask its owner for one. Then tell your friends your new
          address, so they can remove the old one.
        </p>
        <button type="button" className="primary" onClick={() => location.assign("/")}>
          OK
        </button>
        <button type="button" className="link" onClick={() => setNone(false)}>
          Back
        </button>
      </div>
    );
  }
  return (
    <div className="stack sign-in">
      <p>
        <strong>Are you still signed in anywhere?</strong> Choose "Use a signed-in device" here: it signs this one in without your password. Missing only
        your account code? It is shown there, under Settings › Privacy and security › Account code.
      </p>
      <button type="button" className="wide" onClick={onRecovery}>
        Use your recovery key
      </button>
      <button type="button" className="wide" onClick={() => setNone(true)}>
        I have none of these
      </button>
      <button type="button" className="link" onClick={onBack}>
        Back
      </button>
    </div>
  );
}

/// Says that a sign-in was stopped as the server left out some of the
/// account's lists, `about` naming them and what going on means.
export function ListsMissing({ about, onDone, onBack }: { about: string; onDone: () => void; onBack: (error?: string) => void }) {
  const [said, setSaid] = useState(about);
  const [busy, setBusy] = useState<"again" | "anyway" | null>(null);
  async function goOn(anyway: boolean) {
    setBusy(anyway ? "anyway" : "again");
    try {
      await client.request({ op: "signInGoOn", anyway });
      onDone();
    } catch (e) {
      const { message } = e as Error;
      if (e instanceof WorkerError && e.code === "LISTS_OLDER") {
        setSaid(message);
        setBusy(null);
      } else {
        onBack(message);
      }
    }
  }
  return (
    <div className="stack sign-in">
      <Notice kind="warning">{said}</Notice>
      <button type="button" className="primary" onClick={() => void goOn(false)} disabled={busy !== null}>
        {busy === "again" ? "Trying again…" : "Try again"}
      </button>
      <button type="button" className="wide" onClick={() => void goOn(true)} disabled={busy !== null}>
        {busy === "anyway" ? "Signing in…" : "Sign in anyway"}
      </button>
      <button
        type="button"
        className="link"
        onClick={() => {
          quietly(client.request({ op: "signInStop" }));
          onBack();
        }}
        disabled={busy !== null}
      >
        Cancel
      </button>
    </div>
  );
}

/// Signs this browser in with the recovery key, for someone who lost their
/// password and devices: then they choose a new password, and which of their
/// devices stay on the account. `fixed` where
/// the account kept here is the one to sign in to.
export function SignInRecovery({
  name: given,
  fixed,
  inviteCode,
  onDone,
  onBack,
  onStopped,
}: {
  name: string;
  fixed: boolean;
  inviteCode?: string;
  onDone: () => void;
  onBack: () => void;
  onStopped: (e: unknown) => boolean;
}) {
  const [name, setName] = useState(given);
  const [recovery, setRecovery] = useState("");
  const [password, setPassword] = useState("");
  /// The account's devices, once the key opened it, and those that stay.
  const [devices, setDevices] = useState<HomeScreen["devices"] | null>(null);
  const [keep, setKeep] = useState<string[]>([]);
  /// The server left out some of the account's lists: asked again, it goes on
  /// without them.
  const [lost, setLost] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /// Why the server's word alone says that the account is theirs.
  const [doubt, setDoubt] = useState<string | null>(null);
  const ready = name.trim() && recovery.trim();
  const look = async () => {
    setDevices(await client.request<HomeScreen["devices"]>({ op: "signInRecovery", name, recovery, inviteCode, anyway: doubt ?? undefined }));
    setKeep([]);
  };
  async function open(event: FormEvent) {
    event.preventDefault();
    if (!ready) return;
    setBusy(true);
    setError(null);
    try {
      await look();
    } catch (e) {
      if (onStopped(e)) return;
      const { message } = e as Error;
      if (e instanceof WorkerError && e.code === "UNCONFIRMED") setDoubt(message);
      else setError(message);
    }
    setBusy(false);
  }
  async function signIn(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const problem = await passwordProblem(password, [name]);
      if (problem) throw new Error(problem);
      await client.request({ op: "signInRenew", password, keep, anyway: lost });
      onDone();
    } catch (e) {
      const { message } = e as Error;
      const code = e instanceof WorkerError ? e.code : undefined;
      setLost(code === "LISTS_OLDER");
      setError(message);
      if (code === "DEVICES_CHANGED") await look().catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
      setBusy(false);
    }
  }
  const stop = () => {
    quietly(client.request({ op: "signInStop" }));
    setDevices(null);
    setError(null);
  };
  if (devices) {
    return (
      <form onSubmit={(e) => void signIn(e)} className="stack sign-in">
        <p>Your recovery key opens your account. Choose a new password: the old one stops working, and your account gets new keys.</p>
        <NewPassword hint="recovered-password-hint" value={password} onChange={setPassword} names={[name]} disabled={busy} />
        {devices.some((d) => !d.current) && (
          <DeviceTicks
            title="Your devices"
            about="Tick what you still have and want to keep signed in. Every other device leaves your account and deletes what it kept."
            devices={devices}
            ticked={keep}
            onTick={setKeep}
            disabled={busy}
          />
        )}
        {error && <Notice kind="error">{error}</Notice>}
        <button className="primary" type="submit" disabled={busy || !password}>
          {busy ? "Signing in…" : lost ? "Sign in anyway" : "Sign in"}
        </button>
        <button type="button" className="link" onClick={stop} disabled={busy}>
          Back
        </button>
      </form>
    );
  }
  return (
    <form onSubmit={(e) => void open(e)} className="stack sign-in">
      <label>
        <span>Your name here</span>
        <input
          value={name}
          onChange={(e) => {
            setName(e.target.value);
            setDoubt(null);
          }}
          placeholder={`you@${location.hostname}`}
          autoComplete="username"
          readOnly={fixed}
          disabled={busy}
        />
      </label>
      <label>
        <span>Recovery key</span>
        <input
          value={recovery}
          onChange={(e) => {
            setRecovery(e.target.value);
            setDoubt(null);
          }}
          autoComplete="off"
          spellCheck={false}
          disabled={busy}
        />
      </label>
      {doubt && <Notice kind="warning">{doubt}</Notice>}
      {error && <Notice kind="error">{error}</Notice>}
      <button className="primary" type="submit" disabled={busy || !ready}>
        {busy ? "Looking…" : doubt ? "Go on anyway" : "Continue"}
      </button>
      <button type="button" className="link" onClick={onBack} disabled={busy}>
        Sign in another way
      </button>
    </form>
  );
}

/// Says what goes and what can't, and deletes the account by its recovery
/// key.
export function DeleteAccount({ home, keyHere, onClose }: { home: HomeScreen; keyHere: boolean; onClose: () => void }) {
  const [recovery, setRecovery] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stays = useStays();
  /// Once deleted: the communities and groups that go on listing it.
  const [listing, setListing] = useState<string[] | null>(null);
  /// Communities that this device knows nothing of now, to be asked about.
  const [unread, setUnread] = useState<string[]>([]);
  async function remove(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const done = await notingFirst(() => client.request<Deleted>({ op: "deleteAccount", recovery, confirmed: unread }));
      if (!done.deleted) {
        noteAccount();
        setUnread(done.unread);
        setBusy(false);
        return;
      }
      setListing(done.listing);
      await clearBrowser();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  }
  if (listing) {
    const done = () => location.replace("/");
    return (
      <Dialog title="Your account is deleted" onClose={stays ? undefined : done}>
        <div className="stack">
          <p>Your other devices delete what they kept the next time they're online.</p>
          <Leaving />
          {listing.length > 0 && <p>These weren't left and still list you as a member: {listing.join(", ")}.</p>}
          <FormEnd action="Done" disabled={stays} onAction={done} />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="Delete your account?" onClose={onClose}>
      <form className="stack" onSubmit={remove}>
        <p>
          {home.address} is deleted from its server, with your friends list and settings, and you leave your communities and
          groups. Your devices delete the messages and files they kept. This can't be undone, and nobody can use the name
          again.
        </p>
        <p>What you sent stays with the people you sent it to.</p>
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
          <small className="muted">{keyHere && `${KEY_HERE} `}Asked for so that nobody who only learned your password can do this.</small>
        </label>
        {unread.length > 0 && (
          <Notice kind="error">
            This device can't read {unread.join(", ")} now. You'd stay on the member list there, and a community you own
            would be left with nobody to manage it. Delete your account anyway?
          </Notice>
        )}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action={unread.length > 0 ? "Delete anyway" : "Delete account"} danger busy={busy && "Deleting…"} disabled={!recovery.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
