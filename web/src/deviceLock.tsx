// Locking this device: a PIN or password, a passkey, or the system's key
// store; the copy of what was stored here that a lock doesn't protect; and
// asking the browser to keep what it stores.

import { useCallback, useEffect, useState, type FormEvent } from "react";
import { APP } from "./shared/name";
import { dayOf } from "./shared/dates";
import { askToKeep, atRisk, canAsk, firefox, forgetsUnvisited } from "./keep";
import { freeUp, KEEPER, KEY_STORAGE, KEYRING_AWAY, likelyStore, upper, type KeyStoreKind } from "./shared/keyStore";
import { Cancelled, lockPasskeyPrf, lockSalt, makeLockPasskey, passkeysLikely } from "./passkey";
import { FingerprintLock } from "./phoneSettings";
import type { KeyStoreState, LockState, Request, SystemState } from "./shared/protocol";
import { client } from "./session";
import { damagedCopy, deleteCopy, type DamagedCopy } from "./system";
import { platform } from "./platform";
import { useStrict } from "./Stricter";
import { ask } from "./ui/ask";
import { Setting } from "./ui/Setting";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";
import { LOCK_CHANGED, useRun } from "./settingsState";

/// The two fields of a new PIN or password.
function NewPinFields(props: { name: string; pin: string; again: string; busy: boolean; onPin: (pin: string) => void; onAgain: (again: string) => void }) {
  const { name, pin, again, busy, onPin, onAgain } = props;
  return (
    <>
      <label>
        <span>{name}</span>
        <input type="password" value={pin} onChange={(e) => onPin(e.target.value)} autoComplete="new-password" disabled={busy} />
      </label>
      <label>
        <span>Again</span>
        <input type="password" value={again} onChange={(e) => onAgain(e.target.value)} autoComplete="new-password" disabled={busy} />
      </label>
    </>
  );
}

/// When a device that asks for something each time asks again.
function LockAgain({ idle, onIdle }: { idle: number | null; onIdle: (idle: number | null) => void }) {
  const away = useStrict("lockAway");
  return (
    <label>
      <span>Lock again after</span>
      <select disabled={away} value={away ? "5" : idle === null ? "close" : String(idle)} onChange={(e) => onIdle(e.target.value === "close" ? null : Number(e.target.value))}>
        <option value="5">5 minutes without use</option>
        <option value="15">15 minutes without use</option>
        <option value="60">1 hour without use</option>
        <option value="close">Only when the app closes</option>
      </select>
      <small className="muted">
        While locked, the app connects to nothing: calls don't ring and messages wait until you unlock. Never during a
        call.
        {away && " “Lock Moose when I'm away from it” sets this."}
      </small>
    </label>
  );
}

const REMOTE_ABOUT = "Once a device you've had as long as this one, or longer, removes it from your account, it can't be unlocked.";
const REMOTE_ON =
  "If you lose this device, remove it on another one that you've had at least as long. It then can't be unlocked any more, and neither can a copy of its files. The same goes after 10 wrong tries. But this device can't be unlocked while your home server is down.";
const REMOTE_OFF =
  "This device then unlocks without asking your home server. A copy of its files can be guessed at without limit, at the cost of the PIN's slow check.";

/// Saves an idle time and has the idle lock read it.
const saveIdle = (idle: number | null) =>
  client.request({ op: "lockIdle", idle }).then(() => void dispatchEvent(new Event(LOCK_CHANGED)));

// What someone who copies the app's files can do: said only as far as it holds.
const COPY_OPENS_ALL = "a copy of the app's files opens everything.";
const COPY_OPENS_NOTHING = {
  // What stays for a while is said once it's done.
  then: "A copy of the app's files then can't be opened without it.",
  now: "A copy of the app's files can't be opened without it.",
};

/// How soon the app is asked again whether there is a copy, where it couldn't
/// tell.
const COPY_AGAIN_MS = 3_000;

