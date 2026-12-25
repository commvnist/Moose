// What is left to do after someone signs up or sets a server up: one small
// card at the foot of the lists, whose steps open a dialog each.

import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import { calls, useCall } from "./calls/live";
import { date } from "./dates";
import { CopyIcon } from "./icons";
import { atRisk } from "./keep";
import { act, roleName, type Community } from "./Manage";
import { useShownNotice } from "./notices";
import { Cancelled, openWithPasskey } from "./passkey";
import { P } from "./permissions";
import type { Action, Role, Screen } from "./protocol";
import { client } from "./session";
import { openSettings } from "./Settings";
import { useOnePane } from "./steps";
import { CopyButton, useCopy } from "./ui/Copy";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, Told, say } from "./ui/Notice";
import { nameInList } from "./unnamed";

type Step = "lost" | "recovery" | "call" | "data" | "invite" | "admin";

const WORDS: Record<Step, { about: string; open: string }> = {
  lost: {
    about: "This device can't show your recovery key any more. If you never saved it, nobody can make you another: keep your password or passkey safe, and stay signed in on a second device.",
    open: "Open settings",
  },
  recovery: {
    about: "Save your recovery key: it's the only way back in if you lose your password or passkey.",
    open: "Show key",
  },
  call: { about: "Check that people can call each other here.", open: "Test a call" },
  data: {
    about: "Your browser may delete the messages kept on this device. See how to keep them.",
    open: "See how",
  },
  invite: { about: "Nobody else is here yet. Send someone a link to join.", open: "Invite…" },
  admin: { about: "Give someone you trust the Administrator role, in case you lose your account.", open: "Choose…" },
};

/// What this device remembers of the card: until when it is put off, and
/// the steps it has shown, so it can say how many there are.
const KEPT = "moose.setup";
const DAY_MS = 24 * 60 * 60 * 1000;
const LATER_MS = 7 * DAY_MS;
/// How long before this device drops the recovery key the card comes back,
/// whatever "Later" said; "Later" then puts it off for a day.
const LAST_MS = 7 * DAY_MS;
/// Set once the step about this device's data was opened or put away.
const DATA_SEEN = "moose.dataSeen";
/// How long a community is new: one its owner keeps to themself isn't
/// unfinished for ever.
const NEW_MS = 30 * DAY_MS;
/// The servers whose owner put away the step about another administrator.
const ADMIN_SEEN = "moose.adminSeen";

function adminSeen(): string[] {
  try {
    const seen = JSON.parse(localStorage.getItem(ADMIN_SEEN) ?? "[]");
    return Array.isArray(seen) ? seen : [];
  } catch {
    return [];
  }
}

/// Whether `role` makes who has it an administrator.
const administers = (role: Role) => !role.everyone && (BigInt(role.permissions) & P.administrator) !== 0n;

/// Whether this device drops the recovery key within days.
const goesSoon = (screen: Screen) => screen.recoveryState === "plain" && screen.recoveryUntil - Date.now() <= LAST_MS;

function dataWasSeen(): boolean {
  try {
    return localStorage.getItem(DATA_SEEN) !== null;
  } catch {
    return false;
  }
}

/// `last`: until when it is put off in the recovery key's last days.
interface Kept {
  until: number;
  last: number;
  steps: Step[];
}

function kept(): Kept {
  try {
    const { until, last, steps } = JSON.parse(localStorage.getItem(KEPT) ?? "{}");
    return { until: Number(until) || 0, last: Number(last) || 0, steps: Array.isArray(steps) ? steps : [] };
  } catch {
    return { until: 0, last: 0, steps: [] };
  }
}

function keep(next: Kept) {
  try {
    localStorage.setItem(KEPT, JSON.stringify(next));
    // The other card, where there are two.
    dispatchEvent(new Event(KEPT));
  } catch {
    // Storage may be off: the card then comes back at the next visit.
  }
}

/// Has what can wait (`.banner.waits`) wait for the card above a phone's
/// messages, so that both don't take their room.
function GoesFirst() {
  useLayoutEffect(() => {
    document.documentElement.dataset.setup = "above";
    return () => {
      delete document.documentElement.dataset.setup;
    };
  }, []);
  return null;
}

