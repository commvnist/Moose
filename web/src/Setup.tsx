// What is left to do after someone signs up or sets a server up: one small
// card at the foot of the lists, whose steps open a dialog each.

import { useEffect, useRef, useState } from "react";
import { calls, useCall } from "./calls/live";
import { date } from "./dates";
import { CopyIcon } from "./icons";
import { atRisk } from "./keep";
import { act, type Community } from "./Manage";
import { P } from "./permissions";
import type { Role, Screen } from "./protocol";
import { client } from "./session";
import { openSettings } from "./Settings";
import { CopyButton, useCopy } from "./ui/Copy";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, Told, say } from "./ui/Notice";

type Step = "recovery" | "call" | "data" | "invite" | "admin";

const WORDS: Record<Step, { about: string; open: string }> = {
  recovery: {
    about: "Save your recovery key, so you can lock out a lost device.",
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
const LATER_MS = 7 * 24 * 60 * 60 * 1000;
/// Set once the step about this device's data was opened or put away.
const DATA_SEEN = "moose.dataSeen";
/// How long a community is new: one its owner keeps to themself isn't
/// unfinished for ever.
const NEW_MS = 30 * 24 * 60 * 60 * 1000;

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

function dataWasSeen(): boolean {
  try {
    return localStorage.getItem(DATA_SEEN) !== null;
  } catch {
    return false;
  }
}

function kept(): { until: number; steps: Step[] } {
  try {
    const { until, steps } = JSON.parse(localStorage.getItem(KEPT) ?? "{}");
    return { until: Number(until) || 0, steps: Array.isArray(steps) ? steps : [] };
  } catch {
    return { until: 0, steps: [] };
  }
}

function keep(next: { until: number; steps: Step[] }) {
  try {
    localStorage.setItem(KEPT, JSON.stringify(next));
  } catch {
    // Storage may be off: the card then comes back at the next visit.
  }
}

/// "Later" puts the card off for a week on this device. The recovery key
/// stays at hand under Settings › Account meanwhile.
///
/// Inviting people is a step for an owner still alone in a new community;
/// `onInvite` opens its dialog.
export function SetupCard({ screen, onInvite }: { screen: Screen; onInvite?: () => void }) {
  const [open, setOpen] = useState<Step | null>(null);
  const [{ until, steps }, setKept] = useState(kept);
  const [noAdmin, setNoAdmin] = useState(adminSeen);
  const voice =
    screen.callCheck && screen.view?.member
      ? (screen.view.community?.channels.find((c) => c.kind === "voice" && c.canConnect) ?? null)
      : null;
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
  if (screen.recovery) left.push("recovery");
  if (voice) left.push("call");
  const community = screen.view?.member ? screen.view.community : null;
  const people = community?.members.filter((m) => !m.bot && !m.former) ?? [];
  const owns = people.some((m) => m.owner && m.id === screen.view?.me);
  const alone = people.length === 1 && people[0].owner && people[0].joinedAt * 1000 > Date.now() - NEW_MS;
  if (data) left.push("data");
  if (alone) left.push("invite");
  const admins = new Set(community?.roles.filter(administers).map((r) => r.id));
  const helped = people.some((m) => !m.owner && m.roles.some((r) => admins.has(r)));
  if (owns && people.length > 1 && !noAdmin.includes(screen.host) && (!helped || open === "admin")) left.push("admin");
  const step = left[0];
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
  if (!step || (step === "invite" && !onInvite) || (until > Date.now() && !open)) return null;
  const later = () => {
    const next = { until: Date.now() + LATER_MS, steps };
    keep(next);
    setKept(next);
  };
  /// Puts away a step that needn't be done.
  const hide =
    step === "data"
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
    else if (step === "data") {
      dataSeen();
      openSettings("devices");
    } else setOpen(step);
  };
  return (
    <section className="setup" aria-label="Finish setting up">
      <p className="setup-head">
        <strong>Finish setting up</strong>
        {all > 1 && (
          <span className="fine">
            {all - left.length + 1} of {all}
          </span>
        )}
      </p>
      <p className="muted">{WORDS[step].about}</p>
      <FormEnd quiet action={WORDS[step].open} onAction={go} cancel={hide ? "Hide" : "Later"} onCancel={hide ?? later} />
      {open === "recovery" && screen.recovery && <SaveRecoveryKey recovery={screen.recovery} until={screen.recoveryUntil} onClose={() => setOpen(null)} />}
      {open === "admin" && community && <AppointAdmin screen={screen} community={community} onClose={() => setOpen(null)} />}
      {open === "call" && voice && <CallCheck host={screen.host} voice={voice} onClose={() => setOpen(null)} />}
    </section>
  );
}

/// The owner picks someone to be an administrator beside them: the role is
/// made where the community has none.
function AppointAdmin({ screen, community, onClose }: { screen: Screen; community: Community; onClose: () => void }) {
  const [chosen, setChosen] = useState("");
  /// The failures there were when it was asked for.
  const [asked, setAsked] = useState<number | null>(null);
  const people = community.members.filter((m) => !m.bot && !m.former && !m.owner);
  const role = community.roles.find(administers);
  const member = people.find((m) => m.id === chosen);
  const busy = asked === screen.failures && screen.connection === "online";
  const done = !!role && !!member?.roles.includes(role.id);
  // The role first, then who gets it, each once the one before is there.
  useEffect(() => {
    if (!busy || !member) return;
    if (done) {
      say(`${member.nickname || member.name} is an administrator now.`);
      onClose();
      return;
    }
    void act(
      client,
      role
        ? { kind: "setMemberRoles", member: member.id, roles: [...member.roles, role.id] }
        : { kind: "createRole", name: "Administrator", permissions: Number(P.administrator) },
    ).then(
      (taken) => taken || setAsked(null),
      () => setAsked(null),
    );
  }, [busy, role?.id, done]);
  return (
    <Dialog title="Choose an administrator" onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          if (member) setAsked(screen.failures);
        }}
      >
        <p>
          They can do everything here except hand over the community, and they see every channel, private ones too. If you
          lose your account, they keep it going. Choose only someone you trust.
        </p>
        <label>
          <span>Member</span>
          <select value={chosen} onChange={(e) => setChosen(e.target.value)} disabled={busy}>
            <option value="" disabled>
              Choose someone
            </option>
            {people.map((m) => (
              <option key={m.id} value={m.id}>
                {m.nickname || m.name} ({m.address})
              </option>
            ))}
          </select>
        </label>
        <Told fresh notice={screen.notice} failures={screen.failures} />
        <FormEnd action="Make administrator" busy={busy && "Saving…"} disabled={!member} onCancel={onClose} stops />
      </form>
    </Dialog>
  );
}

/// The recovery key, to be kept elsewhere; this device forgets it then.
export function SaveRecoveryKey({ recovery, until, onClose }: { recovery: string; until: number; onClose: () => void }) {
  const copying = useCopy(recovery, "key");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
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
  return (
    <Dialog title="Save your recovery key" onClose={onClose}>
      <div className="stack">
        <p>
          Keep it somewhere safe, like a password manager. With it you can lock out a lost device that someone else may be
          using. Until you say that you've saved it, anyone using this device can see it here. This device keeps it until{" "}
          {date(Math.floor(until / 1000))}, and nobody can give your account another one after that.
        </p>
        <code className="recovery-key">{recovery}</code>
        <CopyButton copying={copying} className="aside" icon={<CopyIcon size={16} />} label="Copy key" />
        {copying.failure}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="I've saved it" busy={busy && "Saving…"} onAction={() => void saved()} cancel="Later" onCancel={onClose} />
      </div>
    </Dialog>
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
