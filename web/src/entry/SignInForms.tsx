// Signing in: the ways to, and linking with a signed-in device.

import { useEffect, useState, type FormEvent } from "react";
import { APP } from "../shared/name";
import { WorkerError } from "../client";
import { client } from "../session";
import { CopyButton, useCopy } from "../ui/Copy";
import { useSeen } from "../ui/useSeen";
import { Notice, orSay, quietly } from "../ui/Notice";
import { AccountCodeField } from "../AccountCode";
import { ForgotPassword, ListsMissing, SignInRecovery } from "../SignIn";
import { useTypedName } from "../typedName";
import { useMoveTries, isUnknown, signInAs, SAY_MOVED } from "./accountMoves";

/// Signs this browser in to an account whose home is this server, by
/// name and password. From an invite page, `inviteCode`
/// joins that invite's community once signed in. `second` when the screen
/// has another main button.
/// `own` is the name of the account this device kept, to sign in to again;
/// empty where the account has another name now, which is asked for.
export function SignIn({
  onDone,
  inviteCode,
  second,
  own,
}: {
  onDone: () => void;
  inviteCode?: string;
  second?: boolean;
  own?: string;
}) {
  const [linkingHere, setLinkingHere] = useState(false);
  const [recovering, setRecovering] = useState(false);
  const [forgot, setForgot] = useState(false);
  const [name, setName] = useTypedName(own === undefined ? "sign-in" : null, own);
  const [secret, setSecret] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  /// What the server left out, where that stopped the sign-in.
  const [missing, setMissing] = useState<string | null>(null);
  // Signed in already, somebody has their account.
  const [tries, lookAtTries] = useMoveTries(own === undefined);
  const unclear = !!tries?.length && (
    <Notice
      kind="warning"
      still
      action={
        <button type="button" onClick={() => orSay(client.request({ op: "forgetMoveTries" }).then(() => lookAtTries()))}>
          Don't show again
        </button>
      }
    >
      {isUnknown(tries)
        ? "The server said that you already have an account here. To use it, "
        : "The account you were moving here may have been made, though no answer came. To find out, "}
      {signInAs(tries)} If the server can't be reached, try again later. {SAY_MOVED}
    </Notice>
  );
  const stopped = (e: unknown) => {
    if (!(e instanceof WorkerError && e.code === "LISTS_OLDER")) return false;
    setMissing(e.message);
    return true;
  };

  useEffect(() => {
    // A linked account whose sign-in didn't finish is offered again.
    client
      .request<{ address: string } | null>({ op: "linkKept" })
      .then((kept) => kept && setLinkingHere(true))
      .catch((e: Error) => console.warn("couldn't read a kept linked account", e));
  }, []);

  async function withPassword(event: FormEvent) {
    event.preventDefault();
    if (!name.trim() || !secret || (!own && !code.trim())) return;
    setError(null);
    setBusy("Signing in…");
    try {
      await client.request({ op: "signInPassword", name: name.trim(), password: secret, code, inviteCode });
      onDone();
    } catch (e) {
      setBusy(null);
      if (!stopped(e)) setError((e as Error).message);
    }
  }

  if (missing !== null) {
    const back = (error?: string) => {
      setMissing(null);
      setError(error ?? null);
    };
    return <ListsMissing about={missing} onDone={onDone} onBack={back} />;
  }
  if (linkingHere) {
    return <LinkHere inviteCode={inviteCode} onDone={onDone} onBack={() => setLinkingHere(false)} onStopped={stopped} />;
  }
  if (recovering) {
    return (
      <SignInRecovery
        name={name}
        fixed={!!own}
        inviteCode={inviteCode}
        onDone={onDone}
        onBack={() => {
          setRecovering(false);
          setForgot(false);
        }}
        onStopped={stopped}
      />
    );
  }
  if (forgot) {
    return <ForgotPassword onRecovery={() => setRecovering(true)} onBack={() => setForgot(false)} />;
  }
  return (
    <form onSubmit={withPassword} className="stack sign-in">
      {unclear}
      <label>
        <span>Your name here</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={`you@${location.hostname}`}
          autoComplete="username"
          readOnly={!!own}
          disabled={busy !== null}
        />
      </label>
      <label>
        <span>Password</span>
        <input
          type="password"
          value={secret}
          onChange={(e) => setSecret(e.target.value)}
          autoComplete="current-password"
          disabled={busy !== null}
        />
      </label>
      <AccountCodeField value={code} onChange={setCode} disabled={busy !== null} kept={!!own} />
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
      <button className={second ? "wide" : "primary"} type="submit" disabled={busy !== null || !name.trim() || !secret || (!own && !code.trim())}>
        {busy ?? "Sign in"}
      </button>
      {busy === null && (
        <>
          <button type="button" className="link" onClick={() => setLinkingHere(true)}>
            Use a signed-in device
          </button>
          <button type="button" className="link" onClick={() => setForgot(true)}>
            Forgot your password?
          </button>
        </>
      )}
    </form>
  );
}

