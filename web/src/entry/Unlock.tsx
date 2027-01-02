// Opening a locked device, erasing it, and waiting for its key storage.

import { AccountCodeField } from "../AccountCode";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { seedSteps } from "../steps";
import { onceLeft, useOnceLeft } from "../Leaving";
import { APP } from "../shared/name";
import { WorkerError } from "../client";
import { client } from "../session";
import { Centered, Logo } from "../ui/Card";
import { Notice, orSay } from "../ui/Notice";
import { Cancelled, NoPrf, lockPasskeyPrf } from "../passkey";
import { CopyToo, useDamagedCopy } from "../deviceLock";
import { useRun } from "../settingsState";
import { notingFirst } from "../keep";
import { KEEPER, KEYRING_AWAY, likelyStore, upper } from "../shared/keyStore";
import { useKeyStoreSlow } from "../system";
import { NoFinger } from "../fingerError";
import { platform } from "../platform";
import { clearBrowser } from "../notify";
import type { InitReply, Opened, OpenedByAccount } from "../shared/protocol";
import { SignedOut } from "./SignedOut";
import { useInView } from "../ui/useInView";

const finger = platform.finger;

export type LockedInfo = Extract<InitReply, { locked: unknown }>["locked"];

/// From this many wrong tries counted at the home, an unlock offers to
/// set the lock again; at `MAX_TRIES` the home deletes the share.
const WARN_TRIES = 5;
const MAX_TRIES = 10;

/// Erases a device that can't be opened, once its home is seen to have the
/// account: this may be the only device that holds it, after the home was put
/// back to a backup from before it was made.
function EraseDevice({ why, title, onBack }: { why: string; title: string; onBack?: () => void }) {
  const [name, setName] = useState("");
  // The home's account of that name, null for none; undefined: not asked yet.
  const [has, setHas] = useState<string | null | undefined>(undefined);
  /// The home couldn't be asked, as where it is gone for good.
  const [unasked, setUnasked] = useState(false);
  /// They want it gone though the home doesn't have it, or can't say.
  const [forGood, setForGood] = useState(false);
  const asks = useInView(forGood);
  // Where they keep it, the focus goes back to what asked.
  const asked = useRef<HTMLButtonElement>(null);
  const [kept, setKept] = useState(false);
  useEffect(() => {
    if (kept && !forGood) asked.current?.focus();
  }, [kept, forGood]);
  const { busy: runs, error, run } = useRun();
  const gone = () => clearBrowser().then(() => location.reload());
  const [waits, waitForIt] = useOnceLeft(gone);
  const busy = runs || waits;
  const erase = () => notingFirst(() => client.request({ op: "eraseDevice" })).then(gone, onceLeft(waitForIt));
  const back = onBack && (
    <button type="button" onClick={onBack} disabled={busy}>
      Back
    </button>
  );
  const allTheSame = (what: string) =>
    forGood ? (
      <>
        <p className="muted" ref={asks} tabIndex={-1}>
          {what} If no other device has it, it is gone for good: your name, friends, communities and messages can't be brought back by anyone.
        </p>
        <button type="button" className="danger" disabled={busy} onClick={() => void run(erase)}>
          {busy ? "Erasing…" : "Erase it for good"}
        </button>
        <button type="button" className="link" disabled={busy} onClick={() => (setKept(true), setForGood(false))}>
          Keep it
        </button>
      </>
    ) : (
      <button type="button" className="link" ref={asked} disabled={busy} onClick={() => setForGood(true)}>
        Erase it all the same…
      </button>
    );
  return (
    <SignedOut>
      <Logo />
      <h1>{title}</h1>
      <p className="muted">{why}</p>
      {has === undefined ? (
        <form
          className="stack sign-in"
          onSubmit={(e) => {
            e.preventDefault();
            if (!name.trim()) return;
            setForGood(false);
            void run(() =>
              client.request<string | null>({ op: "hasAccount", name }).then(
                (is) => (setUnasked(false), setHas(is)),
                (error: unknown) => {
                  setUnasked(true);
                  throw error;
                },
              ),
            );
          }}
        >
          <p className="muted">
            Don't clear this browser's data yet: your account may be only on this device. First see whether your server
            has it.
          </p>
          <label>
            <span>Your name here</span>
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoComplete="username"
              autoCapitalize="none"
              spellCheck={false}
              disabled={busy}
            />
          </label>
          <div className="row">
            {back}
            <button type="submit" className="primary" disabled={busy || !name.trim()}>
              {busy ? "Looking…" : "Look for my account"}
            </button>
          </div>
          {unasked &&
            allTheSame(
              "Whether your server has your account couldn't be checked. If that server is gone, or you are sure that you don't need this account any more, you can erase it.",
            )}
        </form>
      ) : has ? (
        <>
          <p className="muted">
            Your server has an account named {has}. Before you erase anything, sign in to it in another browser
            or on another device, to be sure it's yours. Then erasing this one loses only messages kept nowhere else and
            a recovery key you haven't saved.
          </p>
          <div className="row">
            {back}
            <button
              type="button"
              className="danger"
              disabled={busy}
              onClick={() => void run(erase)}
            >
              {busy ? "Erasing…" : "Erase and sign in again"}
            </button>
          </div>
        </>
      ) : (
        <>
          <Notice kind="error">
            Your server has no account named {name.trim()}. Don't clear this browser's data: it may hold the only copy of
            your account.
          </Notice>
          <p className="muted">
            If your server was just put back to a backup, ask its owner to take that back. Then this device can be opened
            as before.
          </p>
          <div className="row">
            {back}
            <button type="button" disabled={busy} onClick={() => (setForGood(false), setHas(undefined))}>
              Try another name
            </button>
          </div>
          {allTheSame("If your server was set up anew, or you are sure that you don't need this account any more, you can erase it.")}
        </>
      )}
      {error && <Notice kind="error">{error}</Notice>}
    </SignedOut>
  );
}