/// The copy the app keeps of what was stored here, which no lock set since
/// protects; null where there is none, or none is known of. `none`: there is
/// none for certain, so that only then a lock is said to protect everything.
export function useDamagedCopy() {
  const [is, setIs] = useState<Awaited<ReturnType<typeof damagedCopy>>>("unknown");
  const look = useCallback(() => damagedCopy().then(setIs), []);
  useEffect(() => void look(), [look]);
  useEffect(() => {
    if (is !== "unknown") return;
    const again = setInterval(() => void look(), COPY_AGAIN_MS);
    return () => clearInterval(again);
  }, [is, look]);
  const copy = is === "unknown" ? null : is;
  const none = is === null;
  const remove = async () => {
    const gone = await deleteCopy();
    await look();
    say(gone ? "The copy is deleted." : `The copy couldn't be deleted yet. ${APP} tries again each time it starts.`);
  };
  /// Asks first.
  const offer = async () => {
    const yes = await ask({
      title: "Delete the copy?",
      about: "Messages that were only on this device may be in it. Nobody can bring them back then.",
      act: "Delete",
      keep: "Keep it",
    });
    if (yes) await remove();
  };
  return { copy, none, remove, offer };
}
type Damaged = ReturnType<typeof useDamagedCopy>;

/// Of which there is a copy, and why.
function madeAfter({ made, healthy, going }: DamagedCopy): string {
  const is = made ? `${APP} made a copy of what was stored here after ${healthy ? "this device was full" : "a damage"}, on ${dayOf(made / 1000)}.` : "";
  const left = going ? `${made ? "Another" : `A copy ${APP} made of what was stored here`} was to be deleted and is still there. ${APP} tries again each time it starts.` : "";
  return [is, left].filter(Boolean).join(" ");
}

/// In a form that changes how this device opens: that the copy isn't changed
/// with it, and whether it is to go once that is stored.
export function CopyToo({ copy, goes, busy, onGoes }: { copy: DamagedCopy; goes: boolean; busy: boolean; onGoes: (goes: boolean) => void }) {
  return (
    <>
      <p className="muted">{madeAfter(copy)} What you set here doesn't protect that copy: it opens as this device did then.</p>
      <label className="toggle">
        <input type="checkbox" checked={goes} disabled={busy} onChange={(e) => onGoes(e.target.checked)} />
        <span>
          <strong>Delete that copy too</strong>
          <small className="muted">Once this is saved. Messages that were only on this device may be in it, and nobody can bring them back then.</small>
        </span>
      </label>
    </>
  );
}

/// The same outside of it.
function CopyHere({ damaged: { copy, offer } }: { damaged: Damaged }) {
  if (!copy) return null;
  return (
    <Setting
      name="Copy of what was stored here"
      about={`${madeAfter(copy)} It opens as this device did then: a lock set or changed since doesn't protect it.${
        copy.made ? ` It is deleted ${copy.until ? `after ${dayOf(copy.until / 1000)}` : "once your account has been open here for 30 days"}.` : ""
      }`}
    >
      <button type="button" aria-label="Delete the copy of what was stored here…" onClick={() => void offer()}>
        Delete…
      </button>
    </Setting>
  );
}

/// What is true of any lock at first, for who wants to know.
function Traces() {
  return (
    <details>
      <summary>Right after you set it</summary>
      <p className="muted">
        Traces of the old key can stay in this device's files for a while. Until they're gone, someone who copies the
        files may still open them.
      </p>
    </details>
  );
}

/// What is said while part of what is stored here waits for room.
function Unfinished({ short }: { short: number | null }) {
  return (
    <Notice kind="warning" still>
      Part of what's stored here still opens from a copy of the app's files.{" "}
      {short === null
        ? "Free up some space on this device, then open the app again."
        : short > 0
          ? `${freeUp(short)} on this device, then quit the app and open it again.`
          : "Quit the app and open it again to finish protecting it."}
    </Notice>
  );
}

