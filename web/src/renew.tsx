// Renewing the account: a new password, a new recovery key, or a device that
// leaves. Each is one change (worker/renewal.ts), and each shows the account's
// devices, so that what isn't the person's goes in the same step.

import { useEffect, useState, type FormEvent } from "react";
import { WorkerError } from "./client";
import { NewPassword } from "./NewPassword";
import { passwordProblem } from "./password";
import { Compared, KEY_HERE } from "./recovery";
import { client } from "./session";
import { KeyToSave } from "./Setup";
import { date } from "./shared/dates";
import { claimedName } from "./shared/names";
import type { HomeScreen, NewAccess, SignedIn } from "./shared/protocol";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";
import { useWayIn } from "./WayIn";

export const deviceName = (label: string) => claimedName(label) || "Unnamed device";

/// The account's devices, each to be ticked but the one in use. `title`: what
/// a tick means. `linkedBy`: which device let another in, where that is known.
export function DeviceTicks({
  title,
  about,
  devices,
  ticked,
  onTick,
  linkedBy = {},
  disabled,
}: {
  title: string;
  about: string;
  devices: HomeScreen["devices"];
  ticked: string[];
  onTick: (ticked: string[]) => void;
  linkedBy?: Record<string, string>;
  disabled: boolean;
}) {
  const names = new Map(devices.map((d) => [d.device, deviceName(d.label)]));
  return (
    <fieldset className="stack device-ticks" disabled={disabled}>
      <legend>{title}</legend>
      <p className="fine">{about}</p>
      {devices.map((d) => {
        const from = names.get(linkedBy[d.device] ?? "");
        const what = (
          <span>
            <strong>{names.get(d.device)}</strong>
            <small className="muted">
              Added {date(d.issuedAt)}
              {from && ` · Signed in by ${from}`}
              {d.current && " · This device"}
            </small>
          </span>
        );
        return d.current ? (
          <div key={d.device}>{what}</div>
        ) : (
          <label key={d.device} className="toggle">
            <input
              type="checkbox"
              checked={ticked.includes(d.device)}
              onChange={(e) => onTick(e.target.checked ? [...ticked, d.device] : ticked.filter((each) => each !== d.device))}
            />
            {what}
          </label>
        );
      })}
    </fieldset>
  );
}

/// Why the account is renewed: a device is to go, or may have been somebody
/// else's; a new password or recovery key; or a device left by itself, or the
/// server was put back to a backup.
export type Why = "device" | "stranger" | "password" | "recovery" | "left" | "back";

const WORDS: Record<Why, { title: string; about: string; action: string; done: string }> = {
  device: {
    title: "Remove a device",
    about: "What you tick is signed out everywhere. Your account gets new keys, so nothing that device knows opens what comes after.",
    action: "Remove",
    done: "Your account has new keys.",
  },
  stranger: {
    title: "Lock them out",
    about: "Whoever signed in may know your password and your account's keys. Choose a new password, and your account gets new keys with it.",
    action: "Lock them out",
    done: "Your password was changed, and your account has new keys.",
  },
  password: {
    title: "Change password",
    about: "Your account gets new keys with it, so your old password and the account code you wrote down stop working.",
    action: "Change",
    done: "Your password was changed.",
  },
  recovery: {
    title: "New recovery key",
    about: "The new key counts once you press “Use the new key”. The old one then stops working.",
    action: "Use the new key",
    done: "Your new recovery key counts now. The old one doesn't work any more.",
  },
  left: {
    title: "Make new keys",
    about: "A device left your account and may still know its keys. Type your password to make new ones.",
    action: "Make new keys",
    done: "Your account has new keys.",
  },
  back: {
    title: "Make new keys",
    about:
      "Your server was put back to a backup from before your account's newest keys. Type the password your account had then, which is your password again after this, or use your recovery key.",
    action: "Make new keys",
    done: "Your account has new keys.",
  },
};

/// `off`: the devices ticked as it opens. `onDone`: the account was renewed.
export function Renew({ why, home, off: first = [], onDone, onClose }: { why: Why; home: HomeScreen; off?: string[]; onDone?: () => void; onClose: () => void }) {
  const [fresh, setFresh] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (why === "recovery") client.request<string>({ op: "newRecoveryKey" }).then(setFresh, (e: Error) => setError(e.message));
  }, []);
  if (why !== "recovery" || saved) return <RenewForm why={why} home={home} first={first} fresh={fresh} onDone={onDone} onClose={onClose} />;
  return (
    <Dialog title="New recovery key" onClose={onClose}>
      {error && <Notice kind="error">{error}</Notice>}
      {fresh && (
        <KeyToSave
          recovery={fresh}
          address={home.address}
          note="Save this key before it replaces the one you have. Until the last step, your old key stays the right one."
          cancel="Cancel"
          onSaved={() => setSaved(true)}
          onClose={onClose}
        />
      )}
    </Dialog>
  );
}