/// The account form of the unlock screen: the account's password opens this
/// device too, by what its vault keeps for it.
function OpenByAccount(props: { main: boolean; onOpen: (opened: OpenedByAccount) => void; onGone: (why: string) => void }) {
  const { main, onOpen, onGone } = props;
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const { busy, error, run } = useRun();
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        void run(() =>
          client.request<OpenedByAccount>({ op: "unlockByAccount", name: name.trim(), password, code }).then(onOpen, (err: unknown) => {
            if (err instanceof WorkerError && err.code === "GONE") onGone(err.message);
            else throw err;
          }),
        );
      }}
    >
      <label>
        <span>Your name here</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={`you@${location.hostname}`}
          autoComplete="username"
          autoCapitalize="none"
          spellCheck={false}
          autoFocus={!main}
          disabled={busy}
        />
      </label>
      <label>
        <span>Account password</span>
        <input
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          autoComplete="current-password"
          disabled={busy}
        />
      </label>
      <AccountCodeField value={code} onChange={setCode} disabled={busy} />
      {error && <Notice kind="error">{error}</Notice>}
      <button className="primary" type="submit" disabled={busy || !name.trim() || !password || !code.trim()}>
        {busy ? "Opening…" : "Open"}
      </button>
    </form>
  );
}

/// After the account's password opened a device that asks for a PIN or a
/// password of its own each time: a new one, as that one was forgotten or
/// can't be used any more.
function NewPin({ tries, total, onDone }: { tries: number; total: number; onDone: () => void }) {
  const [pin, setPin] = useState("");
  const [again, setAgain] = useState("");
  const damaged = useDamagedCopy();
  const [goes, setGoes] = useState(false);
  const { busy, error, run } = useRun();
  return (
    <Centered>
      <Logo />
      <h1>Set a new PIN or password?</h1>
      <p className="muted">
        This device asks for one each time the app opens. A PIN needs at least 6 digits, a password at least 12
        characters. It isn't your account password, and your server never sees it.
      </p>
      {(tries > 0 || total >= WARN_TRIES) && <Notice kind="error">{wrongTries(tries, total, "set a new one")}</Notice>}
      <form
        className="stack sign-in"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => {
            if (pin !== again) throw new Error("The two don't match.");
            await client.request({ op: "systemSet", current: { byAccount: true }, pin: { pin }, asks: true });
            if (goes) await damaged.remove();
            onDone();
          });
        }}
      >
        <label>
          <span>New PIN or password</span>
          <input type="password" value={pin} onChange={(e) => setPin(e.target.value)} autoComplete="new-password" autoFocus disabled={busy} />
        </label>
        <label>
          <span>Again</span>
          <input type="password" value={again} onChange={(e) => setAgain(e.target.value)} autoComplete="new-password" disabled={busy} />
        </label>
        {damaged.copy && <CopyToo copy={damaged.copy} goes={goes} busy={busy} onGoes={setGoes} />}
        {error && <Notice kind="error">{error}</Notice>}
        <div className="row">
          <button type="button" disabled={busy} onClick={() => void run(() => client.request({ op: "unlockedAsIs" }).then(onDone))}>
            Not now
          </button>
          <button type="submit" className="primary" disabled={busy || !pin || !again}>
            {busy ? "Saving…" : "Set"}
          </button>
        </div>
      </form>
    </Centered>
  );
}