/// "Later" puts the card off for a week on this device. The recovery key
/// stays at hand under Settings › Privacy and security meanwhile.
///
/// An owner is asked again even once only the copy that their password opens
/// is left: nobody can bring a community's owner back.
///
/// Inviting people is a step for an owner still alone in a new community;
/// `onInvite` opens its dialog. `above` is the card above a phone's
/// messages, for the recovery key alone: the lists are a screen away there.
export function SetupCard({ screen, onInvite, above }: { screen: Screen; onInvite?: () => void; above?: boolean }) {
  const [open, setOpen] = useState<Step | null>(null);
  const [{ until, last, steps }, setKept] = useState(kept);
  useEffect(() => {
    const again = () => setKept(kept());
    addEventListener(KEPT, again);
    return () => removeEventListener(KEPT, again);
  }, []);
  const [noAdmin, setNoAdmin] = useState(adminSeen);
  const voice =
    screen.callCheck && screen.view?.member
      ? (screen.view.community?.channels.find((c) => c.kind === "voice" && c.canConnect) ?? null)
      : null;
  const phone = useOnePane();
  const [data, setData] = useState(false);
  useEffect(() => {
    if (!dataWasSeen()) void atRisk().then(setData);
  }, []);
  const dataSeen = () => {
    setData(false);
    try {
      localStorage.setItem(DATA_SEEN, "1");
    } catch {
      // Storage may be off: the step then comes back at the next visit.
    }
  };
  const left: Step[] = [];
  const community = screen.view?.member ? screen.view.community : null;
  const people = community?.members.filter((m) => !m.bot && !m.former) ?? [];
  const owns = people.some((m) => m.owner && m.id === screen.view?.me);
  if (screen.recoveryLost) left.push("lost");
  if (screen.recoveryState === "plain" || (screen.recoveryState === "copy" && owns)) left.push("recovery");
  if (voice) left.push("call");
  const alone = people.length === 1 && people[0].owner && people[0].joinedAt * 1000 > Date.now() - NEW_MS;
  if (data) left.push("data");
  if (alone) left.push("invite");
  const admins = new Set(community?.roles.filter(administers).map((r) => r.id));
  const helped = people.some((m) => !m.owner && m.roles.some((r) => admins.has(r)));
  if (owns && people.length > 1 && !noAdmin.includes(screen.host) && (!helped || open === "admin")) left.push("admin");
  const step = left[0];
  // It waits while something serious is said over the app.
  const urgent = useShownNotice()?.level === "act";
  const all = new Set([...(left.length > 0 ? steps : []), ...left]).size;
  const known = steps.join();
  const now = left.join();
  useEffect(() => {
    if (!now) return;
    const before = kept();
    const next = { ...before, steps: [...new Set([...before.steps, ...(now.split(",") as Step[])])] };
    if (next.steps.join() === known) return;
    keep(next);
    setKept(next);
  }, [now, known]);
  // Counted on every page, offered on the community's own.
  const ending = step === "recovery" && goesSoon(screen);
  const ofKey = step === "recovery" || step === "lost";
  const waits = step !== "lost" && (ending ? last : until) > Date.now();
  if (!step || (step === "invite" && !onInvite) || (above && (!phone || !ofKey)) || ((waits || urgent) && !open)) return null;
  const later = () => {
    const next = ending ? { until, last: Date.now() + DAY_MS, steps } : { until: Date.now() + LATER_MS, last, steps };
    keep(next);
    setKept(next);
  };
  const lostSeen = () => void client.request({ op: "copyEndSeen" }).catch((e: Error) => say(e.message));
  /// Puts away a step that needn't be done.
  const hide =
    step === "lost"
      ? lostSeen
      : step === "data"
        ? dataSeen
        : step === "admin"
          ? () => {
              const next = [...adminSeen(), screen.host];
              setNoAdmin(next);
              try {
                localStorage.setItem(ADMIN_SEEN, JSON.stringify(next));
              } catch {
                // Storage may be off: the step then comes back at the next visit.
              }
            }
          : null;
  const go = () => {
    if (step === "invite") onInvite?.();
    else if (step === "lost") {
      lostSeen();
      openSettings("keys");
    } else if (step === "data") {
      dataSeen();
      openSettings("devices");
    } else setOpen(step);
  };
  return (
    <section className={above ? "setup above" : "setup"} aria-label="Finish setting up">
      {above && <GoesFirst />}
      <p className="setup-head">
        <strong>Finish setting up</strong>
        {all > 1 && (
          <span className="fine">
            {all - left.length + 1} of {all}
          </span>
        )}
      </p>
      <p className="muted">
        {WORDS[step].about}
        {ending && ` This device keeps it only until ${date(Math.floor(screen.recoveryUntil / 1000))}.`}
      </p>
      <FormEnd quiet action={WORDS[step].open} onAction={go} cancel={hide ? "Hide" : "Later"} onCancel={hide ?? later} />
      {open === "recovery" && <SaveRecoveryKey screen={screen} onClose={() => setOpen(null)} />}
      {open === "admin" && community && <AppointAdmin screen={screen} community={community} onClose={() => setOpen(null)} />}
      {open === "call" && voice && <CallCheck host={screen.host} voice={voice} onClose={() => setOpen(null)} />}
    </section>
  );
}