/// How a device opens whose key the system's key store keeps: with nothing
/// asked, or its own PIN or password each time; and the ways left where the
/// store is lost.
function KeptDevice({ state, kind: told, damaged, onChanged }: { state: LockState; kind: KeyStoreKind | null; damaged: Damaged; onChanged: () => Promise<void> }) {
  const [mode, setMode] = useState<"set" | "ask" | "unask" | "remote" | "stop" | null>(null);
  const [current, setCurrent] = useState("");
  const [pin, setPin] = useState("");
  const [again, setAgain] = useState("");
  const [goes, setGoes] = useState(false);
  const { busy, error, run } = useRun();
  const kind = told ?? likelyStore();
  const keeper = kind ? KEEPER[kind] : "your system";
  const storage = kind ? KEY_STORAGE[kind] : "your system's key storage";
  const own = state.digits ? "PIN" : "device password";
  const close = () => {
    setMode(null);
    setCurrent("");
    setPin("");
    setAgain("");
    setGoes(false);
  };
  /// `then`: once it is stored.
  const send = (request: Request, then?: () => unknown) =>
    run(async () => {
      await client.request(request);
      if (goes) await damaged.remove();
      await onChanged();
      close();
      void then?.();
    });
  const news = mode === "set" || mode === "ask";
  const protects = news || (mode === "remote" && !state.remote);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const proof = state.asks ? { current: { pin: current } } : {};
    if (mode === "stop") return void send({ op: "systemStop", ...proof });
    if (news && pin !== again) return void run(() => Promise.reject(new Error("The two don't match.")));
    void send({
      op: "systemSet",
      ...proof,
      // A PIN opens nothing where it isn't asked for each time.
      pin: news ? { pin } : mode === "unask" && state.digits ? null : "keep",
      asks: mode === "ask" || (state.asks && mode !== "unask"),
      ...(mode === "remote" ? { remote: !state.remote } : {}),
    });
  };
  const either = mode === "ask" || state.asks;
  const field = either ? "PIN or device password" : "device password";
  const form = mode && (
    <form onSubmit={submit} className="stack">
      <p className="muted">
        {news
          ? `${either ? "Use a PIN of at least 6 digits, or a password of at least 12 characters." : "Use at least 12 characters."} It isn't your account password, and your server never sees it.`
          : mode === "unask"
            ? `${upper(keeper)} then opens this device with nothing asked.${state.digits ? " Your PIN goes." : ""}`
            : mode === "remote"
              ? state.remote
                ? REMOTE_OFF
                : REMOTE_ON
              : state.asks
                ? `Your ${own} is then all that opens this device.`
                : `The key then lies beside your data again, so ${COPY_OPENS_ALL}${state.pin ? " Your device password goes." : ""}`}
      </p>
      {state.asks && (
        <label>
          <span>Current {own}</span>
          <input type="password" value={current} onChange={(e) => setCurrent(e.target.value)} autoComplete="off" disabled={busy} autoFocus data-autofocus />
        </label>
      )}
      {news && (
        <NewPinFields name={state.pin ? `New ${field}` : upper(field)} {...{ pin, again, busy }} onPin={setPin} onAgain={setAgain} />
      )}
      {protects && damaged.copy && <CopyToo copy={damaged.copy} goes={goes} busy={busy} onGoes={setGoes} />}
      {error && <Notice kind="error">{error}</Notice>}
      <FormEnd
        action={
          news
            ? mode === "ask"
              ? "Set"
              : state.pin
                ? "Change"
                : "Set password"
            : mode === "unask"
              ? "Stop asking"
              : mode === "remote"
                ? state.remote
                  ? "Turn off remote wipe"
                  : "Turn on remote wipe"
                : "Stop using it"
        }
        busy={busy && "Saving…"}
        danger={mode === "stop" || (mode === "remote" && state.remote)}
        disabled={(state.asks && !current) || (news && (!pin || !again))}
        onCancel={close}
      />
    </form>
  );
  if (form) return form;
  // A password asked for each time opens what is here without the store.
  const alone = state.asks && !state.digits;
  return (
    <>
      {state.short !== undefined && <Unfinished short={state.short} />}
      <p className="muted">
        {alone
          ? "What's stored here opens only with your device password"
          : state.asks
            ? `What's stored here opens only with your PIN, and only while ${keeper} has its part of the key`
            : `${upper(keeper)} keeps the key to what's stored here`}
        {alone && state.account ? " or your account password with its account code" : ""}.{state.short === undefined && damaged.none && ` ${COPY_OPENS_NOTHING.now}`}
      </p>
      {state.short === undefined && <Traces />}
      <CopyHere damaged={damaged} />
      <Setting
        name={state.asks ? `If you forget your ${own}` : `If ${keeper} can't open it`}
        about={
          state.account
            ? "Your account password and account code can open this device, while your server is reachable."
            : `Signing in to your account can't open this device.${state.pin ? "" : " Set a device password."}`
        }
      />
      <Setting
        name={state.digits ? "PIN" : "Device password"}
        about={
          state.asks
            ? "Opens the app."
            : `${state.pin ? "Opens" : "Another way in: opens"} this device even if ${keeper} and your server both can't.`
        }
      >
        <button type="button" aria-label={state.pin ? `Change ${state.digits ? "PIN" : "device password"}…` : "Set a device password…"} onClick={() => setMode("set")}>
          {state.pin ? "Change…" : "Set…"}
        </button>
      </Setting>
      <label className="toggle">
        <input
          type="checkbox"
          checked={state.asks}
          disabled={busy}
          onChange={() => {
            if (state.asks) setMode("unask");
            else if (state.pin) void send({ op: "systemSet", pin: "keep", asks: true }, () => damaged.copy && damaged.offer());
            else setMode("ask");
          }}
        />
        <span>
          <strong>Ask each time the app opens</strong>
          <small className="muted">For a password or a PIN, before anything here can be read.</small>
        </span>
      </label>
      <FingerprintLock client={client} state={state} onChanged={onChanged} />
      {state.asks && <LockAgain idle={state.idle} onIdle={(idle) => void run(() => saveIdle(idle).then(onChanged))} />}
      {state.asks && (state.remote || state.remoteOffered) && (
        <Setting name="Remote wipe" about={REMOTE_ABOUT}>
          <button type="button" aria-label={state.remote ? "Turn off remote wipe…" : "Turn on remote wipe…"} onClick={() => setMode("remote")}>
            {state.remote ? "Turn off…" : "Turn on…"}
          </button>
        </Setting>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <Setting
        name={`Stop using ${storage}`}
        about={state.asks ? `Your ${own} then opens this device alone.` : `Then ${COPY_OPENS_ALL}`}
      >
        <button type="button" aria-label={`Stop using it… (${storage})`} onClick={() => setMode("stop")}>
          Stop using it…
        </button>
      </Setting>
    </>
  );
}

/// Why the system's key store doesn't keep this device's key yet, and what
/// the person can do about it.
function KeyStoreOffer({ system, locked, copied, onChanged }: { system: SystemState; locked: boolean; copied: boolean; onChanged: () => Promise<void> }) {
  const [asking, setAsking] = useState(false);
  const [typed, setTyped] = useState("");
  const { busy, error, run } = useRun();
  const { state } = system;
  const kind = system.kind ?? likelyStore();
  const keeper = kind ? KEEPER[kind] : "your system";
  const storage = kind ? KEY_STORAGE[kind] : "your system's key storage";
  const own = state === "own";
  if (asking) {
    return (
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => {
            await client.request(own ? { op: "systemUse", current: { pin: typed } } : { op: "systemUse", password: typed });
            await onChanged();
            setAsking(false);
          });
        }}
      >
        <p className="muted">
          {own ? "Your device password is" : "Your account password and account code are"} the way back in if {keeper} can't open this device one
          day.{own ? "" : " Write the code down: Account code, under Privacy and security, shows it."}
        </p>
        <label>
          <span>{own ? "Device password" : "Account password"}</span>
          <input type="password" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete={own ? "off" : "current-password"} disabled={busy} autoFocus data-autofocus />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action={`Use ${storage}`} busy={busy && "Checking…"} disabled={!typed} onCancel={() => setAsking(false)} />
      </form>
    );
  }
  const then = copied ? "" : ` ${COPY_OPENS_NOTHING.then}`;
  const about: Record<Exclude<KeyStoreState, "used">, string> = {
    waits: `${upper(storage)} starts after you quit the app and open it again.`,
    none:
      kind === "keyring"
        ? `${KEYRING_AWAY}${locked ? "" : ` Until then ${COPY_OPENS_ALL}`}`
        : `This system has no key storage the app can use${locked ? "." : `, so ${COPY_OPENS_ALL} Set a password and have it asked each time.`}`,
    failed: `${upper(storage)} didn't start this time. The app tries again after you quit it and open it again.`,
    moved: "Your account moved to another server. What's stored here is what it left behind.",
    passkey: `Your passkey locks this device, so ${storage} isn't used.`,
    room:
      system.short == null
        ? `${upper(storage)} can't start yet: the app couldn't tell how much room this device has left. Update the app, or quit it and open it again.`
        : `${freeUp(system.short)} on this device to use ${storage}, then quit the app and open it again.`,
    signedOut: "Sign in to finish protecting what's stored here.",
    password: `Enter your account password once, and ${keeper} keeps the key to what's stored here.${then}`,
    own: `Enter your device password once, and ${keeper} keeps the key to what's stored here.${then}`,
    noPassword: `Set a device password to use ${storage}. Your account has no password that could open this device otherwise.`,
  };
  if (state === "used") return null;
  if (state !== "password" && state !== "own") return <p className="muted">{about[state]}</p>;
  return (
    <Setting name={upper(storage)} about={about[state]}>
      <button type="button" aria-label={`Use it… (${storage})`} onClick={() => setAsking(true)}>
        Use it…
      </button>
    </Setting>
  );
}