/// Of `tries` wrong tries since the last opening and `total` in all, as the
/// home counted them: what they may mean, and that to `reset` starts the
/// count again.
function wrongTries(tries: number, total: number, reset: string): string {
  const since =
    tries > 0
      ? `${tries} wrong ${tries === 1 ? "try was" : "tries were"} made on this device's lock since it was last opened. If they weren't yours, someone may have a copy of this device: remove it from your account on another device. `
      : "";
  const near =
    total >= WARN_TRIES
      ? `Your home server has counted ${total} wrong tries in all; at ${MAX_TRIES}, this device's data can't be opened. If they were yours, ${reset} to start the count again.`
      : "";
  return since + near;
}

/// Shown while the start puts back the messages of a repair that was cut
/// short, which takes minutes for many on a slow device.
export function PuttingBack() {
  const { subscribe, part } = client.whilePuttingBack;
  const done = useSyncExternalStore(subscribe, part);
  if (done === null) return null;
  if (done === "checking") return <p className="muted">{APP} checks what is stored on this device before it opens it. That can take a while.</p>;
  return <p className="muted">Putting your messages back after the repair: {Math.floor(done * 100)}%. Keep the app open.</p>;
}

/// Shown while the system's key store takes its time. The ways that don't
/// need it are a press away, and it is waited for all the same.
export function KeyStoreSlow() {
  const kind = likelyStore();
  return (
    <>
      <p className="muted" role="status">
        Waiting for {kind ? KEEPER[kind] : "this device's key storage"}. If you're asked for a password, enter it there.
      </p>
      <button type="button" className="link" onClick={() => orSay(client.request({ op: "unlockOther" }))}>
        Open another way
      </button>
    </>
  );
}

/// What the person is told where the system's key store gave nothing.
function storeFailure({ kind: told, error }: NonNullable<LockedInfo["store"]>): { title: string; about: string } {
  const kind = told ?? likelyStore();
  const keeper = upper(kind ? KEEPER[kind] : "this device's key storage");
  if (error === "lost") {
    const why =
      kind === "windows"
        ? "This happens after a Windows password reset, or when the app's files were moved from another computer."
        : kind === "android"
          ? "This happens when the phone's own key storage was reset or failed."
          : "This happens when the keyring was reset, or the app's files were moved from another computer. If you switched to another desktop, such as from GNOME to KDE, switching back may open it.";
    return { title: `${keeper} can't open this device's data`, about: `${why} Your messages are still here.` };
  }
  if (error === "none" && kind === "keyring") {
    return {
      title: "Your keyring isn't available",
      about: `${KEYRING_AWAY} Your messages are still here.`,
    };
  }
  const about = error === "none" ? "Quit the app and open it again." : "It may the next time you try.";
  return { title: `${keeper} didn't open this device's data`, about: `${about} Your messages are still here.` };
}