/// `name`, or with a number where a role is called that already.
function unused(name: string, roles: Role[]): string {
  const taken = new Set(roles.map((r) => r.name.trim().toLowerCase()));
  let free = name;
  for (let n = 2; taken.has(free.toLowerCase()); n += 1) free = `${name} ${n}`;
  return free;
}

/// The owner picks someone to be an administrator beside them: the role is
/// made where the community has none, and stands above the others before
/// anyone gets it, as nobody can change or remove who has a role above
/// their own.
///
/// Each step goes out once for a press, and the next once the server has
/// answered for it. A change on its way as the connection dropped is the
/// engine's to send again or to give up: only then does the log say how
/// things stand, and the owner presses again.
function AppointAdmin({ screen, community, onClose }: { screen: Screen; community: Community; onClose: () => void }) {
  const [chosen, setChosen] = useState<{ id: string; name: string } | null>(null);
  /// Whom the last press was for, whoever is chosen since, and the failures
  /// there were then.
  const [asked, setAsked] = useState<{ id: string; name: string; failures: number } | null>(null);
  const [state, setState] = useState<"idle" | "giving" | "dropped">("idle");
  /// The steps sent since that press, and whether the last was on its way.
  const sent = useRef({ steps: new Set<string>(), seen: false });
  const people = community.members.filter((m) => !m.bot && !m.former && !m.owner);
  const role = community.roles.find(administers);
  const above = role ? community.roles.indexOf(role) : 0;
  // One that people have already stands where someone put it.
  const rises = above > 0 && !community.members.some((m) => !m.owner && m.roles.includes(role!.id));
  const giving = state === "giving";
  const online = screen.connection === "online";
  const waits = !online || !!screen.changing;
  const member = people.find((m) => m.id === asked?.id);
  const here = people.find((m) => m.id === chosen?.id);
  const done = !waits && !!role && !!member?.roles.includes(role.id);
  useEffect(() => {
    if (!asked) return;
    if (done) {
      say(`${asked.name} is an administrator now.`);
      onClose();
      return;
    }
    if (!giving) return;
    if (!online) return setState("dropped");
    if (!member || screen.failures !== asked.failures) return setState(member && !screen.notice ? "dropped" : "idle");
    if (screen.changing) {
      sent.current.seen = true;
      return;
    }
    const [step, action]: [string, Action] = !role
      ? ["make", { kind: "createRole", name: unused("Administrator", community.roles), permissions: Number(P.administrator) }]
      : rises
        ? ["raise", { kind: "moveRole", role: role.id, position: community.roles.length - 1 }]
        : ["give", { kind: "setMemberRoles", member: member.id, roles: [...member.roles, role.id] }];
    if (sent.current.steps.has(step)) {
      // Answered for, and someone undid it.
      if (sent.current.seen) setState("idle");
      return;
    }
    sent.current.steps.add(step);
    sent.current.seen = false;
    const stop = () => setState((now) => (now === "giving" ? "idle" : now));
    void act(client, action).then((taken) => taken || stop(), stop);
  }, [asked, giving, online, screen.changing, screen.failures, done, !member, role?.id, rises]);
  return (
    <Dialog title="Choose an administrator" onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          if (!here || waits || giving) return;
          sent.current = { steps: new Set(), seen: false };
          setAsked({ id: here.id, name: here.nickname || here.name, failures: screen.failures });
          setState("giving");
        }}
      >
        <p>
          They can do almost everything here, and they see every channel, private ones too. They can't hand over the
          community, or change or remove you or anyone else with this role. Choose only someone you trust.
        </p>
        <p>
          If you lose your account, they can keep the community going. After a week without you, they're asked before they write in
          private channels, until two moderators other than them have been here. They can make people moderators.
        </p>
        {role && !giving && (
          <p>
            They get the role “{roleName(role)}”, which is here already.
            {above > 0 &&
              (rises
                ? " It moves above the other roles first."
                : ` It stands below ${above === 1 ? "another role" : `${above} other roles`}, so they can't change or remove anyone who has ${above === 1 ? "that one" : "one of those"}. You can move it up in the community settings, under Roles.`)}
          </p>
        )}
        <label>
          <span>Member</span>
          <select
            value={here?.id ?? ""}
            onChange={(e) => {
              const m = people.find((m) => m.id === e.target.value);
              setChosen(m ? { id: m.id, name: m.nickname || m.name } : null);
            }}
            disabled={giving}
          >
            <option value="" disabled>
              Choose someone
            </option>
            {people.map((m) => (
              <option key={m.id} value={m.id}>
                {nameInList(m)} ({m.address})
              </option>
            ))}
          </select>
        </label>
        {chosen && !here && !giving && <Notice kind="warning">{chosen.name} isn't here any more. Choose someone else.</Notice>}
        {state === "dropped" && member && (
          <Notice kind="warning">
            The connection dropped before {asked!.name} was an administrator. Once it's back, press “Give role” again.
          </Notice>
        )}
        <Told fresh notice={screen.notice} failures={screen.failures} />
        <FormEnd action="Give role" busy={giving && "Saving…"} disabled={!here || waits} onCancel={onClose} stops />
      </form>
    </Dialog>
  );
}

