// Signing in with the recovery key, signing out of the device in use,
// changing the account's password and deleting the account.

import { useEffect, useState, type FormEvent } from "react";
import { WorkerError } from "./client";
import { noteAccount, notingFirst } from "./keep";
import { clearBrowser } from "./notify";
import { useNoPasskeys } from "./noPasskeys";
import { passwordProblem } from "./password";
import { PasswordHint } from "./PasswordHint";
import { SuggestPassword } from "./SuggestPassword";
import { full } from "./dates";
import { lockPasskeyPrf } from "./passkey";
import type { Deleted, HomeScreen, LockState, OwnPasskeys, Screen } from "./protocol";
import { client } from "./session";
import { Compared, KEY_HERE } from "./recovery";
import { SaveRecoveryKey, showLast } from "./Setup";
import { askPasskey, usePasskeysHere } from "./WayIn";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, quietly, say } from "./ui/Notice";

const others = (home: HomeScreen) => home.devices.filter((d) => !d.current).length;

/// Says what goes and what stays, then signs this device out.
export function SignOut({ home, screen, onClose }: { home: HomeScreen; screen: Screen; onClose: () => void }) {
  const noPasskeys = useNoPasskeys();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /// The home couldn't be told: this device would stay on the list.
  const [untold, setUntold] = useState(false);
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
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
      return;
    }
    await clearBrowser();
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
        {unsent > 0 && (
          <p>
            <strong>{unsent === 1 ? "1 message you wrote hasn't been sent, and is deleted too." : `${unsent} messages you wrote haven't been sent, and are deleted too.`}</strong>
          </p>
        )}
        <p>
          Your account, friends and servers stay. To come back, sign in as <strong>{home.address}</strong> with your
          password or passkey: no one can reset it for you.
        </p>
        {noPasskeys && home.noPassword && (
          <Notice kind="warning" still>
            You have no password, and this app can't use your passkey. To come back here without another signed-in device, set a
            password first, under Privacy and security.
          </Notice>
        )}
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
      {saving && <SaveRecoveryKey screen={screen} onClose={() => setSaving(false)} />}
    </Dialog>
  );
}

