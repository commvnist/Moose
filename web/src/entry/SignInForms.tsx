// Signing in: the ways to, and linking with a signed-in device.

import { useEffect, useState, type FormEvent } from "react";
import { APP } from "../shared/name";
import { WorkerError } from "../client";
import { client } from "../session";
import { CopyButton, useCopy } from "../ui/Copy";
import { useSeen } from "../ui/useSeen";
import { Notice, orSay, quietly } from "../ui/Notice";
import { useNoPasskeys } from "../noPasskeys";
import { AccountCodeField } from "../AccountCode";
import { AskFriends } from "../HelpFromFriends";
import { Cancelled, passkeysLikely, usePasskey } from "../passkey";
import { useRun } from "../settingsState";
import { ForgotPassword, ListsMissing, SignInRecovery } from "../SignIn";
import { useTypedName } from "../typedName";
import { forgetLink } from "./route";
import { useMoveTries, isUnknown, signInAs, SAY_MOVED } from "./accountMoves";

/// Signs this browser in to an account whose home is this server, by
/// passkey or by name and password. From an invite page, `inviteCode`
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
  const [linkingHere, setLinkingHere] = useState<"device" | "passkey" | null>(null);
  // The password form first, as accounts are made with a password first;
  // a passkey where this browser likely has one.
  const [password, setPassword] = useState(true);
  const [passkeyOffered, setPasskeyOffered] = useState(false);
  const noPasskeys = useNoPasskeys();
  const [recovering, setRecovering] = useState(false);
  const [forgot, setForgot] = useState(false);
  const [byFriends, setByFriends] = useState(false);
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
    void passkeysLikely().then(setPasskeyOffered);
    // A linked account whose sign-in didn't finish is offered again.
    client
      .request<{ address: string } | null>({ op: "linkKept" })
      .then((kept) => kept && setLinkingHere("device"))
      .catch((e: Error) => console.warn("couldn't read a kept linked account", e));
    client
      .request({ op: "helpers", ask: { do: "asking" } })
      .then((asking) => asking && setByFriends(true))
      .catch((e: Error) => console.warn("couldn't read what friends were asked for", e));
  }, []);

  async function withPasskey() {
    setError(null);
    try {
      setBusy("Waiting for your passkey…");
      const options = await client.request<Parameters<typeof usePasskey>[0]>({ op: "signInPasskeyStart" });
      const used = await usePasskey(options);
      setBusy("Signing in…");
      await client.request({ op: "signInPasskeyFinish", ...used, inviteCode });
      onDone();
    } catch (e) {
      setBusy(null);
      if (stopped(e)) return;
      if (e instanceof Cancelled) {
        setError("The passkey prompt was closed. Try again, or use your password.");
      } else if (e instanceof WorkerError && e.code === "NO_PRF") {
        setPassword(true);
        setError(e.message);
      } else {
        setError((e as Error).message);
      }
    }
  }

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
    return (
      <LinkHere
        byPasskey={linkingHere === "passkey"}
        inviteCode={inviteCode}
        onDone={onDone}
        onBack={() => setLinkingHere(null)}
        onStopped={stopped}
      />
    );
  }
  if (byFriends) {
    return <AskFriends name={name} fixed={!!own} onDone={onDone} onBack={() => setByFriends(false)} onStopped={stopped} />;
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
    return (
      <ForgotPassword
        passkey={passkeyOffered}
        onPasskey={() => {
          setForgot(false);
          setPassword(false);
        }}
        onRecovery={() => setRecovering(true)}
        onFriends={() => setByFriends(true)}
        onBack={() => setForgot(false)}
      />
    );
  }
  const lostAll = busy === null && (
    <button type="button" className="link" onClick={() => setForgot(true)}>
      Forgot your password?
    </button>
  );
  const fromDevice = busy === null && (
    <>
      <button type="button" className="link" onClick={() => setLinkingHere("device")}>
        Use a signed-in device
      </button>
      {noPasskeys && (
        <button type="button" className="link" onClick={() => setLinkingHere("passkey")}>
          Use your passkey in the browser
        </button>
      )}
    </>
  );
  if (!password) {
    return (
      <div className="stack sign-in">
        {unclear}
        <button className={second ? "wide" : "primary"} onClick={() => void withPasskey()} disabled={busy !== null}>
          {busy ?? "Sign in with your passkey"}
        </button>
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        {busy === null && (
          <button type="button" className="link" onClick={() => setPassword(true)}>
            Use your password instead
          </button>
        )}
        {fromDevice}
        {lostAll}
      </div>
    );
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
      {passkeyOffered && busy === null && (
        <button type="button" className="link" onClick={() => setPassword(false)}>
          Sign in with a passkey instead
        </button>
      )}
      {fromDevice}
      {lostAll}
    </form>
  );
}