/// Signs this browser in from a device that is: shows a link and its QR
/// code to open there, then the code to type there, then the account that
/// device sent, to confirm before signing in.
function LinkHere({
  inviteCode,
  onDone,
  onBack,
  onStopped,
}: {
  inviteCode?: string;
  onDone: () => void;
  onBack: () => void;
  onStopped: (e: unknown) => boolean;
}) {
  const [shown, setShown] = useState<{ link: string; qr: string } | null>(null);
  const [code, setCode] = useState<string | null>(null);
  const [account, setAccount] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const copying = useCopy(shown?.link ?? "", "link");
  const [attempt, setAttempt] = useState(0);
  // What asks about the account comes by itself, where a press may be on its
  // way to "Back": it takes none before it can have been seen.
  const seen = useSeen(account);
  useEffect(() => {
    let live = true;
    setShown(null);
    setCode(null);
    setAccount(null);
    setError(null);
    (async () => {
      const kept = await client.request<{ address: string } | null>({ op: "linkKept" });
      if (!live) return;
      if (kept) {
        setAccount(kept.address);
        return;
      }
      const started = await client.request<{ link: string; qr: string }>({ op: "linkStart" });
      if (!live) return;
      setShown(started);
      const matched = await client.request<{ code: string }>({ op: "linkCode" });
      if (!live) return;
      setCode(matched.code);
      const sent = await client.request<{ address: string }>({ op: "linkFinish" });
      if (live) setAccount(sent.address);
    })().catch((e: Error) => {
      if (live) setError(e.message);
    });
    return () => {
      live = false;
      quietly(client.request({ op: "linkCancel" }));
    };
  }, [attempt]);

  async function use() {
    setError(null);
    setBusy(true);
    try {
      await client.request({ op: "linkUse", address: account!, inviteCode });
      onDone();
    } catch (e) {
      if (onStopped(e)) return;
      setBusy(false);
      setError((e as Error).message);
      if (e instanceof WorkerError && e.code === "LINK_ENDED") setAccount(null);
    }
  }

  async function decline() {
    setBusy(true);
    await client.request({ op: "linkDecline" }).catch(() => undefined);
    setBusy(false);
    setAttempt((n) => n + 1);
  }

  return (
    <div className="stack sign-in">
      {account ? (
        <>
          <p>
            Your other device sent the account <strong>{account}</strong>. Sign in to it here?
          </p>
          <p className="muted">
            Only if it is yours: someone who saw this device's link could send an account of theirs.
          </p>
          {error && (
            <Notice kind="error">{error}</Notice>
          )}
          <button className="primary" onClick={() => void use()} disabled={busy || seen === null} data-seen={seen}>
            {busy ? "Signing in…" : error ? "Try again" : "Sign in"}
          </button>
          <button type="button" className="link" onClick={() => void decline()} disabled={busy || seen === null} data-seen={seen}>
            That isn't my account
          </button>
        </>
      ) : error ? (
        <>
          <Notice kind="error">{error}</Notice>
          <button className="primary" onClick={() => setAttempt((n) => n + 1)}>
            Show a new link
          </button>
        </>
      ) : code ? (
        <>
          <p>Type this code on your other device:</p>
          <p className="link-code" aria-label={`Code ${code.split("").join(" ")}`}>
            {code}
          </p>
          <p className="muted" role="status">
            Waiting for your other device…
          </p>
          <p className="muted">If it doesn't work, update {APP} on the other device first.</p>
        </>
      ) : (
        // As tall while the link is made: what stands below doesn't move under
        // a press.
        <>
          <p>
            On a device where you're signed in, open Settings › Privacy and security › Link a device. Paste this link there, or scan the
            code if it's the Android app. Where you're signed in in a browser, you can also just open the link, or scan it with
            the phone's camera.
          </p>
          {shown ? (
            <img
              className="qr"
              src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(shown.qr)}`}
              alt="QR code of the link below"
            />
          ) : (
            <div className="qr" />
          )}
          <div className="copy-row">
            <input readOnly disabled={!shown} value={shown?.link ?? ""} aria-label="Link to open on your signed-in device" onFocus={(e) => e.target.select()} />
            <CopyButton copying={copying} disabled={!shown} />
          </div>
          {copying.failure}
          <p className="muted" role="status">
            {shown ? "Waiting for your other device…" : "Making a link…"}
          </p>
        </>
      )}
      {!busy && (
        <button type="button" className="link" onClick={onBack}>
          Back
        </button>
      )}
    </div>
  );
}
