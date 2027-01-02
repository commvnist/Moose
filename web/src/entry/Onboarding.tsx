// Making an account, or moving one here.

import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { flushSync } from "react-dom";
import { APP } from "../shared/name";
import { passwordProblem } from "../password";
import { NewPassword } from "../NewPassword";
import { WorkerError } from "../client";
import { client } from "../session";
import { Centered, Logo } from "../ui/Card";
import { FormEnd } from "../ui/FormEnd";
import { Notice, orSay, wordsOf } from "../ui/Notice";
import { Cancelled, NoPrf, makePasskey, passkeysLikely } from "../passkey";
import { AddFirst } from "../HomeScreen";
import { INVITE_AGAIN_MS, isRefusedInvite, isToWait } from "../shared/refusal";
import { domainOf, isServer, joinLink, serverName } from "../shared/links";
import { JoinInApp, OfferApp, doorTo } from "../InApp";
import { suggestedName } from "../arrive";
import { useTypedName } from "../typedName";
import { platform } from "../platform";
import type { Admission } from "../shared/protocol";
import type { Route } from "./route";
import { SignedOut } from "./SignedOut";
import { useMoveTries, isUnknown, signInAs, SAY_MOVED } from "./accountMoves";
import { SignIn } from "./SignInForms";
import { INPUTS } from "../inputs";

const { inApp } = platform;

const wasReloaded = () => (performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined)?.type === "reload";

type Stage =
  | { step: "form" }
  | { step: "passkey" }
  | { step: "working" }
  | { step: "password"; reason: string };

/// The name a new account signs in with, which fills itself in: `wanted`, the
/// one the person chose, or else `shown`, the one they'd get. A field, so that
/// a password manager keeps it with the password.
function SignInName({
  shown,
  wanted,
  onChoose,
  disabled,
}: {
  shown: string;
  wanted: string | null;
  /// Missing where it can't be chosen.
  onChoose?: (name: string | null) => void;
  disabled: boolean;
}) {
  const field = useRef<HTMLInputElement>(null);
  const choosing = wanted !== null;
  useEffect(() => {
    if (choosing) field.current?.select();
  }, [choosing]);
  /// What isn't a name as it stands is shown as the one it gives.
  const settle = () => {
    if (!wanted?.trim()) return onChoose?.(null);
    orSay(client.request<string>({ op: "userName", typed: wanted.trim() }).then(onChoose));
  };
  return (
    <div className={choosing ? "sign-in-name choosing" : "sign-in-name"}>
      <label>
        <span>You'll sign in as</span>
        <input
          ref={field}
          name="username"
          value={wanted ?? shown}
          size={Math.max(shown.length, 1)}
          onChange={(e) => onChoose?.(e.target.value)}
          onBlur={settle}
          readOnly={!choosing}
          tabIndex={choosing ? undefined : -1}
          maxLength={64}
          autoComplete="username"
          autoCapitalize="none"
          spellCheck={false}
          disabled={disabled}
        />
      </label>
      {!choosing && onChoose && !disabled && (
        <button type="button" className="link" aria-label="Change the name you sign in with" onClick={() => onChoose(shown)}>
          Change
        </button>
      )}
    </div>
  );
}

/// Has the browser offer to keep `name` with `password`, for a name that isn't
/// the one its form was sent with. Only Chromium can be asked.
function offerToKeep(name: string, password: string) {
  const { PasswordCredential } = window as { PasswordCredential?: new (of: { id: string; password: string }) => Credential };
  if (!PasswordCredential) return;
  void navigator.credentials.store(new PasswordCredential({ id: name, password })).catch(() => undefined);
}

/// What a new account here is made for: founding the community, joining
/// it by invite, or moving an account (`address`, now at `from`) here.
type Making =
  | (Route & { page: "claim" | "invite" })
  | { page: "signup" }
  | { page: "moving"; address: string; from: string };

