// Getting an account back through friends (helpers.ts): choosing who can,
// helping one of them, and asking for an account on a new device.

import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import { date } from "./dates";
import type { Asking, HelpDoubt, HelpersRequest, HelpersScreen } from "./helpers";
import { Setting } from "./Manage";
import { majorityOf, sharedHome } from "./majority";
import { useNotice } from "./notices";
import { KeepsAsking } from "./HomeScreen";
import { PasswordHint } from "./PasswordHint";
import type { Friend, HomeScreen, Screen } from "./protocol";
import { laterFor } from "./savedKey";
import { client } from "./session";
import { NewRecoveryKey } from "./profiles";
import { ChangeKeys, openSettings } from "./Settings";
import { SaveRecoveryKey } from "./Setup";
import { inApp } from "./system";
import { ask } from "./ui/ask";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";

const DAY_MS = 24 * 3600 * 1000;
const said = (e: unknown) => (e instanceof Error ? e.message : String(e));
const tell = <T,>(ask: HelpersRequest) => client.request<T>({ op: "helpers", ask });
const day = (ms: number) => date(Math.floor(ms / 1000));
const hostOf = (address: string) => address.slice(address.lastIndexOf("@") + 1);

/// Runs `action`, and shows what went wrong.
function useTry() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(said(e));
    } finally {
      setBusy(false);
    }
  }
  return { busy, error, run };
}

function KeyField({ value, onChange, disabled, about }: { value: string; onChange: (typed: string) => void; disabled: boolean; about?: string }) {
  return (
    <label>
      <span>Recovery key</span>
      <input value={value} onChange={(e) => onChange(e.target.value)} autoComplete="off" spellCheck={false} disabled={disabled} />
      {about && <small className="muted">{about}</small>}
    </label>
  );
}

// -- Choosing them --------------------------------------------------------------

const NONE: HelpersScreen = {
  set: null,
  ended: false,
  lapsed: false,
  givesAt: null,
  changed: [],
  asked: [],
  handed: [],
  handedBy: [],
  ownServer: false,
  candidates: [],
  helping: [],
  finishing: false,
};
const helpersOf = (home: HomeScreen) => home.helpers ?? NONE;

const able = (set: NonNullable<HelpersScreen["set"]>) => set.friends.filter((f) => f.trouble !== "gone" && f.trouble !== "changed").length;
const TROUBLE = {
  unverified: "Not verified",
  changed: "Changed their keys: can't help until you verify them and choose again",
  runs: "Runs your server",
  gone: "No longer your friend: can't help",
} as const;