/// Where the browser didn't say that it keeps what the app stores: what can
/// happen, what helps, and asking it again.
export function KeptByBrowser() {
  const [kept, setKept] = useState(true);
  const [refused, setRefused] = useState(false);
  useEffect(() => void atRisk().then((risk) => setKept(!risk)), []);
  if (kept) return null;
  const again = async () => {
    const now = await askToKeep(true);
    setKept(now);
    setRefused(!now);
    if (now) say(`Your browser keeps what ${APP} stores now.`);
  };
  return (
    <>
      <h4 className="dialog-section">This device's data</h4>
      <p className="muted">
        {forgetsUnvisited
          ? `This browser deletes everything ${APP} stored here, your messages too, after 7 days without a visit. To keep it, add ${APP} to your Home Screen or Dock from the Share menu, and sign in there.`
          : `When this device's disk is nearly full, your browser may delete everything ${APP} stored here, your messages too. Keep more than 2 GB free, and link another device or use the desktop app.`}
      </p>
      {canAsk && !forgetsUnvisited && (
        <Setting
          name="Keep it on this device"
          about={
            firefox
              ? "Choose Allow when Firefox asks. If you blocked it, change it in the site's permissions."
              : refused
              ? `Your browser didn't agree. It may once ${APP} is installed as an app or may show notifications.`
              : `Your browser can agree not to delete it, more likely once ${APP} is installed as an app or may show notifications.`
          }
        >
          <button type="button" aria-label="Ask my browser to keep this device's data" onClick={() => void again()}>
            Ask my browser
          </button>
        </Setting>
      )}
    </>
  );
}