/// The screen a locked device opens on: its PIN or password opens it, or its
/// account's password where that can; what is left is erasing it.
export function Unlock({
  locked: before,
  onOpen,
  onUnread,
}: {
  locked: LockedInfo;
  onOpen: (account: boolean) => void;
  /// It is unlocked, and the account in it can't be read.
  onUnread: (error: WorkerError) => void;
}) {
  const [locked, setLocked] = useState(before);
  const [pin, setPin] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [trying, setTrying] = useState(false);
  const slow = useKeyStoreSlow();
  const [forgot, setForgot] = useState(false);
  // The home deleted this device's share: nothing here opens again.
  const [gone, setGone] = useState<string | null>(null);
  // Opened after wrong tries the home counted: said before going on,
  // with the proof that opened it to set the lock again.
  const [warned, setWarned] = useState<{
    account: boolean;
    tries: number;
    total: number;
    proof: { pin: string } | { prf: string } | { finger: string };
  } | null>(null);
  const damaged = useDamagedCopy();
  const [goes, setGoes] = useState(false);
  const passkey = locked.passkey;
  // With a passkey, the PIN is the fallback, shown on request.
  const [withPin, setWithPin] = useState(!passkey);
  const digits = locked.pin?.digits ?? false;
  const noun = locked.pin ? (digits ? "PIN" : locked.kept ? "device password" : "password") : "passkey";
  const { store, back } = locked;
  // A PIN opens nothing without the system's key store.
  const pinOpens = !!locked.pin && !(store && digits);
  // The account's password comes first where nothing was to be asked for.
  const [byAccount, setByAccount] = useState(!!locked.account && (!!store || !locked.pin));
  // Opened by the account, on a device that asks for something each time.
  const [askNew, setAskNew] = useState<OpenedByAccount | null>(null);
  const tryStore = () => {
    setBusy(true);
    setTrying(true);
    setError(null);
    client
      .request<InitReply>({ op: "unlockAgain" })
      .then((r) => {
        if ("locked" in r) setLocked(r.locked);
        else {
          if (r.kept) seedSteps(r.kept);
          onOpen(r.account);
        }
      })
      .catch((err: Error) => (err instanceof WorkerError && err.code === "UNREAD" ? onUnread(err) : setError(err.message)))
      .finally(() => {
        setBusy(false);
        setTrying(false);
      });
  };
  // Until the phone says that it never opens again: then it goes from the
  // lock too, with the PIN that opens it.
  const [sealed, setSealed] = useState(finger && locked.finger?.sealed);
  // While Android asks for the finger the PIN can be typed too; whichever comes first opens it.
  const [fingering, setFingering] = useState(false);
  const typed = useRef(false);
  const open = (request: { op: "unlock"; pin: string } | { op: "unlock"; prf: string } | { op: "unlock"; finger: string }) =>
    client
      .request<Opened & { wrongTries: number; totalTries: number }>(request)
      .then(async (r) => {
        if (r.kept) seedSteps(r.kept);
        if (finger && locked.finger && !sealed && "pin" in request) {
          await client.request({ op: "lockFinger", current: request, finger: null }).catch((e: unknown) => console.warn("moose: a finger stays in the lock:", e));
        }
        if (r.wrongTries === 0 && r.totalTries < WARN_TRIES) return onOpen(r.account);
        setBusy(false);
        setWarned({
          account: r.account,
          tries: r.wrongTries,
          total: r.totalTries,
          proof: "pin" in request ? { pin: request.pin } : "finger" in request ? { finger: request.finger } : { prf: request.prf },
        });
      })
      .catch((err: Error) => {
        if (err instanceof WorkerError && err.code === "UNREAD") return onUnread(err);
        if (err instanceof WorkerError && err.code === "GONE") setGone(err.message);
        else setError(err.message);
        typed.current = false;
        setPin("");
        setBusy(false);
      });
  const unlock = (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    typed.current = true;
    void open({ op: "unlock", pin });
  };
  const unlockWithPasskey = () => {
    if (!passkey) return;
    setBusy(true);
    setError(null);
    lockPasskeyPrf(passkey.credentialId, passkey.salt).then(
      (prf) => open({ op: "unlock", prf }),
      (err: Error) => {
        setError(
          err instanceof Cancelled
            ? "The passkey wasn't used. Try again."
            : err instanceof NoPrf
              ? `This passkey gave no answer this browser can use. Try again, or ${locked.pin ? "use your PIN" : "erase this device"}.`
              : err.message,
        );
        setBusy(false);
      },
    );
  };
  const unlockWithFinger = () => {
    if (!finger || !sealed) return;
    setFingering(true);
    setError(null);
    finger.open(sealed).then(
      (opened) => {
        setFingering(false);
        if (typed.current) return;
        setBusy(true);
        void open({ op: "unlock", finger: opened });
      },
      (err: Error) => {
        setFingering(false);
        // Dismissed, the PIN below is what is left.
        if (!(err instanceof NoFinger && err.cancelled)) setError(err.message);
        if (err instanceof NoFinger && err.changed) setSealed(null);
      },
    );
  };
  // Asked for by itself, once, as soon as the person sees this.
  const fingerAsked = useRef(false);
  useEffect(() => {
    if (!sealed) return;
    const look = () => {
      if (fingerAsked.current || document.visibilityState !== "visible") return;
      fingerAsked.current = true;
      unlockWithFinger();
    };
    look();
    document.addEventListener("visibilitychange", look);
    return () => document.removeEventListener("visibilitychange", look);
  }, []);
  if (warned) {
    const near = warned.total >= WARN_TRIES;
    const reset = () => {
      setBusy(true);
      setError(null);
      client
        .request(
          locked.kept && !("prf" in warned.proof)
            ? { op: "systemSet", current: warned.proof, pin: "keep", asks: true }
            : {
                op: "lockSet",
                current: warned.proof,
                pin: locked.pin ? "keep" : null,
                passkey: locked.passkey ? "keep" : null,
              },
        )
        .then(() => (goes ? damaged.remove() : undefined))
        .then(() => onOpen(warned.account))
        .catch((err: Error) => {
          setError(err.message);
          setBusy(false);
        });
    };
    return (
      <Centered>
        <Logo />
        <h1>Wrong tries on this device</h1>
        <p role="alert">
          {wrongTries(warned.tries, warned.total, "set the lock again")}
        </p>
        {near && damaged.copy && <CopyToo copy={damaged.copy} goes={goes} busy={busy} onGoes={setGoes} />}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <div className="row">
          <button type="button" className={near ? undefined : "primary"} onClick={() => onOpen(warned.account)} disabled={busy}>
            Continue
          </button>
          {near && (
            <button type="button" className="primary" onClick={reset} disabled={busy}>
              {busy ? "Setting…" : "Set the lock again"}
            </button>
          )}
        </div>
      </Centered>
    );
  }
  if (askNew) return <NewPin tries={askNew.wrongTries} total={askNew.totalTries} onDone={() => onOpen(askNew.account)} />;
  if (forgot || gone) {
    const without = locked.account ? `your account password and account code${pinOpens ? ` or your ${noun}` : ""}` : `your ${noun}`;
    return (
      <EraseDevice
        why={gone ?? `Without ${without}, nothing kept on this device can be opened.`}
        title={gone ? "This device's data can't be opened" : "Erase this device?"}
        onBack={gone ? undefined : () => setForgot(false)}
      />
    );
  }
  return (
    <SignedOut>
      <Logo />
      <h1>{store ? storeFailure(store).title : "This device is locked"}</h1>
      {store && <p className="muted">{storeFailure(store).about}</p>}
      {locked.remote && (
        <p className="muted">Remote wipe is on: unlocking asks your home server, {locked.remote}.</p>
      )}
      {back && (
        <p className="muted">
          What {APP} stored on this device was damaged, so it went back to how it was before that. If you changed how this device unlocks shortly
          before, use what opened it until then, and set it again once this device is open.
        </p>
      )}
      <div className="stack sign-in">
        {sealed && (
          <button type="button" className="primary" onClick={unlockWithFinger} disabled={busy || fingering}>
            Unlock with your finger or face
          </button>
        )}
        {passkey && (
          <button type="button" className="primary" onClick={unlockWithPasskey} disabled={busy}>
            {busy && !withPin ? "Unlocking…" : "Unlock with your passkey"}
          </button>
        )}
        {byAccount && (
          <OpenByAccount
            main={!!store}
            onOpen={(r) => {
              if (r.kept) seedSteps(r.kept);
              if (r.ask) setAskNew(r);
              else onOpen(r.account);
            }}
            onGone={setGone}
          />
        )}
        {store && locked.account && (
          <p className="muted">
            Forgot your account password, or have no account code? Go to {location.host} in a browser and set a new password with your
            recovery key. Then open this device with it and the new account code, which Settings there shows.
          </p>
        )}
        {pinOpens && withPin && !byAccount && (
          <form onSubmit={unlock} className="stack">
            <label>
              <span>Your {noun}</span>
              <input
                type="password"
                inputMode={digits ? "numeric" : undefined}
                value={pin}
                onChange={(e) => setPin(e.target.value)}
                autoComplete="off"
                autoFocus={!sealed}
                disabled={busy}
              />
            </label>
            <button className={sealed ? undefined : "primary"} type="submit" disabled={busy || !pin}>
              {busy ? "Unlocking…" : "Unlock"}
            </button>
          </form>
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        {pinOpens && (byAccount || !withPin) && (
          <button
            type="button"
            className="link"
            onClick={() => {
              setByAccount(false);
              setWithPin(true);
            }}
            disabled={busy}
          >
            Use your {noun} instead
          </button>
        )}
        {locked.account && !byAccount && (
          <button type="button" className="link" onClick={() => setByAccount(true)} disabled={busy}>
            Use your account password instead
          </button>
        )}
        {store && (
          <button type="button" className="link" onClick={tryStore} disabled={busy}>
            {busy ? "Trying…" : `Try ${store.kind ? KEEPER[store.kind] : "again"}${store.kind ? " again" : ""}`}
          </button>
        )}
        {trying && slow && <KeyStoreSlow />}
        <PuttingBack />
        {(byAccount || !locked.account) && (
          <button type="button" className="link" onClick={() => setForgot(true)} disabled={busy}>
            {locked.account || store ? "Erase this device…" : locked.pin ? `Forgot your ${noun}?` : "Lost your passkey?"}
          </button>
        )}
      </div>
    </SignedOut>
  );
}