export function ChangePassword({ home, onChanged, onClose }: { home: HomeScreen; onChanged?: () => void; onClose: () => void }) {
  const [needs, setNeeds] = useState<{ password: boolean; names: string[]; keyHere: boolean } | null>(null);
  const [current, setCurrent] = useState("");
  /// The recovery key as typed, in place of a password that was forgotten or
  /// that the account doesn't have.
  const [recovery, setRecovery] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  const [compared, setCompared] = useState(false);
  const first = needs?.password === false;
  const [hasPasskey, setHasPasskey] = useState(false);
  const passkeys = usePasskeysHere() && hasPasskey;
  const [chosen, setByPasskey] = useState<boolean | null>(null);
  const byPasskey = passkeys && (chosen ?? (first && !recovery));
  const [next, setNext] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    client
      .request<{ password: boolean; names: string[]; keyHere: boolean }>({ op: "keyChangeNeeds" })
      .then(
        (found) => {
          if (!found.password) setRecovery("");
          setNeeds(found);
        },
        (e: Error) => setError(e.message),
      );
    // Out of reach, or a home that takes none here: the other ways stay.
    client.request<OwnPasskeys | null>({ op: "passkeys" }).then(
      (own) => setHasPasskey(!!own?.passkeys.length),
      () => undefined,
    );
  }, []);
  async function submit(event: FormEvent) {
    event.preventDefault();
    setError(null);
    setBusy(true);
    try {
      const problem = !byPasskey && recovery === null && next === current ? "That's the password you have now." : await passwordProblem(next, needs?.names ?? []);
      if (problem) throw new Error(problem);
      let shown: object = recovery === null ? {} : { recovery, compared };
      if (byPasskey) {
        const { passkey, ceremony } = await askPasskey();
        const { credential, prfOutput, credentialId } = passkey;
        shown = { passkey: { ceremony, credential, prfOutput, credentialId } };
      }
      const left = await client.request<string | null>({ op: "changePassword", current: byPasskey ? "" : current, next, ...shown });
      onChanged?.();
      onClose();
      if (left) showLast({ key: left, after: "Your new password works" });
      say(first ? "You can sign in with your password now." : "Your password was changed.");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  }
  if (asking) return <AskPassword home={home} names={needs?.names ?? []} onDone={onChanged} onClose={onClose} />;
  return (
    <Dialog title={first ? "Set a password" : "Change password"} onClose={onClose}>
      <form className="stack" onSubmit={(e) => void submit(e)}>
        {first && (
          <p>
            You sign in with a passkey, which the desktop app and some Android phones can't use. A password also signs you in
            there. Your passkey goes on working.
          </p>
        )}
        {/* So a password manager knows whose password it replaces. */}
        <input type="text" autoComplete="username" value={home.address} readOnly hidden />
        {byPasskey ? (
          <div className="stack">
            <p>You're asked for your passkey next.</p>
            <p className="fine">
              Can't use it?{" "}
              <button
                type="button"
                className="link"
                disabled={busy}
                onClick={() => {
                  setError(null);
                  setRecovery("");
                  setByPasskey(false);
                }}
              >
                Use your recovery key
              </button>
              , or{" "}
              <button type="button" className="link" disabled={busy} onClick={() => setAsking(true)}>
                set a password with this device
              </button>
              , which takes three days.
            </p>
          </div>
        ) : recovery === null ? (
          <div className="stack">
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
            <p className="fine">
              Forgot it?{" "}
              {passkeys && (
                <>
                  <button
                    type="button"
                    className="link"
                    disabled={busy}
                    onClick={() => {
                      setError(null);
                      setByPasskey(true);
                    }}
                  >
                    Use your passkey
                  </button>
                  ,{" "}
                </>
              )}
              <button type="button" className="link" disabled={busy} onClick={() => setAsking(true)}>
                {passkeys ? "set" : "Set"} a new one with this device
              </button>
              , which takes three days, or{" "}
              <button
                type="button"
                className="link"
                disabled={busy}
                onClick={() => {
                  setError(null);
                  setRecovery("");
                }}
              >
                use your recovery key
              </button>
              .
            </p>
          </div>
        ) : (
          <>
            <label>
              <span>Recovery key</span>
              <input value={recovery} onChange={(e) => setRecovery(e.target.value)} autoComplete="off" spellCheck={false} disabled={busy} autoFocus />
              {first && needs.keyHere && <small className="muted">{KEY_HERE}</small>}
            </label>
            <Compared client={client} recovery={recovery} value={compared} disabled={busy} onChange={setCompared} />
          </>
        )}
        {first && !byPasskey && (
          <p className="fine">
            Don't have it?{" "}
            <button type="button" className="link" disabled={busy} onClick={() => setAsking(true)}>
              Set a password with this device
            </button>
            , which takes three days.
          </p>
        )}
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
        <SuggestPassword password={next} names={needs?.names ?? []} disabled={busy} onSuggest={setNext} />
        <p className="fine">
          {others(home) > 0 && "Your other devices stay signed in, and each is told of the change. "}
          {!first && "If someone may have used your old password, change your keys too, under Privacy and security."}
        </p>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action={first ? "Set password" : "Change"}
          busy={busy && (first ? "Setting it…" : "Changing…")}
          disabled={!needs || !(byPasskey || (recovery === null ? current : recovery.trim())) || !next}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}

/// Sets a new password without the old one or the recovery key, by a device
/// that has long been on the account: it counts after three days, so that the
/// other devices can object. This device's lock is asked for, as somebody may
/// have found it open.
function AskPassword({ home, names, onDone, onClose }: { home: HomeScreen; names: string[]; onDone?: () => void; onClose: () => void }) {
  const [next, setNext] = useState("");
  const [lock, setLock] = useState<LockState | null>(null);
  const [pin, setPin] = useState("");
  const [due, setDue] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    client.request<LockState>({ op: "lockState" }).then(setLock, (e: Error) => setError(e.message));
  }, []);
  async function submit(event: FormEvent) {
    event.preventDefault();
    setError(null);
    setBusy(true);
    try {
      const problem = await passwordProblem(next, names);
      if (problem) throw new Error(problem);
      const current = lock?.pin ? { pin } : lock?.passkey ? { prf: await lockPasskeyPrf(lock.passkey.credentialId, lock.passkey.salt) } : undefined;
      const asked = await client.request<{ due: number }>({ op: "askPassword", next, current });
      onDone?.();
      setDue(asked.due);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
    setBusy(false);
  }
  if (due !== null) {
    return (
      <Dialog title="Your new password is on its way" onClose={onClose}>
        <div className="stack">
          <p role="status">It counts from {full(due)} on. Keep this device signed in until then.</p>
          <p>
            {others(home) > 0 && "Your other devices are told now, and any of them can cancel it. "}If it is cancelled and you didn't do that, a device you removed may
            still know your account's keys. Only "Change keys" ends that, with your recovery key.
          </p>
          <FormEnd action="OK" onAction={onClose} />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="Set a new password" onClose={onClose}>
      <form className="stack" onSubmit={(e) => void submit(e)}>
        <p>
          It counts after three days, unless someone signs in with your {home.noPassword ? "passkey" : "old password"} before that.
          {others(home) > 0 && " Your other devices are told and can cancel it, so you can stop someone who has only one of them."}
        </p>
        <p className="fine">This doesn't bring back a lost recovery key.</p>
        {lock?.pin && (
          <label>
            <span>This device's PIN or password</span>
            <input type="password" value={pin} onChange={(e) => setPin(e.target.value)} autoComplete="off" disabled={busy} autoFocus data-autofocus />
          </label>
        )}
        <label>
          <span>New password</span>
          <input
            type="password"
            value={next}
            onChange={(e) => setNext(e.target.value)}
            placeholder="At least 12 characters"
            autoComplete="new-password"
            aria-describedby="asked-password-hint"
            disabled={busy}
          />
          <PasswordHint id="asked-password-hint" password={next} names={names} />
        </label>
        <SuggestPassword password={next} names={names} disabled={busy} onSuggest={setNext} />
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Set it in three days" busy={busy && "Asking…"} disabled={!lock || !next || (lock.pin && !pin)} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// What someone can still do who can't sign in with a password, the easiest
/// first, down to starting again.
export function ForgotPassword({ passkey, onPasskey, onRecovery, onFriends, onBack }: { passkey: boolean; onPasskey: () => void; onRecovery: () => void; onFriends: () => void; onBack: () => void }) {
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
        <strong>Are you still signed in anywhere?</strong> On that phone or computer, open Settings › Privacy and security › Password, and choose "Set a new
        one with this device". It can also sign this one in at once: choose "Use a signed-in device" here.
      </p>
      {passkey && (
        <button type="button" className="wide" onClick={onPasskey}>
          Use your passkey
        </button>
      )}
      <button type="button" className="wide" onClick={onRecovery}>
        Use your recovery key
      </button>
      <button type="button" className="wide" onClick={onFriends}>
        Ask your friends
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
/// password, passkey and devices, and sets a new password. `fixed` where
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
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /// Why the server's word alone says that the account is theirs.
  const [doubt, setDoubt] = useState<string | null>(null);
  const ready = name.trim() && recovery.trim() && password;
  async function signIn(event: FormEvent) {
    event.preventDefault();
    if (!ready) return;
    setBusy(true);
    setError(null);
    try {
      await client.request({ op: "signInRecovery", name, recovery, password, inviteCode, anyway: doubt ?? undefined });
      onDone();
    } catch (e) {
      if (onStopped(e)) return;
      setBusy(false);
      const { message } = e as Error;
      if (e instanceof WorkerError && e.code === "UNCONFIRMED") setDoubt(message);
      else setError(message);
    }
  }
  return (
    <form onSubmit={signIn} className="stack sign-in">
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
      <label>
        <span>New password</span>
        <input
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          placeholder="At least 12 characters"
          autoComplete="new-password"
          aria-describedby="recovered-password-hint"
          disabled={busy}
        />
        <PasswordHint id="recovered-password-hint" password={password} names={[name]} />
      </label>
      <SuggestPassword password={password} names={[name]} disabled={busy} onSuggest={setPassword} />
      {doubt && <Notice kind="warning">{doubt}</Notice>}
      {error && <Notice kind="error">{error}</Notice>}
      <button className="primary" type="submit" disabled={busy || !ready}>
        {busy ? "Signing in…" : doubt ? "Sign in anyway" : "Sign in"}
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
      <Dialog title="Your account is deleted" onClose={done}>
        <div className="stack">
          <p>Your other devices delete what they kept the next time they're online.</p>
          {listing.length > 0 && <p>These weren't left and still list you as a member: {listing.join(", ")}.</p>}
          <FormEnd action="Done" onAction={done} />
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