/// Whether this device's stored keys are locked, and setting, changing
/// or turning off the lock: a PIN or password, a passkey, or both (the
/// PIN then the fallback). Changing it asks for the current PIN or
/// passkey, so an unlocked device left alone doesn't give its lock away.
export function DeviceLock() {
  const [state, setState] = useState<LockState | null>(null);
  const [offered, setOffered] = useState(false);
  const [mode, setMode] = useState<"pin" | "passkey" | "removePasskey" | "remote" | "off" | null>(null);
  const [current, setCurrent] = useState("");
  const [pin, setPin] = useState("");
  const [again, setAgain] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // With both ways set, the passkey can prove the change instead of the PIN.
  const [byPasskey, setByPasskey] = useState(false);
  // In the apps, how the system's key store and this device stand.
  const [system, setSystem] = useState<SystemState | null>(null);
  const damaged = useDamagedCopy();
  const [goes, setGoes] = useState(false);
  const read = async () => {
    if (platform.inApp) setSystem(await client.request<SystemState | null>({ op: "systemState" }).catch(() => null));
    await client.request<LockState>({ op: "lockState" }).then(setState, () => setState(null));
  };
  useEffect(() => {
    void read();
    // On a phone, its fingerprint or face does that (FingerprintLock).
    if (!platform.passkey) void passkeysLikely().then(setOffered);
  }, []);
  if (!state) return null;
  const heading = <h4 className="dialog-section">{platform.inApp ? "This device's data" : "Lock this device"}</h4>;
  if (system?.state === "used") {
    const changed = async () => {
      await read();
      dispatchEvent(new Event(LOCK_CHANGED));
    };
    return (
      <>
        {heading}
        <KeptDevice state={state} kind={system.kind} damaged={damaged} onChanged={changed} />
      </>
    );
  }
  const locked = state.pin || !!state.passkey;
  const setIdle = (idle: number | null) => {
    saveIdle(idle)
      .then(() => setState({ ...state, idle }))
      .catch((err: Error) => setError(err.message));
  };
  const close = () => {
    setMode(null);
    setCurrent("");
    setPin("");
    setAgain("");
    setError(null);
    setByPasskey(false);
    setGoes(false);
  };
  const protects = mode === "pin" || mode === "passkey" || mode === "removePasskey" || (mode === "remote" && !state.remote);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (mode === "pin" && pin !== again) {
      setError("The two don't match.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      // The proof first: the PIN when one is set, else the passkey.
      const proof =
        state.pin && !byPasskey
          ? { pin: current }
          : state.passkey
            ? { prf: await lockPasskeyPrf(state.passkey.credentialId, state.passkey.salt) }
            : undefined;
      let passkey: { credentialId: string; salt: string; prf: string } | "keep" | null = state.passkey ? "keep" : null;
      if (mode === "passkey") {
        // A wrong proof is refused before the browser makes a passkey.
        if (proof) await client.request({ op: "lockCheck", current: proof });
        const salt = lockSalt();
        passkey = { ...(await makeLockPasskey(salt)), salt };
      } else if (mode === "removePasskey" || mode === "off") {
        passkey = null;
      }
      const next = mode === "pin" ? { pin } : mode === "off" ? null : state.pin ? ("keep" as const) : null;
      await client.request({
        op: "lockSet",
        current: proof,
        pin: next,
        passkey,
        ...(mode === "remote" ? { remote: !state.remote } : {}),
      });
      if (goes) await damaged.remove();
      await read();
      dispatchEvent(new Event(LOCK_CHANGED));
      close();
    } catch (err) {
      setError(
        err instanceof Cancelled ? "The passkey wasn't used. Nothing changed." : (err as Error).message,
      );
    } finally {
      setBusy(false);
    }
  };
  const form = mode && (
    <form onSubmit={(e) => void submit(e)} className="stack">
      {mode === "pin" && (
        <p className="muted">
          Use at least 6 digits, or a password of at least 12 characters, which is much harder to guess. It's for this
          device only, not your account password. If you forget it, you erase this device and sign in again.
        </p>
      )}
      {mode === "remote" && (
        <p className="muted">
          {state.remote ? REMOTE_OFF : REMOTE_ON}
        </p>
      )}
      {mode === "passkey" && (
        <p className="muted">
          Your browser makes a passkey for this device's lock and asks for it each time the app opens.
          {state.pin ? " Your PIN or password stays as the other way in." : " If you lose it, this device has to be erased and signed in again."}
        </p>
      )}
      {state.pin && !byPasskey ? (
        <label>
          <span>Current PIN or password</span>
          <input
            type="password"
            value={current}
            onChange={(e) => setCurrent(e.target.value)}
            autoComplete="current-password"
            disabled={busy}
          />
        </label>
      ) : (
        state.passkey && <p className="muted">You'll be asked for your passkey first.</p>
      )}
      {state.pin && state.passkey && !byPasskey && (
        <button type="button" className="link" onClick={() => setByPasskey(true)} disabled={busy}>
          Use your passkey instead
        </button>
      )}
      {mode === "pin" && (
        <NewPinFields name={state.pin ? "New PIN or password" : "PIN or password"} {...{ pin, again, busy }} onPin={setPin} onAgain={setAgain} />
      )}
      {protects && damaged.copy && <CopyToo copy={damaged.copy} goes={goes} busy={busy} onGoes={setGoes} />}
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
      <FormEnd
        action={
          mode === "off"
            ? "Turn off"
            : mode === "remote"
              ? state.remote
                ? "Turn off remote wipe"
                : "Turn on remote wipe"
              : mode === "removePasskey"
                ? "Remove"
                : mode === "passkey"
                  ? locked
                    ? "Add passkey"
                    : "Lock with a passkey"
                  : state.pin
                    ? "Change"
                    : locked
                      ? "Add"
                      : "Lock"
        }
        busy={busy && "Saving…"}
        danger={mode === "off" || mode === "removePasskey" || (mode === "remote" && state.remote)}
        disabled={(state.pin && !byPasskey && !current) || (mode === "pin" && (!pin || !again))}
        onCancel={close}
      />
    </form>
  );
  const ways =
    state.pin && state.passkey
      ? "a passkey, with your PIN or password as the other way in"
      : state.passkey
        ? "a passkey"
        : "a PIN or password";
  return (
    <>
      {heading}
      {system && !mode && <KeyStoreOffer system={system} locked={locked} copied={!damaged.none} onChanged={read} />}
      {!mode && <CopyHere damaged={damaged} />}
      {form ??
        (locked ? (
          <>
            {state.short !== undefined && <Unfinished short={state.short} />}
            <p className="muted">
              This device is locked with {ways}. It's asked for each time the app opens, before anything kept here can
              be read.
            </p>
            <LockAgain idle={state.idle} onIdle={setIdle} />
            {error && (
              <Notice kind="error">{error}</Notice>
            )}
            <Setting name="PIN or password" about={state.pin ? "Opens the app." : "Another way in, beside your passkey."}>
              <button type="button" aria-label={state.pin ? "Change PIN or password…" : "Add a PIN or password…"} onClick={() => setMode("pin")}>
                {state.pin ? "Change…" : "Add…"}
              </button>
            </Setting>
            <FingerprintLock client={client} state={state} onChanged={read} />
            {state.passkey && state.pin && (
              <Setting name="Passkey" about="Opens the app, with your PIN or password as the other way in.">
                <button type="button" aria-label="Remove the passkey…" onClick={() => setMode("removePasskey")}>
                  Remove…
                </button>
              </Setting>
            )}
            {!state.passkey && offered && (
              <Setting name="Passkey" about="Your fingerprint, face or security key, as another way in.">
                <button type="button" aria-label="Add a passkey…" onClick={() => setMode("passkey")}>
                  Add…
                </button>
              </Setting>
            )}
            {(state.remote || state.remoteOffered) && (
              <Setting name="Remote wipe" about={REMOTE_ABOUT}>
                <button type="button" aria-label={state.remote ? "Turn off remote wipe…" : "Turn on remote wipe…"} onClick={() => setMode("remote")}>
                  {state.remote ? "Turn off…" : "Turn on…"}
                </button>
              </Setting>
            )}
            <Setting name="Lock" about="The app opens without asking once it's off.">
              <button type="button" aria-label="Turn off the lock…" onClick={() => setMode("off")}>
                Turn off…
              </button>
            </Setting>
          </>
        ) : (
          <>
            <p className="muted">
              Ask for a PIN, a password or a passkey each time the app opens.
              {damaged.none && " A copy of this device's files then can't be opened without it."}
            </p>
            <Traces />
            {offered && (
              <Setting name="Passkey" about="Your fingerprint, face or security key.">
                <button type="button" aria-label="Lock with a passkey…" onClick={() => setMode("passkey")}>
                  Lock…
                </button>
              </Setting>
            )}
            <Setting name="PIN or password" about="Typed each time the app opens.">
              <button type="button" aria-label="Lock with a PIN or password…" onClick={() => setMode("pin")}>
                Lock…
              </button>
            </Setting>
          </>
        ))}
    </>
  );
}
