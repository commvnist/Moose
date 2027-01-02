// Making an account.

import {
  useEffect,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { flushSync } from "react-dom";
import { passwordProblem } from "../password";
import { NewPassword } from "../NewPassword";
import { WorkerError } from "../client";
import { client } from "../session";
import { Centered, Logo } from "../ui/Card";
import { Notice, orSay, wordsOf } from "../ui/Notice";
import { AddFirst } from "../HomeScreen";
import { INVITE_AGAIN_MS, isRefusedInvite, isToWait } from "../shared/refusal";
import { JoinInApp, OfferApp } from "../InApp";
import { suggestedName } from "../arrive";
import { useTypedName } from "../typedName";
import { platform } from "../platform";
import type { Admission } from "../shared/protocol";
import type { Route } from "./route";
import { SignedOut } from "./SignedOut";
import { SignIn } from "./SignInForms";

const { inApp } = platform;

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
  onChoose: (name: string | null) => void;
  disabled: boolean;
}) {
  const field = useRef<HTMLInputElement>(null);
  const choosing = wanted !== null;
  useEffect(() => {
    if (choosing) field.current?.select();
  }, [choosing]);
  /// What isn't a name as it stands is shown as the one it gives.
  const settle = () => {
    if (!wanted?.trim()) return onChoose(null);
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
          onChange={(e) => onChoose(e.target.value)}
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
      {!choosing && !disabled && (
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

/// What a new account here is made for: founding the community, or joining it
/// by invite.
type Making = (Route & { page: "claim" | "invite" }) | { page: "signup" };

export function Onboarding({ route, onDone }: { route: Making; onDone: () => void }) {
  const founding = route.page === "claim";
  const signingUp = route.page === "signup";
  const admission: Admission =
    route.page === "claim" ? { claimToken: route.token } : route.page === "invite" ? { inviteCode: route.code } : { open: true };
  const [preview, setPreview] = useState<{ name: string; member_count: number } | null>(null);
  /// `refused`: the server turned the invite itself down.
  const [previewError, setPreviewError] = useState<{ says: string; refused: boolean; waits: boolean } | null>(null);
  const [looking, setLooking] = useState(false);
  // Whether the setup link still works; null until the server said.
  const [linkWorks, setLinkWorks] = useState<boolean | null>(founding ? null : true);
  const [displayName, setDisplayName] = useTypedName(`join ${"code" in route ? route.code : "token" in route ? route.token : route.page}`, route.page === "invite" ? suggestedName : "");
  /// The name to sign in with: what the display name gives, the one the
  /// person chose instead, and the one the account got.
  const [given, setGiven] = useState("");
  const [chosen, setChosen] = useState<string | null>(null);
  const [communityName, setCommunityName] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const checking = useRef(false);
  const [error, setError] = useState<string | null>(null);
  function lookUp(inviteCode: string) {
    setLooking(true);
    client
      .request<{ name: string; member_count: number }>({ op: "preview", inviteCode })
      .then(
        (p) => {
          setPreviewError(null);
          setPreview(p);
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
  }, [route]);
  useEffect(() => {
    if (!previewError?.waits || route.page !== "invite") return;
    const timer = setTimeout(() => lookUp(route.code), INVITE_AGAIN_MS);
    return () => clearTimeout(timer);
  }, [previewError]);

  const name = displayName.trim();
  const community = communityName.trim();
  const ready = name.length > 0 && (!founding || community.length > 0);
  useEffect(() => {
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
  }, [name]);

  /// The account is made, under the name `got`.
  function made(got: string) {
    if (got !== (chosen ?? given)) offerToKeep(got, password);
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

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!ready || checking.current) return;
    setError(null);
    const extra = { ...(founding ? { communityName: community } : {}), ...(chosen?.trim() ? { name: chosen.trim() } : {}) };
    // At once, but for the list it is checked against, which may take a while.
    checking.current = true;
    const slow = setTimeout(() => setBusy(true), 300);
    const problem = await passwordProblem(password, [name, chosen ?? ""]).catch(wordsOf);
    clearTimeout(slow);
    checking.current = false;
    if (problem) {
      setBusy(false);
      setError(problem);
      return;
    }
    setBusy(true);
    try {
      made(await client.request<string>({ op: "passwordRegister", displayName: name, admission, password, ...extra }));
    } catch (e) {
      if (linkSpent(e)) return;
      setBusy(false);
      setError((e as Error).message);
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

  return (
    <SignedOut>
      <Logo />
      {founding ? (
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
      {!busy && <AddFirst link={!signingUp} />}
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
        {(given || chosen !== null) && (
          <SignInName shown={given} wanted={chosen} onChoose={setChosen} disabled={busy} />
        )}
        <NewPassword label="Choose a password" hint="new-password-hint" value={password} onChange={setPassword} names={[name, chosen ?? ""]} disabled={busy}>
          <small className="muted">It unlocks your account on other devices; nobody else can see it, not even the server.</small>
        </NewPassword>
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <button className="primary" type="submit" disabled={!ready || busy}>
          {busy
            ? "Setting things up…"
            : founding
              ? "Create community"
              : signingUp
                ? "Create account"
                : `Join${preview ? ` ${preview.name}` : ""}`}
        </button>
      </form>
      <p className="fine">
        Your account lives on <strong>{location.hostname}</strong>. Messages are end-to-end encrypted.
      </p>
      {route.page === "invite" && !busy && <AccountHere code={route.code} onSignedIn={onDone} />}
      {route.page === "invite" && !busy && !inApp && <OfferApp code={route.code} />}
    </SignedOut>
  );
}

/// For people who have an account here already.
function AccountHere({ code, onSignedIn }: { code: string; onSignedIn: () => void }) {
  const [open, setOpen] = useState(false);
  if (!open) {
    return (
      <button type="button" className="link" onClick={() => setOpen(true)}>
        Already have an account here?
      </button>
    );
  }
  return (
    <div className="stack elsewhere">
      <p className="muted">Sign in, and you'll join right after.</p>
      <SignIn inviteCode={code} onDone={onSignedIn} />
      {!inApp && <JoinInApp code={code} />}
    </div>
  );
}