export function HelpersSetting({ screen, home, onDistrust }: { screen: Screen; home: HomeScreen; onDistrust: () => void }) {
  const [open, setOpen] = useState<"choose" | { of: string; slot: number | null; name: string | null } | null>(null);
  const { set } = helpersOf(home);
  const { busy, error, run } = useTry();
  const leaving = !!set && (set.dropsAt !== null || set.friends.some((f) => f.dropsAt !== null));
  return (
    <>
      <Setting
        name="Friends who can get you back in"
        about={
          set
            ? `${set.needed} of these ${set.friends.length} together can give you your account back.`
            : "For when you lose your password, your devices and your recovery key. Most of the friends you choose must agree."
        }
      >
        <button type="button" aria-label={set ? "Choose again who can get you back in…" : "Choose friends who can get you back in…"} onClick={() => setOpen("choose")}>
          {set ? "Choose again…" : "Choose…"}
        </button>
      </Setting>
      {set && (
        // Seldom needed, but for a friend of whom there is something to say.
        <details open={leaving || set.friends.some((f) => f.trouble && f.trouble !== "unverified") || undefined}>
          <summary>{new Intl.ListFormat("en").format(set.friends.map((f) => f.name))}</summary>
          <ul className="people" aria-label="Friends who can get you back in">
            {set.friends.map((f) => (
              <li key={f.identity || f.slot}>
                <span className="who">
                  <strong>{f.name}</strong>
                  {f.trouble && f.trouble !== "unverified" && (
                    <small className="muted">
                      {TROUBLE[f.trouble]}
                      {f.trouble === "runs" && ", and still counts until you choose again"}
                    </small>
                  )}
                  {(f.dropsAt ?? set.dropsAt) !== null && <small className="muted">Goes on {day((f.dropsAt ?? set.dropsAt)!)}</small>}
                </span>
                <button type="button" aria-label={`Remove ${f.name} from those who can get you back in…`} onClick={() => setOpen({ of: set.of, slot: f.slot, name: f.name })}>
                  Remove…
                </button>
              </li>
            ))}
          </ul>
          <button type="button" onClick={() => setOpen({ of: set.of, slot: null, name: null })}>
            Remove all…
          </button>
        </details>
      )}
      {leaving && (
        <div className="row">
          <button type="button" disabled={busy} onClick={() => void run(() => tell({ do: "undo" }))}>
            Keep them
          </button>
        </div>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      {open === "choose" && <ChooseHelpers screen={screen} home={home} onClose={() => setOpen(null)} />}
      {set && open !== null && open !== "choose" && (
        <DropHelper
          screen={screen}
          {...open}
          onDistrust={onDistrust}
          onClose={() => setOpen(null)}
        />
      )}
    </>
  );
}

/// `recovery`: as just typed in the change that ended the last ones.
export function ChooseHelpers({ screen, home, recovery: given = "", onClose }: { screen: Screen; home: HomeScreen; recovery?: string; onClose: () => void }) {
  const { candidates, ownServer } = helpersOf(home);
  const [chosen, setChosen] = useState<string[]>([]);
  const [alone, setAlone] = useState(false);
  const [recovery, setRecovery] = useState(given);
  const { busy, error, run } = useTry();
  const host = hostOf(home.address);
  const least = ownServer && alone ? 3 : 4;
  const keyHere = screen.recoveryState === "plain";
  const able = candidates.filter((f) => !f.trouble).length;
  const shared = chosen.length < least ? null : sharedHome(candidates.filter((f) => chosen.includes(f.identity)).map((f) => f.address));
  const toggle = (identity: string, on: boolean) => setChosen(on ? [...chosen, identity] : chosen.filter((c) => c !== identity));
  return (
    <Dialog title="Friends who can get you back in" onClose={onClose} start="dialog">
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => {
            await tell({ do: "choose", friends: chosen, recovery, alone });
            onClose();
            say("Your friends can now get you back in. Tell them, so they know you may call.");
          });
        }}
      >
        <p>If you lose everything, call them. When most of them agree, you get your account back after 7 days.</p>
        <Notice kind="warning" still>
          Most of these friends together can take your account and read what it can read, if you don't stop it in those 7 days.{" "}
          <strong>Don't choose anyone who runs {host}.</strong>
        </Notice>
        <details>
          <summary>More about the risks</summary>
          <ul>
            <li>Together with whoever runs {host}, most of these friends can take your account at once.</li>
            <li>
              If you ask for your account on the website of {host}, whoever runs it can take it with a false page. Ask from the Moose app for
              a computer or Android if you can.
            </li>
            <li>
              Whoever runs a server that most of these friends use can act for them, if they use its website or have a password there that can
              be guessed.
            </li>
            <li>
              A stolen phone that is still signed in can stop your friends from helping. It can also remove them after 7 days, if you're
              signed in nowhere else.
            </li>
            <li>Friends whose app or server has a version before 0.16 can't help until it is updated.</li>
          </ul>
        </details>
        {ownServer && (
          <label className="toggle">
            <input type="checkbox" checked={alone} disabled={busy} onChange={(e) => setAlone(e.target.checked)} />
            <span>
              Only I have access to this server
              <small className="muted"> Then 3 friends are enough. Not if a company or a friend can sign in to it.</small>
            </span>
          </label>
        )}
        {able < least && <p>You need {least} friends you verified. Open a friend's profile and choose “Verify…”, together with them.</p>}
        {candidates.length > 0 && (
          <fieldset className="switches">
            <legend>{least === 3 ? "Choose 3 to 5" : "Choose 4 or 5"}</legend>
            {candidates.map((f) => (
              <label key={f.identity} className="toggle">
                <input
                  type="checkbox"
                  checked={chosen.includes(f.identity)}
                  disabled={busy || !!f.trouble || (chosen.length >= 5 && !chosen.includes(f.identity))}
                  onChange={(e) => toggle(f.identity, e.target.checked)}
                />
                <span>
                  {f.name}
                  <small className="muted">
                    {" "}
                    {f.gave && "Said yes when a new device asked for your account. "}
                    {f.trouble === "changed" ? "Changed their keys: verify them again" : f.trouble ? TROUBLE[f.trouble] : hostOf(f.address) === host ? `Also on ${host}` : f.address}
                  </small>
                </span>
              </label>
            ))}
          </fieldset>
        )}
        {chosen.length >= least && (
          <p role="status">
            {majorityOf(chosen.length)} of these {chosen.length} must agree.
          </p>
        )}
        {shared && (
          <Notice kind="warning">
            Most of them use {shared}. Whoever runs it may be able to act for them. Friends on other servers make this safer, if you have any.
          </Notice>
        )}
        {!keyHere && <KeyField value={recovery} onChange={setRecovery} disabled={busy} />}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Choose" busy={busy && "Choosing…"} disabled={chosen.length < least || (!keyHere && !recovery.trim())} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// Asks why, as someone distrusted may have worked with whoever runs the
/// server: only new keys end what they have. `of`: the choice they are of.
function DropHelper({ screen, of, name, slot, onDistrust, onClose }: { screen: Screen; of: string; name: string | null; slot: number | null; onDistrust: () => void; onClose: () => void }) {
  const [distrust, setDistrust] = useState(false);
  const [recovery, setRecovery] = useState("");
  const { busy, error, run } = useTry();
  const keyHere = screen.recoveryState === "plain";
  const now = keyHere || !!recovery.trim();
  return (
    <Dialog title={name ? `Remove ${name}?` : "Remove all of them?"} onClose={onClose} start="dialog">
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          if (distrust) {
            onClose();
            return onDistrust();
          }
          void run(async () => {
            await tell({ do: "drop", set: of, slot, recovery: now ? recovery : null });
            onClose();
          });
        }}
      >
        <fieldset className="choice stack">
          <legend>Why?</legend>
          <label>
            <input type="radio" name="why" checked={!distrust} onChange={() => setDistrust(false)} />
            <span>I'd rather have someone else, or nobody</span>
          </label>
          <label>
            <input type="radio" name="why" checked={distrust} onChange={() => setDistrust(true)} />
            <span>I don't trust {name ? "them" : "one of them"} any more</span>
          </label>
        </fieldset>
        {distrust ? (
          <p>
            Then make a new recovery key and change your keys next. Only that surely ends what they have. It ends it for all of these
            friends, so choose again afterwards.
          </p>
        ) : (
          <>
            {name && <p className="muted">If too few are left, all of them go.</p>}
            {!keyHere && (
              <KeyField value={recovery} onChange={setRecovery} disabled={busy} about="With it they go at once. Without it they go after 7 days." />
            )}
          </>
        )}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action={distrust ? "Go on" : "Remove"} danger={!distrust} busy={busy && "Removing…"} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

// -- Helping one of them ----------------------------------------------------------

/// The button that opens `HelpThem`, for a friend's profile and list entry.
export function HelpSetting({ hex, home }: { hex: string; home: HomeScreen }) {
  const [open, setOpen] = useState(false);
  const friend = home.friends.find((f) => f.hex === hex);
  if (!friend) return null;
  return (
    <>
      <Setting name="Locked out" about={`If ${friend.name} chose you for this, you can help them get back in.`}>
        <button type="button" onClick={() => setOpen(true)}>
          Help them get back in…
        </button>
      </Setting>
      {open && <HelpThem friend={friend} home={home} onClose={() => setOpen(false)} />}
    </>
  );
}

export function HelpThem({ friend, home, onClose }: { friend: Friend; home: HomeScreen; onClose: () => void }) {
  // Their keys may change while this is open.
  const now = (is: (f: Friend) => boolean) => home.friends.find(is);
  const { name, identity } = now((f) => f.identity === friend.identity) ?? now((f) => f.address === friend.address) ?? friend;
  const helping = helpersOf(home).helping.find((h) => h.identity === identity);
  const [step, setStep] = useState<"how" | "wrote" | "code" | "unsure" | "done">("how");
  /// What the chat with them says of it: whether they wrote (null: it can't
  /// be read), and when it was looked at.
  const [chat, setChat] = useState<{ wrote: boolean | null; at: number }>({ wrote: false, at: 0 });
  const [code, setCode] = useState("");
  const [told, setTold] = useState(true);
  /// Their earlier request ended, and they asked again.
  const [anew, setAnew] = useState(false);
  const { busy, error, run } = useTry();
  const title = `Help ${name} get back in`;
  // Once: their keys may be new since this device last asked.
  useEffect(() => void tell({ do: "open", friend: friend.identity }).catch((e: unknown) => console.warn("moose: a friend's keys weren't looked at:", e)), []);

  const yes = async (knows: number | null) => {
    const answer = await tell<{ told: boolean }>({ do: "yes", friend: identity, code, knows });
    setTold(answer.told);
    setStep("done");
  };
  if (step === "done" || (helping && !anew)) {
    return (
      <Dialog title={title} onClose={onClose} start="dialog">
        <div className="stack">
          <p role="status">
            You said that it's {name}. Nothing happens before {day(helping?.givesAt ?? Date.now() + 7 * DAY_MS)}. After that, open the app
            once, and it does the rest. If something is unclear by then, it asks you first.
          </p>
          {helping && helping.givesAt >= helping.endsAt && (
            <Notice kind="warning">
              That is too late: their code ends on {day(helping.endsAt)}. Ask {name} to press “Stop asking”, start again and read you the new
              code.
            </Notice>
          )}
          {!told && <p>The app couldn't write to {name} yet, so tell them some other way that somebody asked.</p>}
          <p className="muted">
            If you have any doubt until then, take it back. To be sure, also call {name}, or tell the other friends who may be helping.
          </p>
          {step !== "done" && (
            <button type="button" className="link" disabled={busy} onClick={() => setAnew(true)}>
              {name} has a new code
            </button>
          )}
          {error && <Notice kind="error">{error}</Notice>}
          <FormEnd
            action="Done"
            onAction={onClose}
            cancel="Take it back"
            busy={busy && "…"}
            onCancel={() =>
              void run(async () => {
                await tell({ do: "no", friend: identity });
                onClose();
              })
            }
          />
        </div>
      </Dialog>
    );
  }
  if (step === "how") {
    return (
      <Dialog title={title} onClose={onClose} start="dialog">
        <div className="stack">
          <p>
            Do this only when {name} asked you in person or on a call. Never for a written message. How did {name} ask you?
          </p>
          <button type="button" className="wide" onClick={() => setStep("code")}>
            We met
          </button>
          <button type="button" className="wide" onClick={() => setStep("code")}>
            We talked, and I knew their voice
          </button>
          <button type="button" className="wide" onClick={() => setStep("wrote")}>
            They wrote to me
          </button>
        </div>
      </Dialog>
    );
  }
  if (step === "wrote") {
    return (
      <Dialog title={title} onClose={onClose} start="dialog">
        <div className="stack">
          <Notice kind="warning">
            Then don't help yet. Anyone who has {name}'s phone, or poses as {name}, can write that. Call {name} on a number you know, or
            meet.
          </Notice>
          <FormEnd action="OK" onAction={onClose} />
        </div>
      </Dialog>
    );
  }
  if (step === "unsure") {
    return (
      <Dialog title={title} onClose={onClose} start="dialog">
        <div className="stack">
          <Notice kind="warning">
            {chat.wrote
              ? `${name}'s account wrote to you after this began. Someone who can write to you isn't locked out, so somebody may be posing as ${name}.`
              : `The app can't read your chat with ${name} now. ${name} may have written there that it isn't them. Help only if you're sure.`}
          </Notice>
          {error && <Notice kind="error">{error}</Notice>}
          <FormEnd action="Help all the same" danger busy={busy && "Helping…"} cancel="Don't help" onCancel={onClose} onAction={() => void run(() => yes(chat.wrote ? chat.at : null))} />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title={title} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => {
            const said = await tell<typeof chat>({ do: "look", friend: identity, code });
            setChat(said);
            if (said.wrote === false) await yes(null);
            else setStep("unsure");
          });
        }}
      >
        <p>{name}'s new device shows a code. Have {name} open that page and read it to you, and type it here.</p>
        <label>
          <span>Code</span>
          <input
            value={code}
            onChange={(e) => setCode(e.target.value)}
            placeholder="XXXX-XXXX-XXXX-XXXX-XXXX-XXXX"
            autoComplete="off"
            autoCapitalize="characters"
            spellCheck={false}
            disabled={busy}
            data-autofocus
          />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action={`It's ${name}`} busy={busy && "Looking…"} disabled={!code.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

// -- Asking for an account ----------------------------------------------------------

/// On a device without the account: the code for the friends, what came of it,
/// and the new password at the end.
export function AskFriends({ name: given, fixed, onDone, onBack, onStopped }: { name: string; fixed: boolean; onDone: () => void; onBack: () => void; onStopped: (e: unknown) => boolean }) {
  const [name, setName] = useState(given);
  const [password, setPassword] = useState("");
  const [asking, setAsking] = useState<Asking | null>(null);
  const { busy, error, run } = useTry();
  useEffect(() => {
    const look = () => void tell<Asking | null>({ do: "asking" }).then(setAsking, (e: unknown) => console.warn("moose: what the friends said wasn't read:", e));
    look();
    const timer = setInterval(look, 60_000);
    return () => clearInterval(timer);
  }, []);
  const stop = () => run(async () => void (await tell({ do: "forget" }), setAsking(null)));
  /// The ways out, on every page of this.
  const leave = (
    <button type="button" className="link" onClick={onBack} disabled={busy}>
      Sign in another way
    </button>
  );
  const stopAsking = (
    <button
      type="button"
      className="link"
      disabled={busy}
      onClick={() =>
        void (async () => {
          const about = "The code is worth nothing then, and what your friends said is gone. You can ask again with a new code, also for another account.";
          if (await ask({ title: "Stop asking your friends?", about, act: "Stop asking", keep: "Go on" })) await stop();
        })()
      }
    >
      Stop asking
    </button>
  );

  if (!asking) {
    return (
      <form
        className="stack sign-in"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => setAsking(await tell<Asking | null>({ do: "ask", name })));
        }}
      >
        <p>If you chose friends for this before, they can give you your account back. It takes at least 7 days.</p>
        {!inApp && (
          <p>
            Do you have the Moose app for a computer or Android? Then ask from there. On a website, whoever runs it could show you a false
            code and take your account.
          </p>
        )}
        <KeepsAsking />
        <label>
          <span>Your name here</span>
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={`you@${location.hostname}`}
            autoComplete="username"
            readOnly={fixed}
            disabled={busy}
          />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <button className="primary" type="submit" disabled={busy || !name.trim()}>
          Ask your friends
        </button>
        {leave}
      </form>
    );
  }
  if (asking.ended) {
    return (
      <div className="stack sign-in">
        <Notice kind="warning" still>
          {asking.isFalse
            ? `The app stopped this: again and again, what ${location.hostname} passed on wasn't from friends you told the code. Whoever runs it may be trying to give you a false account. Tell your friends that.`
            : "This has ended: one of your devices stopped it, somebody signed in, or 30 days went by."}
        </Notice>
        {error && <Notice kind="error">{error}</Notice>}
        <button type="button" className="primary" disabled={busy} onClick={() => void stop()}>
          Start again
        </button>
        {leave}
      </div>
    );
  }
  if (asking.given) {
    const take = async (e: FormEvent) => {
      e.preventDefault();
      await run(async () => {
        try {
          if (await takeBack(password)) return onDone();
          setAsking(await tell<Asking | null>({ do: "asking" }));
        } catch (problem) {
          if (!onStopped(problem)) throw problem;
        }
      });
    };
    return (
      <form className="stack sign-in" onSubmit={(e) => void take(e)}>
        <p role="status">Your friends agreed. Choose a new password for {asking.address}. Every other device of yours is signed out.</p>
        <label>
          <span>New password</span>
          <input
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            placeholder="At least 12 characters"
            autoComplete="new-password"
            aria-describedby="given-password-hint"
            disabled={busy}
          />
          <PasswordHint id="given-password-hint" password={password} names={[asking.address]} />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <button className="primary" type="submit" disabled={busy || !password}>
          {busy ? "Getting your account back…" : "Get my account back"}
        </button>
        {leave}
        {stopAsking}
      </form>
    );
  }
  return (
    <div className="stack sign-in">
      {asking.failed && (
        <Notice kind="warning" still>
          {asking.bad > 0
            ? `What ${asking.bad === 1 ? "one of your friends" : `${asking.bad} of your friends`} sent doesn't fit your code, and what the others sent isn't enough. Ask one more friend, or press “Stop asking”, ask again and read all of them the new code.`
            : asking.differ
            ? "Your friends know you by different keys, so the app can't tell which account is yours. Ask one more of them, and have them compare your safety number with each other."
            : "What your friends passed on doesn't open your account. Ask one more of them, or start again: press “Stop asking” and read all of them the new code."}
        </Notice>
      )}
      <p>
        Call or meet the friends you chose for {asking.address}, and read them this code. Don't write it to them: they won't help for a
        message.
      </p>
      <p className="safety-number" aria-label="Your code">
        {asking.code}
      </p>
      <p role="status">
        {asking.trouble !== null
          ? `${asking.trouble} Your request goes on, and the code stays the same.`
          : asking.yes === 0
            ? "Nobody has said yes yet."
            : asking.failed
              ? `${asking.yes} ${asking.yes === 1 ? "friend" : "friends"} said yes so far.`
            : `${asking.yes} of the ${asking.needed} you need said yes.${asking.readyAt ? ` You get your account on ${day(asking.readyAt)} at the soonest.` : ""}`}
      </p>
      {asking.yes === 0 && asking.trouble === null && (
        <p className="muted">Do friends hear that no device asks with this code? Press “Stop asking”, then ask again.</p>
      )}
      <p className="muted">
        They open your profile and choose “Help them get back in”. Have this page open while you call. You can close it in between: the code
        stays the same.
      </p>
      <KeepsAsking asked />
      {error && <Notice kind="error">{error}</Notice>}
      {leave}
      {stopAsking}
    </div>
  );
}

// -- The account, back ------------------------------------------------------------

/// What follows once it is back, wherever the page was by then: the new
/// recovery key, then choosing friends again.
let next: "key" | "choose" | null = null;
const watching = new Set<() => void>();
function goOn(step: typeof next) {
  next = step;
  for (const look of watching) look();
}

/// Answers whether the account is here; what is left of it goes on in the app.
async function takeBack(password: string): Promise<boolean> {
  const { done, failed } = await tell<{ done: boolean; failed?: true }>({ do: "take", password });
  if (done) goOn("key");
  return !failed;
}

/// Somebody may have the recovery key: a new one, then new keys.
function NewKeys({ screen, canAsk, onClose }: { screen: Screen; canAsk: boolean; onClose: () => void }) {
  // Many who chose friends did so because they keep no recovery key.
  const [step, setStep] = useState<"have" | "lost" | "make" | "save" | "keys">(screen.recoveryState === "held" ? "have" : "make");
  if (step === "have") {
    return (
      <Dialog title="New recovery key" onClose={onClose} start="dialog">
        <div className="stack">
          <p>You need the recovery key you have now to make a new one. Do you have it?</p>
          <FormEnd action="I have it" onAction={() => setStep("make")} cancel="I don't have it" onCancel={() => setStep("lost")} />
        </div>
      </Dialog>
    );
  }
  if (step === "lost") {
    return (
      <Dialog title="Without your recovery key" onClose={onClose} start="dialog">
        <div className="stack">
          <p>Nobody can replace it without having it, not even you. Until it is replaced, whoever has it can sign in as you.</p>
          <p>
            Look for it first: among your papers and files, and on your other devices under Settings › Privacy and security.
          </p>
          {canAsk ? (
            <p>
              If it's gone, ask your friends yourself. On a device where you aren't signed in, choose “Forgot your password?”, then “Ask your friends”, and
              call them. After 7 days you get your account back there, and the app makes a new recovery key and new keys at once.
            </p>
          ) : (
            <p>If it's gone, make a new account, and tell your friends and communities that this one may not be yours alone.</p>
          )}
          <p className="muted">Meanwhile, look under Settings › Privacy and security and remove every device you don't know.</p>
          <FormEnd action="OK" onAction={onClose} />
        </div>
      </Dialog>
    );
  }
  if (step === "make") return <NewRecoveryKey client={client} state={screen.recoveryState} onMade={() => setStep("save")} onClose={onClose} />;
  if (step === "save") return <SaveRecoveryKey screen={screen} onClose={() => setStep("keys")} />;
  return <ChangeKeys onClose={onClose} />;
}

function FinishBack({ home, onClose }: { home: HomeScreen; onClose: () => void }) {
  const [password, setPassword] = useState("");
  const { busy, error, run } = useTry();
  return (
    <Dialog title="Finish getting back in" onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => {
            await tell({ do: "finish", password });
            onClose();
            goOn("key");
          });
        }}
      >
        <p>Your account gets new keys, and every other device is signed out. Choose the password you sign in with from now on.</p>
        <label>
          <span>Password</span>
          <input
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            placeholder="At least 12 characters"
            autoComplete="new-password"
            aria-describedby="finish-password-hint"
            disabled={busy}
            data-autofocus
          />
          <PasswordHint id="finish-password-hint" password={password} names={[home.address]} />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Finish" busy={busy && "Finishing…"} disabled={!password} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