/// Signs this browser in from a device that is: shows a link and its QR
/// code to open there, then the code to type there, then the account that
/// device sent, to confirm before signing in.
///
/// `byPasskey`, in the apps: that device is the browser beside it, which
/// signs this one in with the passkey the app can't use (`PasskeyFor`).
function LinkHere({
  byPasskey,
  inviteCode,
  onDone,
  onBack,
  onStopped,
}: {
  byPasskey?: boolean;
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
            {byPasskey ? "Your browser" : "Your other device"} sent the account <strong>{account}</strong>. Sign in to it here?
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
          <p>{byPasskey ? "Type this code in your browser:" : "Type this code on your other device:"}</p>
          <p className="link-code" aria-label={`Code ${code.split("").join(" ")}`}>
            {code}
          </p>
          <p className="muted" role="status">
            Waiting for your other device…
          </p>
          {!byPasskey && <p className="muted">If it doesn't work, update {APP} on the other device first.</p>}
        </>
      ) : byPasskey ? (
        <>
          <p>Your browser opens {location.host}. Come back here for the code it asks for, then use your passkey there.</p>
          <button type="button" className="primary" disabled={!shown} onClick={() => window.open(shown!.link.replace("/link#", "/link?by=passkey#"), "_blank")}>
            Open the browser
          </button>
          <p className="muted" role="status">
            {shown ? "Waiting for your browser…" : "Making a link…"}
          </p>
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

/// In a browser signed in to nothing, opened with the link of an app that
/// can't use passkeys: signs that app in with one.
export function PasskeyFor({ link, onBack }: { link: string; onBack: () => void }) {
  const [code, setCode] = useState("");
  const [ready, setReady] = useState(false);
  const [ended, setEnded] = useState(false);
  const [done, setDone] = useState(false);
  const { busy, error, run } = useRun();
  const open = () =>
    void run(async () => {
      try {
        await client.request({ op: "linkOpen", link });
        setReady(true);
      } catch (e) {
        if (e instanceof WorkerError && e.code === "LINK_GONE") setEnded(true);
        throw e;
      }
    });
  useEffect(() => {
    // On the next turn, as for `LinkDevice`.
    const opening = setTimeout(open, 0);
    return () => clearTimeout(opening);
  }, []);
  const signIn = (event: FormEvent) => {
    event.preventDefault();
    if (!ready) return open();
    void run(async () => {
      try {
        const { ceremony, options } = await client.request<{ ceremony: string; options: Parameters<typeof usePasskey>[0] }>({ op: "passkeyAsk" });
        const passkey = await usePasskey(options);
        await client.request({ op: "linkByPasskey", code, ceremony, passkey });
        forgetLink();
        setDone(true);
      } catch (e) {
        if (e instanceof WorkerError && e.code === "LINK_ENDED") setEnded(true);
        if (e instanceof Cancelled) throw new Error("The passkey prompt was closed. Try again.");
        throw e;
      }
    });
  };
  if (done) return <p role="status">Now press Sign in in the app. You can close this page.</p>;
  return (
    <form className="stack sign-in" onSubmit={signIn}>
      <p>
        This signs the Moose app that opened this page in to your account. <strong>Go on only if you just chose this in the app yourself:</strong>{" "}
        whoever shows you a code to type here gets into your account.
      </p>
      <label>
        <span>The code the app shows</span>
        <input
          value={code}
          onChange={(e) => setCode(e.target.value)}
          inputMode="numeric"
          autoComplete="off"
          disabled={!ready || busy || ended}
          autoFocus
        />
      </label>
      {error && <Notice kind="error">{error}</Notice>}
      <button type="submit" className="primary" disabled={busy || ended || (ready ? !code.trim() : !error)}>
        {ready ? (busy ? "Signing it in…" : "Use your passkey") : error && !ended ? "Try again" : busy ? "Opening…" : "Use your passkey"}
      </button>
      <button type="button" className="link" onClick={onBack} disabled={ready && busy}>
        Back
      </button>
    </form>
  );
}