export function Onboarding({ route, onDone }: { route: Making; onDone: () => void }) {
  const founding = route.page === "claim";
  const signingUp = route.page === "signup";
  const moving = route.page === "moving" ? route : null;
  const admission: Admission =
    route.page === "claim"
      ? { claimToken: route.token }
      : route.page === "invite"
        ? { inviteCode: route.code }
        : route.page === "signup"
          ? { open: true }
          : { move: true };
  const [preview, setPreview] = useState<{ name: string; member_count: number } | null>(null);
  /// `refused`: the server turned the invite itself down.
  const [previewError, setPreviewError] = useState<{ says: string; refused: boolean; waits: boolean } | null>(null);
  const [looking, setLooking] = useState(false);
  // Whether the setup link still works; null until the server said.
  const [linkWorks, setLinkWorks] = useState<boolean | null>(founding ? null : true);
  const [displayName, setDisplayName] = useTypedName(`join ${"code" in route ? route.code : "token" in route ? route.token : route.page}`, route.page === "invite" ? suggestedName : "");
  /// The name to sign in with: what the display name gives, the one the
  /// person chose instead, and the one the account got.
  const [given, setGiven] = useState(moving ? moving.address.split("@")[0] : "");
  const [chosen, setChosen] = useState<string | null>(null);
  const [tries, lookAtTries] = useMoveTries(moving !== null);
  const [communityName, setCommunityName] = useState("");
  const [password, setPassword] = useState("");
  const [stage, setStage] = useState<Stage>({ step: "form" });
  const checking = useRef(false);
  const [error, setError] = useState<string | null>(null);
  // A password first, which works in every browser and app; a passkey
  // where this browser likely makes one, if the person picks it.
  const [usePassword, setUsePassword] = useState(true);
  const [passkeyOffered, setPasskeyOffered] = useState(false);

  function lookUp(inviteCode: string) {
    setLooking(true);
    client
      .request<{ name: string; member_count: number; movedTo?: string }>({ op: "preview", inviteCode })
      .then(
        (p) => {
          setPreviewError(null);
          // The community moved to another server: its account is made
          // there, by the same invite.
          if (p.movedTo) location.replace(p.movedTo);
          else setPreview(p);
        },
        (e: Error) => setPreviewError({ says: e.message, refused: isRefusedInvite(e), waits: isToWait(e) }),
      )
      .finally(() => setLooking(false));
  }

  useEffect(() => {
    if (route.page === "invite") lookUp(route.code);
    if (route.page === "claim") {
      client
        .request<boolean>({ op: "setupLinkWorks", token: route.token })
        .then(setLinkWorks, () => setLinkWorks(true));
    }
    void passkeysLikely().then(setPasskeyOffered);
  }, [route]);
  useEffect(() => {
    if (!previewError?.waits || route.page !== "invite") return;
    const timer = setTimeout(() => lookUp(route.code), INVITE_AGAIN_MS);
    return () => clearTimeout(timer);
  }, [previewError]);

  const name = displayName.trim();
  const community = communityName.trim();
  const ready = moving !== null || (name.length > 0 && (!founding || community.length > 0));
  useEffect(() => {
    if (moving) return;
    if (!name) {
      setGiven("");
      return;
    }
    let current = true;
    void client.request<string>({ op: "userName", typed: name }).then(
      (made) => {
        if (current) setGiven(made);
      },
      // The worker works it out again as the account is made.
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [name, moving !== null]);

  /// The account is made, under the name `got`.
  function made(got: string, password?: string) {
    if (password !== undefined && got !== (chosen ?? given)) offerToKeep(got, password);
    // In the field before it goes: some password managers read it then.
    flushSync(() => {
      setGiven(got);
      setChosen(null);
    });
    onDone();
  }

  /// Whether `error` says that the setup link was used or replaced since
  /// it was checked; the page then says so.
  function linkSpent(error: unknown): boolean {
    const spent = founding && error instanceof WorkerError && error.code === "NOT_PERMITTED";
    if (spent) setLinkWorks(false);
    return spent;
  }

  /// Where an account that moves here may have been made though no answer
  /// said so, at this try or an earlier one: what to do then.
  async function notMade(error: unknown): Promise<string | null> {
    if (!moving) return null;
    const said = (error as Error).message;
    const has = /already have an account here/.test(said);
    const maybe = error instanceof WorkerError && error.code === "MAYBE_MADE";
    const now = await lookAtTries(has ? given : undefined);
    platform.sayMoveMaking(has || maybe || now.length > 0 ? "unsure" : "failed");
    // Where this device can't keep any, only what the server said is left.
    const next = now.length > 0 ? ` close this window and ${signInAs(now)} ${SAY_MOVED}` : ` close this window and sign in at ${location.hostname}. ${SAY_MOVED}`;
    if (has) return `${isUnknown(now) ? "You already have an account here." : "Your account was made here, though no answer came."} Now${next}`;
    if (!maybe && isUnknown(now)) return null;
    return `${said} Your account may have been made here ${maybe ? "all the same" : "by an earlier try"}. ${/try again/i.test(said) ? "" : "Try again. "}If you then hear that it was,${next}`;
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!ready || checking.current) return;
    setError(null);
    const extra = { ...(founding ? { communityName: community } : {}), ...(chosen?.trim() ? { name: chosen.trim() } : {}) };
    if (usePassword || stage.step === "password") {
      // At once, but for the list it is checked against, which may take a while.
      checking.current = true;
      const slow = setTimeout(() => setStage({ step: "working" }), 300);
      const problem = await passwordProblem(password, [name, chosen ?? ""]).catch(wordsOf);
      clearTimeout(slow);
      checking.current = false;
      if (problem) {
        setStage(stage);
        setError(problem);
        return;
      }
      setStage({ step: "working" });
      try {
        made(await client.request<string>({ op: "passwordRegister", displayName: name, admission, password, ...extra }), password);
      } catch (e) {
        const said = await notMade(e);
        if (linkSpent(e)) return;
        setStage({ step: "password", reason: "" });
        setError(said ?? (e as Error).message);
      }
      return;
    }
    try {
      setStage({ step: "working" });
      const options = await client.request<Parameters<typeof makePasskey>[0]>({
        op: "passkeyStart",
        displayName: name,
        admission,
        ...extra,
      });
      setStage({ step: "passkey" });
      const passkey = await makePasskey(options);
      setStage({ step: "working" });
      made(await client.request<string>({ op: "passkeyFinish", ...passkey }));
    } catch (e) {
      const said = await notMade(e);
      if (linkSpent(e)) return;
      if (e instanceof NoPrf) {
        setUsePassword(true);
        setPasskeyOffered(false);
        setStage({ step: "password", reason: "Your browser's passkeys can't protect an encrypted account here." });
        if (said) setError(said);
      } else if (e instanceof Cancelled) {
        setStage({ step: "form" });
        setError(said ?? "The passkey prompt was closed. Try again, or use a password instead.");
      } else {
        setStage({ step: "form" });
        setError(said ?? (e instanceof WorkerError || e instanceof Error ? e.message : String(e)));
      }
    }
  }

  if (previewError) {
    return (
      <SignedOut>
        <Logo />
        <h1>{previewError.refused ? "This invite doesn't work" : "This invite can't be opened right now"}</h1>
        <p className="muted" role="status">
          {previewError.says}
        </p>
        {/* Said once: the server's reason may already say whom to ask. */}
        {previewError.refused && !/\bask\b/i.test(previewError.says) && <p className="muted">Ask whoever sent it for a new link.</p>}
        {!previewError.refused && route.page === "invite" && (
          <button type="button" className="primary" disabled={looking} onClick={() => lookUp(route.code)}>
            {looking ? "Trying…" : "Try again"}
          </button>
        )}
        {/* As for someone who comes back to the invite they once joined with. */}
        <h2>Already have an account at {location.hostname}?</h2>
        <SignIn onDone={onDone} />
      </SignedOut>
    );
  }

  if (linkWorks === null) {
    return (
      <Centered>
        <p className="muted">Checking the setup link…</p>
      </Centered>
    );
  }
  if (!linkWorks) {
    return (
      <SignedOut>
        <Logo />
        <h1>This setup link doesn't work</h1>
        <p className="muted">
          It was used already, a newer one replaced it, or it wasn't copied whole. Whoever runs this server gets a new
          one by running the install command again, as long as the server isn't set up.
        </p>
        <button className="primary" onClick={() => location.assign("/")}>
          Go to {location.hostname}
        </button>
      </SignedOut>
    );
  }

  const busy = stage.step === "working" || stage.step === "passkey";
  const passwordMode = usePassword || stage.step === "password";
  // A move has a window of its own.
  const Page = moving ? Centered : SignedOut;
  return (
    <Page>
      <Logo />
      {moving ? (
        <>
          <p className="eyebrow">Move your account</p>
          <h1>Make {location.hostname} your home</h1>
          <p className="muted">
            {moving.address} moves here from {new URL(moving.from).hostname}. Your friends, servers and conversations
            come along. Choose how you'll sign in here.
          </p>
        </>
      ) : founding ? (
        <>
          <h1>Set up your community</h1>
          <p className="muted">Name it and say who you are. You can change both later.</p>
        </>
      ) : signingUp ? (
        <>
          <h1>Create your account</h1>
          <p className="muted">
            Add friends by their address, and join communities with their invite links. You can change your name
            later.
          </p>
        </>
      ) : (
        <>
          <p className="eyebrow">You're invited to join</p>
          <h1>{preview ? preview.name : "…"}</h1>
          {preview && (
            <p className="muted">
              {preview.member_count} {preview.member_count === 1 ? "member" : "members"}
            </p>
          )}
        </>
      )}
      {!moving && !busy && <AddFirst link={!signingUp} />}
      <form onSubmit={submit} className="stack">
        {founding && (
          <label>
            <span>Community name</span>
            <input
              value={communityName}
              onChange={(e) => setCommunityName(e.target.value)}
              placeholder="e.g. Book club"
              maxLength={100}
              disabled={busy}
              autoFocus
            />
          </label>
        )}
        {!moving && (
        <label>
          <span>What should people call you?</span>
          <input
            value={displayName}
            onChange={(e) => setDisplayName(e.target.value)}
            placeholder="Your name"
            maxLength={64}
            disabled={busy}
            autoFocus={!founding}
            autoComplete="nickname"
          />
        </label>
        )}
        {(given || chosen !== null) && (
          <SignInName shown={tries?.find((t) => t.by !== "unknown")?.name ?? given} wanted={chosen} onChoose={moving ? undefined : setChosen} disabled={busy} />
        )}
        {passwordMode && (
          <>
            <NewPassword label="Choose a password" hint="new-password-hint" value={password} onChange={setPassword} names={[name, chosen ?? ""]} disabled={busy}>
              <small className="muted">
                {stage.step === "password" && stage.reason ? `${stage.reason} ` : ""}
                It unlocks your account on other devices; nobody else can see it, not even the server.
                {passkeyOffered && " A passkey is stronger still, and there's nothing to remember."}
              </small>
            </NewPassword>
          </>
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        {!error && !busy && !!tries?.length && (
          <Notice kind="warning" still>
            {isUnknown(tries)
              ? "When you tried this before, the server said that you already have an account here. Try again, or close this window and "
              : "When you tried this before, no answer came, so your account may have been made here already. Try again, or close this window and "}
            {signInAs(tries)} {SAY_MOVED}
          </Notice>
        )}
        <button className="primary" type="submit" disabled={!ready || busy}>
          {stage.step === "passkey"
            ? "Waiting for your passkey…"
            : stage.step === "working"
              ? "Setting things up…"
              : moving
                ? "Move here"
                : founding
                  ? "Create community"
                  : signingUp
                    ? "Create account"
                    : `Join${preview ? ` ${preview.name}` : ""}`}
        </button>
        {!passwordMode && !busy && (
          <button type="button" className="link" onClick={() => setUsePassword(true)}>
            Use a password instead
          </button>
        )}
        {passwordMode && passkeyOffered && !busy && (
          <button
            type="button"
            className="link"
            onClick={() => {
              setUsePassword(false);
              setStage({ step: "form" });
              setError(null);
            }}
          >
            Use a passkey instead
          </button>
        )}
      </form>
      {!passwordMode && <p className="fine">In the desktop app, choose “Use your passkey in the browser” to sign in.</p>}
      <p className="fine">
        Your account lives on <strong>{location.hostname}</strong>. Messages are end-to-end encrypted.
      </p>
      {route.page === "invite" && !busy && <ElsewhereAccount code={route.code} onSignedIn={onDone} />}
      {route.page === "invite" && !busy && !inApp && <OfferApp host={location.host} code={route.code} />}
    </Page>
  );
}

/// The page a move opens at the new home: it asks the account's page that
/// opened it for the identity, whose workers then talk directly, and makes
/// the account here. Any page can open this one and offer an identity it
/// knows, so nothing is taken before the person says that they came from
/// there.
export function MoveHere({ onDone }: { onDone: () => void }) {
  const [offer, setOffer] = useState<{ origin: string; port: MessagePort } | null>(null);
  const [account, setAccount] = useState<{ address: string; from: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  // One route for the form, whose effects run once per route.
  const making = useMemo<Making | null>(() => account && { page: "moving", ...account }, [account]);
  const [tries, lookAtTries] = useMoveTries(true);
  // The app hears how it stands from the first: it may know of an earlier try.
  // Once the account is here, only its own tries count.
  const unclear = tries && tries.length > 0;
  useEffect(() => {
    if (unclear !== null) platform.sayMoveMaking(unclear ? "unsure" : "failed");
  }, [unclear]);
  useEffect(() => {
    for (const name of INPUTS) addEventListener(name, platform.sayMoveUsed, { capture: true, passive: true });
    return () => {
      for (const name of INPUTS) removeEventListener(name, platform.sayMoveUsed, { capture: true });
    };
  }, []);
  useEffect(() => {
    const opener = window.opener as Window | null;
    if (!opener) {
      setError("Start a move from your account's page, under Settings › Account › Move home.");
      return;
    }
    const listener = (event: MessageEvent<{ type?: string }>) => {
      if (event.source !== opener || event.data?.type !== "moose-move" || !event.ports[0]) return;
      window.removeEventListener("message", listener);
      setOffer({ origin: event.origin, port: event.ports[0] });
    };
    window.addEventListener("message", listener);
    // Says only that this page is ready; the identity comes on a channel
    // the opener makes, sent to this origin alone.
    opener.postMessage({ type: "moose-move-ready" }, "*");
    return () => window.removeEventListener("message", listener);
  }, []);
  // The account's page gives its keys once: loaded anew, this one gets none.
  if (!offer && !account && wasReloaded()) {
    return (
      <Centered>
        <Logo />
        <h1>This move can't go on</h1>
        {tries?.length ? (
          <p>
            {isUnknown(tries)
              ? "When you tried this, the server said that you already have an account here. Close this window and "
              : "No answer came when you tried this, so your account may have been made here. To find out, close this window and "}
            {signInAs(tries)} If the server can't be reached, try again later. {SAY_MOVED}
          </p>
        ) : (
          <p className="muted">This page was loaded again. Close this window, then start the move again.</p>
        )}
      </Centered>
    );
  }
  if (error) {
    return (
      <Centered>
        <Logo />
        <h1>This move can't go on</h1>
        <p className="muted">{error}</p>
      </Centered>
    );
  }
  function take({ origin, port }: NonNullable<typeof offer>) {
    setOffer(null);
    client
      .request<{ address: string; from: string }>({ op: "moveTake", port, from: origin }, [port])
      .then(
        (its) => {
          setAccount(its);
          void lookAtTries();
        },
        (e: Error) => setError(e.message),
      );
  }
  function refuse({ port }: NonNullable<typeof offer>) {
    port.close();
    setOffer(null);
    setError("You stopped it, and nothing was taken. You can close this window.");
  }
  if (offer) {
    return (
      <Centered>
        <Logo />
        <h1>Did you just start this move?</h1>
        <p>
          <strong>{offer.origin}</strong> offers an account to move to {location.hostname}.
        </p>
        <p className="muted">
          Go on only if that is the address of your own server and you chose "Make this my home" there. Otherwise the account
          isn't yours, and someone else could read all you write with it.
        </p>
        <FormEnd action="Move it here" onAction={() => take(offer)} cancel="Stop" onCancel={() => refuse(offer)} />
      </Centered>
    );
  }
  if (!making) {
    return (
      <Centered>
        <p className="muted">Waiting for your account…</p>
      </Centered>
    );
  }
  return <Onboarding route={making} onDone={onDone} />;
}

/// For people with an account on another server: their own app, which
/// holds their keys, does the joining.
function ElsewhereAccount({ code, onSignedIn }: { code: string; onSignedIn: () => void }) {
  const [open, setOpen] = useState(false);
  const [here, setHere] = useState(false);
  const [address, setAddress] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  /// The domain no server answered at: a private one doesn't, so the person
  /// may go on.
  const [silent, setSilent] = useState<string | null>(null);
  if (!open) {
    return (
      <button type="button" className="link" onClick={() => setOpen(true)}>
        Already have a {APP} account?
      </button>
    );
  }
  if (here) {
    return (
      <div className="stack elsewhere">
        <p className="muted">Your account is on this server. Sign in, and you'll join right after.</p>
        <SignIn inviteCode={code} onDone={onSignedIn} />
      </div>
    );
  }
  async function go(event: FormEvent) {
    event.preventDefault();
    if (asking) return;
    setError(null);
    const domain = domainOf(address);
    if (!domain) {
      setError("Enter your address, like ada@chat.example.");
      return;
    }
    if (domain === location.hostname) {
      setHere(true);
      return;
    }
    if (domain !== silent) {
      setAsking(true);
      const found = await isServer(domain);
      setAsking(false);
      if (found !== "yes") {
        setSilent(domain);
        setError(
          found === "away"
            ? `${domain} can't be reached right now. Check your connection, then try again.`
            : `No Moose server answers at ${domain}. Your e-mail address doesn't work here. Your Moose address is your name, then your server: Settings › Account shows it. If ${domain} is your private server, go on.`,
        );
        return;
      }
    }
    void client.request<{ link: string; needsDoor: boolean }>({ op: "linkTo", host: location.host, path: "/" }).then(
      ({ link, needsDoor }) => {
        const door = doorTo(location.host, link, needsDoor);
        // The server took its door out of the address before this page had it.
        if (needsDoor && !door) {
          setError(`${serverName(location.host)} is private, so your own app needs the whole invite link. Copy it from where it was sent to you, then paste it in your app, under "Add a server".`);
          return;
        }
        location.assign(joinLink(domain, location.host, code, door));
      },
      (e: Error) => setError(e.message),
    );
  }
  return (
    <form onSubmit={(e) => void go(e)} className="stack elsewhere">
      <label>
        <span>Your Moose address</span>
        <input
          value={address}
          onChange={(e) => setAddress(e.target.value)}
          placeholder="you@your.server"
          autoComplete="username"
          autoFocus data-autofocus
        />
        <small className="muted">
          You'll join from your own server's page, with the account you already have.
        </small>
      </label>
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
      <button type="submit" disabled={asking}>
        {asking ? "Looking for it…" : silent !== null && silent === domainOf(address) ? "Go on anyway" : "Continue"}
      </button>
      {!inApp && <JoinInApp host={location.host} code={code} />}
    </form>
  );
}