/// A recovery key no copy here holds any more, and what was done.
interface Last {
  key: string;
  after: string;
}

let last: Last | null = null;
const lastSeen = new Set<() => void>();

/// Shows `next` once more, whatever becomes of the dialog or notice that led
/// to it.
export function showLast(next: Last | null) {
  last = next;
  for (const tell of lastSeen) tell();
}

/// Where `showLast` shows it; once in the app.
export function LastSight({ screen }: { screen: Screen }) {
  const now = useSyncExternalStore(
    (changed) => {
      lastSeen.add(changed);
      return () => void lastSeen.delete(changed);
    },
    () => last,
  );
  // Whoever is here next doesn't see it.
  useEffect(() => () => showLast(null), []);
  return now && <SaveRecoveryKey screen={screen} last={now} onClose={() => showLast(null)} />;
}

/// The recovery key, to be kept elsewhere; this device forgets it then. Once
/// only a copy is left here, it shows by the password or passkey. `last`:
/// where no copy could be kept and this is the last sight of it.
export function SaveRecoveryKey({ screen, last, onClose }: { screen: Screen; last?: Last; onClose: () => void }) {
  const [opened, setOpened] = useState<string | null>(null);
  const recovery = last?.key ?? screen.recovery ?? opened;
  // Saved, here or in another tab.
  if (screen.recoveryState === "held" && !last) return null;
  return (
    <Dialog title="Save your recovery key" onClose={onClose}>
      {recovery ? (
        <ShownKey screen={screen} recovery={recovery} last={last?.after} onClose={onClose} />
      ) : (
        <GiveSignIn about="see your recovery key" action="Show key" by={screen.recoveryCopied} onGiven={setOpened} onClose={onClose} />
      )}
    </Dialog>
  );
}