function RenewForm({ why, home, first, fresh, onDone, onClose }: { why: Why; home: HomeScreen; first: string[]; fresh: string | null; onDone?: () => void; onClose: () => void }) {
  const words = WORDS[why];
  const way = useWayIn();
  const screen = client.screen();
  const [off, setOff] = useState(first);
  const [next, setNext] = useState("");
  const [current, setCurrent] = useState("");
  const [compared, setCompared] = useState(false);
  const [names, setNames] = useState<string[]>([]);
  const [erasable, setErasable] = useState<string[] | null>(null);
  const [linkedBy, setLinkedBy] = useState<Record<string, string>>({});
  /// The server left out some of the account's lists: asked again, it goes on
  /// without them.
  const [lost, setLost] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const listed = home.devices.map((d) => d.device);
  const [seen, setSeen] = useState(listed);
  const changed = (message: string) => {
    way.clear();
    setSeen(listed);
    setError(message);
  };
  // What the person ticked was of the list they saw.
  if (!busy && listed.join() !== seen.join()) changed("Your devices changed while this was open. Look at them again.");
  useEffect(() => {
    const unknown = (e: unknown) => console.warn("moose: not known of the account's devices:", e);
    client.request<string[]>({ op: "ownNames" }).then(setNames, unknown);
    client.request<string[]>({ op: "erasable" }).then(setErasable, unknown);
    client
      .request<SignedIn[] | null>({ op: "signIns" })
      .then((all) => setLinkedBy(Object.fromEntries((all ?? []).flatMap((s) => (s.device && s.linkedBy ? [[s.device, s.linkedBy]] : [])))), unknown);
  }, []);

  const holdsKey = screen?.recoveryState === "plain" ? screen.recovery : null;
  const needsCurrent = why === "recovery" && !holdsKey && !way.byRecovery;
  const newPassword = way.byRecovery || why === "password" || why === "stranger";
  const going = off.filter((device) => listed.includes(device));
  const keeps = way.byRecovery || !erasable ? [] : home.devices.filter((d) => going.includes(d.device) && !erasable.includes(d.device));

  async function submit(event: FormEvent) {
    event.preventDefault();
    setError(null);
    setBusy(true);
    try {
      const typed = way.way();
      if (newPassword) {
        const problem = "password" in typed && typed.password === next ? "That's the password you have now." : await passwordProblem(next, names);
        if (problem) throw new Error(problem);
      }
      const ask: NewAccess = { way: typed, off: going, seen, compared, anyway: lost };
      if (newPassword) ask.next = next;
      if (fresh) ask.recovery = { current: ("recovery" in typed ? typed.recovery : (holdsKey ?? current)).trim(), fresh };
      await client.request({ op: "renew", ask });
      onDone?.();
      onClose();
      say(words.done);
    } catch (e) {
      setBusy(false);
      const code = e instanceof WorkerError ? e.code : undefined;
      setLost(code === "LISTS_OLDER");
      const message = e instanceof Error ? e.message : String(e);
      if (code === "DEVICES_CHANGED") changed(message);
      else setError(message);
    }
  }

  return (
    <Dialog title={words.title} onClose={onClose}>
      <form className="stack" onSubmit={(e) => void submit(e)}>
        {/* So a password manager knows whose password it replaces. */}
        <input type="text" autoComplete="username" value={home.address} readOnly hidden />
        <p>{words.about}</p>
        {way.fields(busy)}
        {needsCurrent && (
          <label>
            <span>Your current recovery key</span>
            <input value={current} onChange={(e) => setCurrent(e.target.value)} autoComplete="off" spellCheck={false} disabled={busy} />
            <small className="muted">
              {screen?.recoveryState === "copy" && `${KEY_HERE} `}Without it nobody can change the recovery key, not even you: that keeps a stolen device
              from locking you out.
            </small>
          </label>
        )}
        {(way.byRecovery || needsCurrent) && (
          <Compared client={client} recovery={way.byRecovery ? way.typed : current} value={compared} disabled={busy} onChange={setCompared} />
        )}
        {newPassword && <NewPassword hint="next-password-hint" value={next} onChange={setNext} names={names} disabled={busy} />}
        <DeviceTicks
          title="Your devices"
          about="Tick every device that isn't yours, or that you don't have any more. It leaves your account with this."
          devices={home.devices}
          ticked={going}
          onTick={setOff}
          linkedBy={linkedBy}
          disabled={busy}
        />
        {keeps.length > 0 && (
          <p className="fine">
            {new Intl.ListFormat("en").format(keeps.map((d) => deviceName(d.label)))} {keeps.length > 1 ? "were" : "was"} on your account before this device,
            and keeps the messages it has. With your recovery key in place of your password, it deletes them the next time it's online.
          </p>
        )}
        <p className="fine">Your account code changes too. This device shows you the new one.</p>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action={lost ? "Go on anyway" : words.action}
          busy={busy && "One moment…"}
          disabled={!way.ready || (newPassword && !next) || (needsCurrent && !current.trim()) || (why === "device" && going.length === 0)}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}