// -- What the app says by itself ------------------------------------------------------

const DOUBTS: Record<HelpDoubt, (name: string) => string> = {
  wrote: (name) => `${name}'s account wrote to you, though you're helping someone who says that ${name} is locked out. Call ${name} before you go on.`,
  untold: (name) => `You're helping ${name} get back in, but the app couldn't write to ${name} about it. Call ${name} before you go on.`,
  unread: (name) => `You're helping ${name} get back in, but the app can't read your chat with ${name}, who may have said that it isn't them. Call ${name} before you go on.`,
  lists: (name) => `You're helping ${name} get back in, but some of your lists are lost: you may have taken it back on another device. Call ${name} before you go on.`,
};

const seen = (ids: number[]) => client.request({ op: "noticesSeen", ids });

/// Once, in the app.
export function HelperNotices({ screen, home }: { screen: Screen; home: HomeScreen }) {
  const { set, ended, lapsed, givesAt, changed, asked, handed, handedBy, helping, finishing } = helpersOf(home);
  const step = useSyncExternalStore(
    (look) => {
      watching.add(look);
      return () => void watching.delete(look);
    },
    () => next,
  );
  const remove = {
    label: "Remove them",
    dialog: (close: () => void) => (
      <DropHelper screen={screen} of={set?.of ?? ""} name={null} slot={null} onDistrust={() => openSettings("keys")} onClose={close} />
    ),
  };
  const again = { label: "Choose again", dialog: (close: () => void) => <ChooseHelpers screen={screen} home={home} onClose={close} /> };
  useNotice(
    handed.length > 0 && {
      id: "friends-given",
      level: "act",
      name: "Your recovery key may be known",
      text: `${handedBy.length > 0 ? `${new Intl.ListFormat("en").format(handedBy)} said yes to a new device that asked for your account. It` : "A new device asked your friends for your account, and"} may have your recovery key now. Not you? Make a new recovery key, then change your keys.`,
      actions: [
        { label: "Make a new key", dialog: (close) => <NewKeys screen={screen} canAsk={!!set} onClose={close} /> },
        { label: "It was me", run: () => tell({ do: "gaveSeen" }).then(() => seen(handed)) },
      ],
    },
  );
  useNotice(
    givesAt !== null && {
      id: "friends-asked",
      level: "act",
      name: "Your account was asked for",
      text: `Friends of yours were asked to give your account to a new device. Not you? Stop it. Otherwise it can have your account from ${day(givesAt)}.`,
      actions: [{ label: "Stop it", run: () => tell({ do: "stop" }).then(() => seen(asked)) }],
      later: () => DAY_MS,
    },
  );
  useNotice(
    givesAt === null &&
      handed.length === 0 &&
      asked.length > 0 && {
        id: "friends-were-asked",
        level: "ask",
        name: "Your account was asked for",
        text: "Friends of yours were asked to give your account to a new device. That is over. If it wasn't you, tell your friends.",
        actions: [{ label: "OK", run: () => seen(asked) }],
      },
  );
  useNotice(
    finishing && {
      id: "friends-finish",
      level: "act",
      name: "Finish getting back in",
      text: "Your account is back, but a lost device can still use it. Finish now to sign out every other device.",
      actions: [{ label: "Finish", dialog: (close) => <FinishBack home={home} onClose={close} /> }],
    },
  );
  const goes = set && Math.min(set.dropsAt ?? Infinity, ...set.friends.map((f) => f.dropsAt ?? Infinity));
  useNotice(
    changed.length > 0 && {
      id: "friends-changed",
      level: "ask",
      name: "Who can get you back in",
      text:
        goes && goes < Infinity
          ? `Another device of yours is removing friends who can get you back in, on ${day(goes)}. Was this you?`
          : "Another device of yours changed which friends can get you back in. Was this you?",
      actions: [
        { label: "Yes", run: () => seen(changed) },
        {
          label: "No",
          run: async () => {
            if (goes && goes < Infinity) await tell({ do: "undo" });
            await seen(changed);
            openSettings("devices");
            say("Remove every device you don't know. If someone may have your recovery key, change your keys too.");
          },
        },
      ],
    },
  );
  useNotice(
    ended && {
      id: "friends-ended",
      level: "ask",
      name: "Who can get you back in",
      text: "The friends you chose can't get you back in any more: your keys, your recovery key or your address changed, or they were removed.",
      actions: [again, { label: "Not now", run: () => tell({ do: "endSeen" }) }],
    },
  );
  useNotice(
    lapsed && {
      id: "friends-lapsed",
      level: "act",
      name: "Who can get you back in",
      text: "You no longer own your server's community, so two friends are too few to guard your account. Choose at least 4.",
      actions: [again, remove],
      later: laterFor,
    },
  );
  const left = set ? able(set) : 0;
  const runs = set?.friends.filter((f) => f.trouble === "runs").map((f) => f.name) ?? [];
  useNotice(
    !!set &&
      !lapsed &&
      (left < set.needed + 1 || runs.length > 0) && {
        id: "friends-few",
        level: "ask",
        name: "Who can get you back in",
        text:
          left < set.needed + 1
            ? `${left} of the ${set.friends.length} friends who can get you back in can still help.${left < set.needed ? ` That's too few: ${set.needed} must agree. Choose again.` : ""}`
            : `${new Intl.ListFormat("en").format(runs)} can get you back in and now runs your server too. That still counts until you choose again.`,
        actions: [again, remove],
        later: laterFor,
      },
  );
  const wrote = helping.find((h) => h.doubt);
  useNotice(
    wrote && {
      id: `friends-wrote:${wrote.identity}`,
      level: "ask",
      name: `Helping ${wrote.name}`,
      text: DOUBTS[wrote.doubt!](wrote.name),
      actions: [
        { label: "Stop helping", run: () => tell({ do: "no", friend: wrote.identity }) },
        { label: "Go on", run: () => tell({ do: "sure", friend: wrote.identity, of: wrote.doubt! }) },
      ],
    },
  );
  if (step === "key" && screen.recoveryState !== "held") return <SaveRecoveryKey screen={screen} onClose={() => goOn("choose")} />;
  if (step && ended) return <ChooseHelpers screen={screen} home={home} onClose={() => goOn(null)} />;
  return (
    <>
      {helping.map((h) => !h.doubt && <Helping key={h.identity} {...h} />)}
    </>
  );
}

/// Stands until this account's part is handed out: on the page, if not over
/// the app.
function Helping({ identity, name, givesAt }: HelpersScreen["helping"][number]) {
  useNotice({
    id: `friends-helping:${identity}`,
    level: "ask",
    name: `Helping ${name}`,
    text: `You're helping ${name} get back in. Any doubt? Take it back before ${day(givesAt)}.`,
    actions: [{ label: "Take it back", run: () => tell({ do: "no", friend: identity }) }],
    later: () => 3 * DAY_MS,
  });
  return null;
}