function ShownKey({ screen, recovery, last, onClose }: { screen: Screen; recovery: string; last?: string; onClose: () => void }) {
  const copying = useCopy(recovery, "key");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copy, setCopy] = useState(false);
  const plain = screen.recoveryState === "plain";
  const saved = async () => {
    setBusy(true);
    setError(null);
    try {
      await client.request({ op: "recoverySaved" });
      onClose();
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  };
  if (copy) return <GiveSignIn about="keep a copy on this device that only it opens" action="Keep a copy" onGiven={() => setCopy(false)} onClose={() => setCopy(false)} />;
  return (
    <div className="stack">
      {last && (
        <Notice kind="warning">
          {last}, but this device couldn't keep a copy of your recovery key. Save the key now: nobody can show it again once
          you close this.
        </Notice>
      )}
      <p>
        It's the only way back in if you lose your password or passkey, and it locks out a lost device. Keep it
        somewhere safe and not only on this device, like a password manager.
      </p>
      <code className="recovery-key">{recovery}</code>
      <CopyButton copying={copying} className="aside" icon={<CopyIcon size={16} />} label="Copy key" />
      {copying.failure}
      {screen.home && (
        <p>
          You sign in as <strong>{screen.home.address}</strong>: keep that with it.
        </p>
      )}
      {!last && (
        <p className="fine">
          {!plain
            ? "This is a copy that your password or passkey opens, so it doesn't help if you lose that."
            : `Until you say that you've saved it, anyone using this device can see it here. This device keeps it until ${date(Math.floor(screen.recoveryUntil / 1000))}, and nobody can give your account another one after that.${
                screen.recoveryCopied ? " A copy stays that only your password or passkey opens, which doesn't help if you lose that." : ""
              }`}
          {goesSoon(screen) && !screen.recoveryCopied && (
            <>
              {" "}
              <button type="button" className="link" onClick={() => setCopy(true)}>
                Keep a copy after that…
              </button>
            </>
          )}
        </p>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <FormEnd action="I've saved it" busy={busy && "Saving…"} onAction={() => void saved()} cancel={last ? "Close" : "Later"} onCancel={onClose} />
    </div>
  );
}

/// Asks for what the account signs in with, to do `about`, and gives the
/// recovery key kept here.
function GiveSignIn({
  about,
  action,
  by = null,
  onGiven,
  onClose,
}: {
  about: string;
  action: string;
  /// Which of the two it takes; else a password where the account has one.
  by?: "password" | "passkey" | null;
  onGiven: (key: string) => void;
  onClose: () => void;
}) {
  const [byPassword, setByPassword] = useState(by && by === "password");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (byPassword !== null) return;
    client.request<{ password: boolean }>({ op: "keyChangeNeeds" }).then(
      (needs) => setByPassword(needs.password),
      (e: Error) => setError(e.message),
    );
  }, []);
  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      onGiven(await client.request<string>({ op: "recoveryOpen", by: byPassword ? { password } : await openWithPasskey() }));
    } catch (e) {
      setError(e instanceof Cancelled ? "The passkey prompt was closed. Try again." : (e as Error).message);
      setBusy(false);
    }
  }
  return (
    <form className="stack" onSubmit={(e) => void submit(e)}>
      <p>
        {byPassword === false ? "Use your passkey" : "Enter your password"} to {about}.
      </p>
      {byPassword !== false && (
        <label>
          <span>Password</span>
          <input
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            autoComplete="current-password"
            disabled={busy}
            data-autofocus
          />
        </label>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <FormEnd action={action} busy={busy && "Checking…"} disabled={byPassword === null || (byPassword && !password)} cancel="Later" onCancel={onClose} />
    </form>
  );
}

/// How long a test call may take to connect before it counts as failed:
/// LiveKit gives up on a peer connection after 15 s.
const CALL_CHECK_MS = 25_000;

/// Offers the owner who just set the server up a short call with no one,
/// which shows whether a browser reaches the call server; a firewall that
/// blocks its ports is the usual reason it doesn't. "Done" and "Skip" end
/// the offer.
function CallCheck({ host, voice, onClose }: { host: string; voice: { id: number; name: string }; onClose: () => void }) {
  const { call, ended } = useCall((v) => v);
  const error = ended?.place.test ? ended.text : null;
  const [state, setState] = useState<"idle" | "testing" | "works" | "failed">("idle");
  const [why, setWhy] = useState<string | null>(null);
  /// The failed attempt reached the call server's signalling, so only its
  /// media ports were out of reach.
  const [signalled, setSignalled] = useState(false);
  const testing = state === "testing";
  /// This attempt's call has begun, so an error after it is this attempt's.
  const began = useRef(false);
  const reached = useRef(false);
  useEffect(() => {
    if (!testing) return;
    const ours = call?.where === host && call.channel === voice.id;
    if (ours) began.current = true;
    if (ours && call.signalled) reached.current = true;
    if (ours && call.status === "connected") {
      setState("works");
      void calls.leave();
      return;
    }
    if (began.current && !call) {
      if (!error) {
        // The owner left the test call: nothing was tested.
        setState("idle");
        return;
      }
      setState("failed");
      setSignalled(reached.current);
      setWhy(error);
      return;
    }
    const timer = setTimeout(() => {
      setState("failed");
      setSignalled(reached.current);
      setWhy("The call server didn't answer in time.");
      void calls.leave();
    }, CALL_CHECK_MS);
    return () => clearTimeout(timer);
  }, [testing, call, error, host, voice.id]);
  // A test left half way leaves no call behind.
  const running = useRef(false);
  useEffect(() => {
    running.current = testing;
  }, [testing]);
  useEffect(
    () => () => {
      if (running.current) void calls.leave();
    },
    [],
  );
  /// Another call is on: a test would end it.
  const busy = !testing && call !== null && state !== "works";
  function start() {
    began.current = false;
    reached.current = false;
    setState("testing");
    setWhy(null);
    // Joined muted: no microphone is asked for.
    void calls.join({
      where: host,
      channel: voice.id,
      title: voice.name,
      kind: "community",
      test: true,
      canSpeak: false,
      canVideo: false,
      canShareScreen: false,
    });
  }
  const done = () => void client.request({ op: "callChecked" }).then(onClose, onClose);
  return (
    <Dialog title="Test a call" onClose={onClose}>
      <div className="stack">
        {state !== "works" && state !== "failed" && (
          <p>
            A short test call shows whether people can call each other on this server. No one else is in it, and your
            microphone stays off.
          </p>
        )}
        {state === "works" && <Notice kind="info">Calls work on this server.</Notice>}
        {state === "failed" && (
          <div className="stack" role="alert">
            <Notice kind="error" still>
              Calls can't connect to this server yet.
            </Notice>
            {signalled ? (
              <p>
                The call server answers, but the call itself can't get through. Allow TCP port 7881 and UDP port 7882 to
                this machine in its firewall, and check that the server knows this machine's public address:{" "}
                <code>sudo moose set</code> shows it as MOOSE_PUBLIC_IP. Then try again.
              </p>
            ) : (
              <p>
                The call server doesn't answer. On the server, <code>sudo moose doctor</code> says whether it runs, and{" "}
                <code>sudo moose logs calls</code> shows why not. Check too that nothing in front of the server blocks its
                /livekit address. Then try again.
              </p>
            )}
            {why && <p className="muted">{why}</p>}
          </div>
        )}
        {busy && <p className="muted">Leave the call you're in first.</p>}
        {state === "works" ? (
          <FormEnd action="Done" onAction={done} />
        ) : state === "failed" ? (
          <FormEnd action="Try again" onAction={start} disabled={busy} cancel="Skip" onCancel={done} />
        ) : (
          <FormEnd action="Test a call" busy={testing && "Testing…"} disabled={busy} onAction={start} onCancel={onClose} stops />
        )}
      </div>
    </Dialog>
  );
}
