import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ClipboardEvent,
  type DragEvent,
  type FormEvent,
  type KeyboardEvent,
} from "react";
import { Calls, type CallState } from "./call";
import { callSounds } from "./callSounds";
import { ActiveCall, CallPerson } from "./CallControls";
import { useMuteKey, useTalkKey } from "./callHotkeys";
import { ErrorBoundary } from "./ErrorBoundary";
import { draftKey, keepDraft, keptDraft } from "./drafts";
import { Keyboard, useChannelKeys, useWantedChannel } from "./Keyboard";
import { useLogScroll } from "./logScroll";
import { useTitle } from "./title";
import { passwordProblem } from "./password";
import { PasswordHint } from "./PasswordHint";
import { showUnreadOnIcon, unreadCount } from "./appBadge";
import { Client, WorkerError } from "./client";
import {
  Cancelled,
  NoPrf,
  lockPasskeyPrf,
  lockSalt,
  makeLockPasskey,
  makePasskey,
  passkeysLikely,
  usePasskey,
} from "./passkey";
import {
  CategorySettings,
  ChannelSettings,
  CommunitySettings,
  CreateCategory,
  CreateChannel,
  Dialog,
  InviteDialog,
  MemberCard,
  P,
  act,
  can,
  colorOf,
  mayManage,
  slowmodeText,
  type Community,
  Setting,
} from "./Manage";
import {
  ChevronLeftIcon,
  CloseIcon,
  FlagIcon,
  CopyIcon,
  DownloadIcon,
  FileIcon,
  FolderPlusIcon,
  ForumIcon,
  HashIcon,
  HomeIcon,
  LockIcon,
  LogOutIcon,
  MaximizeIcon,
  PaperclipIcon,
  PencilIcon,
  PhoneIcon,
  PhoneOffIcon,
  PinIcon,
  PinOffIcon,
  PlusIcon,
  SearchIcon,
  ReplyIcon,
  SendIcon,
  SettingsIcon,
  ShieldCheckIcon,
  SmileIcon,
  SmilePlusIcon,
  SpeakerIcon,
  ThreadIcon,
  TrashIcon,
  UsersIcon,
} from "./icons";
import { play, setSoundSettings, startRing, useSoundSettings } from "./sounds";
import { EditProfile, NewRecoveryKey, ProfileDetails, Profiles, useProfile } from "./profiles";
import { CheckRecoveryKey, RecoverySetting } from "./recovery";
import { VoiceSettingsSection } from "./VoiceSettings";
import { KeyChangeNotice, VerifiedBadge, VerifyDialog } from "./Verify";
import { onlyEmoji, plain } from "./markdown";
import { fold, type Reacted, type Shown } from "./rich";
import { named } from "./emoji";
import { canPreview, setPreviewSetting, useLinkPreviews, usePreviewSetting } from "./previews";
import {
  CustomEmojiSettings,
  EmojiPicker,
  Markdown,
  Previews,
  Reactions,
  RepliedTo,
  emojiMap,
  useEmojiLibrary,
} from "./MessageParts";
import { domainOf, invitedTo, joinLink, originOf, parseHost, parseInvite, serverName } from "./links";
import { segments, terms } from "./search";
import type { SearchHit, SearchResult } from "./store";
import { MentionText, mentionNames,
  mentionsShown, mentionOptions, useMentions } from "./mentions";
import { NotificationSettings, useNotifications, useOpenedFor } from "./notify";
import { conversationChannel, GROUP_SIZE, MAX_FILES, MAX_PINS, MAX_TITLE, shownInline } from "./protocol";
import { known, lastActivity, pinned, refOf, repliesOf, replyCount, topLevel } from "./threads";
import type {
  Admission,
  Badge,
  Channel,
  Report,
  ReportReason,
  ChatMessage,
  Contacts,
  ConversationCall,
  ConversationTab,
  FileInfo,
  HomeScreen,
  InitReply,
  KeyChange,
  LockState,
  Member,
  Role,
  Screen,
  ServerTab,
  ThreadRef,
  Verification,
  View,
  Webhook,
} from "./protocol";

const client = new Client();
showUnreadOnIcon(client);
const calls = new Calls(client);
const profiles = new Profiles(client);

function useScreen() {
  return useSyncExternalStore(client.subscribeScreen, client.screen);
}

function useCall() {
  return useSyncExternalStore(calls.subscribe, calls.snapshot);
}

/// Told when this device's lock settings change, so the idle lock reads
/// them again.
const LOCK_CHANGED = "comvoip-lock-changed";

/// Locks a locked device again after its chosen time without input, by
/// reloading into the unlock screen; never during a call, and the time
/// counts from the call's end.
function useIdleLock() {
  const inCall = useRef(false);
  inCall.current = !!useCall().call;
  useEffect(() => {
    let idle: number | null = null;
    let last = Date.now();
    const read = () =>
      client.request<LockState>({ op: "lockState" }).then(
        (s) => (idle = s.pin || s.passkey ? s.idle : null),
        () => (idle = null),
      );
    void read();
    const seen = () => (last = Date.now());
    const check = () => {
      if (inCall.current) last = Date.now();
      else if (idle !== null && Date.now() - last >= idle * 60_000) location.reload();
    };
    const inputs = ["pointerdown", "keydown", "wheel", "touchstart"];
    for (const name of inputs) addEventListener(name, seen, { capture: true, passive: true });
    addEventListener(LOCK_CHANGED, read);
    document.addEventListener("visibilitychange", check);
    const timer = setInterval(check, 15_000);
    return () => {
      for (const name of inputs) removeEventListener(name, seen, { capture: true });
      removeEventListener(LOCK_CHANGED, read);
      document.removeEventListener("visibilitychange", check);
      clearInterval(timer);
    };
  }, []);
}

type Route =
  | { page: "claim"; token: string }
  | { page: "invite"; code: string }
  | { page: "join"; host: string; code: string }
  | { page: "link"; link: string }
  | { page: "move" }
  | { page: "home" };

function route(): Route {
  const fragment = location.hash.slice(1);
  if (location.pathname === "/claim" && fragment) return { page: "claim", token: fragment };
  if (location.pathname === "/invite" && fragment) return { page: "invite", code: fragment };
  const host = parseHost(new URLSearchParams(location.search).get("server") ?? "");
  if (location.pathname === "/join" && fragment && host) return { page: "join", host, code: fragment };
  if (location.pathname === "/link" && fragment) return { page: "link", link: location.href };
  if (location.pathname === "/move") return { page: "move" };
  return { page: "home" };
}

/// Leaves a link's secret out of the address bar and history once it has
/// done its job.
function forgetLink() {
  history.replaceState(null, "", "/");
}

export function App() {
  const [account, setAccount] = useState<boolean | null>(null);
  const [screen, setScreen] = useState<Screen | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [removed, setRemoved] = useState<{ keysChanged: boolean } | null>(null);
  const [moved, setMoved] = useState(false);
  const [signup, setSignup] = useState<"closed" | "open" | "making">("closed");
  const [locked, setLocked] = useState<LockedInfo | null>(null);
  const here = useMemo(route, []);
  // The page was opened with an account here already: one made or signed in
  // to on an invite page joins with that invite itself.
  const [arrived, setArrived] = useState(false);
  useNotifications(client, screen?.notify);
  useOpenedFor(client, screen);

  useEffect(() => {
    const stop = client.onScreen(setScreen);
    const stopRemoved = client.onRemoved((keysChanged) => {
      setRemoved({ keysChanged });
      setAccount(false);
      setScreen(null);
    });
    client
      .request<InitReply>({ op: "init" })
      .then((r) => {
        if ("locked" in r) {
          setLocked(r.locked);
          return;
        }
        setAccount(r.account);
        setArrived(r.account);
        if (!r.account) {
          void client
            .request<boolean>({ op: "signupOpen" })
            .then((open) => setSignup((now) => (open && now === "closed" ? "open" : now)));
        }
      })
      .catch((e: Error) => setFailure(e.message));
    return () => {
      stop();
      stopRemoved();
    };
  }, []);

  if (removed) {
    return (
      <Centered>
        <Logo />
        {removed.keysChanged ? (
          <>
            <h1>Your account's keys were changed on another device.</h1>
            <p className="muted">
              Nothing of your account is kept on this device now. To use it here again, sign in with your new passkey
              or password.
            </p>
          </>
        ) : (
          <>
            <h1>This device was removed from your account.</h1>
            <p className="muted">Nothing of your account is kept on it now. To use it again, sign in.</p>
          </>
        )}
        <button className="primary" onClick={() => location.reload()}>
          Sign in
        </button>
      </Centered>
    );
  }

  if (locked && account === null) {
    return (
      <Unlock
        locked={locked}
        onOpen={(opened) => {
          setLocked(null);
          setAccount(opened);
          setArrived(opened);
        }}
      />
    );
  }

  if (failure) {
    return (
      <Centered>
        <h1>Something went wrong</h1>
        <p className="muted">{failure}</p>
        <button className="primary" onClick={() => location.reload()}>
          Reload
        </button>
      </Centered>
    );
  }
  if (account === null) {
    return (
      <Centered>
        <p className="muted">Loading…</p>
      </Centered>
    );
  }
  if (here.page === "move") {
    if (account && !moved) {
      return (
        <Centered>
          <Logo />
          <h1>This browser already has an account here</h1>
          <p className="muted">
            To move another account to {location.hostname}, use a browser that isn't signed in here, or remove this
            device from its account first.
          </p>
        </Centered>
      );
    }
    if (!account) {
      return (
        <MoveHere
          onDone={() => {
            forgetLink();
            setMoved(true);
            setAccount(true);
          }}
        />
      );
    }
  }
  if (account && screen) {
    return (
      <Shell
        screen={screen}
        join={here.page === "join" ? here : here.page === "invite" && arrived ? { host: location.host, code: here.code } : null}
        hosted={here.page === "invite"}
        link={here.page === "link" ? here.link : null}
      />
    );
  }
  if (here.page === "link") {
    return (
      <Centered>
        <Logo />
        <h1>Open this on your signed-in device</h1>
        <p className="muted">
          This link adds a new device to an account. Open it on a phone or computer that is already signed in here,
          or paste it there under Home › Friends › Link a device.
        </p>
        <button
          className="link"
          onClick={() => {
            forgetLink();
            location.reload();
          }}
        >
          Sign in on this device instead
        </button>
      </Centered>
    );
  }
  if (here.page === "join") {
    return (
      <Centered>
        <Logo />
        <h1>Sign in to join</h1>
        <p className="muted">Your account isn't on this browser yet. Sign in, and the join continues.</p>
        <SignIn onDone={() => setAccount(true)} />
      </Centered>
    );
  }
  if (here.page === "claim" || here.page === "invite") {
    return (
      <Onboarding
        route={here}
        onDone={() => {
          forgetLink();
          setAccount(true);
        }}
      />
    );
  }
  if (signup === "making") {
    return <Onboarding route={{ page: "signup" }} onDone={() => setAccount(true)} />;
  }
  return (
    <Centered>
      <Logo />
      <h1>Welcome to ComVOIP</h1>
      {signup === "open" ? (
        <>
          <p className="muted">Private chat and calls with your friends and communities.</p>
          <button className="primary" onClick={() => setSignup("making")}>
            Create an account
          </button>
        </>
      ) : (
        <p className="muted">
          Private chat and calls for your community. To join, open the invite link someone sent you.
        </p>
      )}
      <h2>Already have an account here?</h2>
      <SignIn second={signup === "open"} onDone={() => setAccount(true)} />
    </Centered>
  );
}

/// Signs this browser in to an account whose home is this server, by
/// passkey or by name and password. From an invite page, `inviteCode`
/// joins that invite's community once signed in. `second` when the screen
/// has another main button.
function SignIn({ onDone, inviteCode, second }: { onDone: () => void; inviteCode?: string; second?: boolean }) {
  const [linkingHere, setLinkingHere] = useState(false);
  // The password form first, as accounts are made with a password first;
  // a passkey where this browser likely has one.
  const [password, setPassword] = useState(true);
  const [passkeyOffered, setPasskeyOffered] = useState(false);
  const [name, setName] = useState("");
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void passkeysLikely().then(setPasskeyOffered);
    // A linked account whose sign-in didn't finish is offered again.
    client
      .request<{ address: string } | null>({ op: "linkKept" })
      .then((kept) => kept && setLinkingHere(true))
      .catch((e: Error) => console.warn("couldn't read a kept linked account", e));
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
    if (!name.trim() || !secret) return;
    setError(null);
    setBusy("Signing in…");
    try {
      await client.request({ op: "signInPassword", name: name.trim(), password: secret, inviteCode });
      onDone();
    } catch (e) {
      setBusy(null);
      setError((e as Error).message);
    }
  }

  if (linkingHere) return <LinkHere inviteCode={inviteCode} onDone={onDone} onBack={() => setLinkingHere(false)} />;
  const fromDevice = busy === null && (
    <button type="button" className="link" onClick={() => setLinkingHere(true)}>
      Use a signed-in device
    </button>
  );
  if (!password) {
    return (
      <div className="stack sign-in">
        <button className={second ? "wide" : "primary"} onClick={() => void withPasskey()} disabled={busy !== null}>
          {busy ?? "Sign in with your passkey"}
        </button>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        {busy === null && (
          <button type="button" className="link" onClick={() => setPassword(true)}>
            Use your password instead
          </button>
        )}
        {fromDevice}
      </div>
    );
  }
  return (
    <form onSubmit={withPassword} className="stack sign-in">
      <label>
        <span>Your name here</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={`you@${location.hostname}`}
          autoComplete="username"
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
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <button className={second ? "wide" : "primary"} type="submit" disabled={busy !== null || !name.trim() || !secret}>
        {busy ?? "Sign in"}
      </button>
      {passkeyOffered && busy === null && (
        <button type="button" className="link" onClick={() => setPassword(false)}>
          Sign in with a passkey instead
        </button>
      )}
      {fromDevice}
    </form>
  );
}

/// Signs this browser in from a device that is: shows a link and its QR
/// code to open there, then the code to type there, then the account that
/// device sent, to confirm before signing in.
function LinkHere({ inviteCode, onDone, onBack }: { inviteCode?: string; onDone: () => void; onBack: () => void }) {
  const [shown, setShown] = useState<{ link: string; qr: string } | null>(null);
  const [code, setCode] = useState<string | null>(null);
  const [account, setAccount] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [attempt, setAttempt] = useState(0);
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
      void client.request({ op: "linkCancel" });
    };
  }, [attempt]);

  async function use() {
    setError(null);
    setBusy(true);
    try {
      await client.request({ op: "linkUse", inviteCode });
      onDone();
    } catch (e) {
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
            <p role="alert" className="error">
              {error}
            </p>
          )}
          <button className="primary" onClick={() => void use()} disabled={busy}>
            {busy ? "Signing in…" : error ? "Try again" : "Sign in"}
          </button>
          <button type="button" className="link" onClick={() => void decline()} disabled={busy}>
            That isn't my account
          </button>
        </>
      ) : error ? (
        <>
          <p role="alert" className="error">
            {error}
          </p>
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
        </>
      ) : shown ? (
        <>
          <p>On a phone or computer where you're signed in, scan this with its camera, or open this link there.</p>
          <img
            className="qr"
            src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(shown.qr)}`}
            alt="QR code of the link below"
          />
          <div className="copy-row">
            <input readOnly value={shown.link} aria-label="Link to open on your signed-in device" onFocus={(e) => e.target.select()} />
            <button
              type="button"
              onClick={() => {
                void navigator.clipboard?.writeText(shown.link).then(() => setCopied(true));
              }}
            >
              {copied ? "Copied" : "Copy"}
            </button>
          </div>
          <p className="muted" role="status">
            Waiting for your other device…
          </p>
        </>
      ) : (
        <p className="muted">Making a link…</p>
      )}
      {!busy && (
        <button type="button" className="link" onClick={onBack}>
          Back
        </button>
      )}
    </div>
  );
}

type LockedInfo = Extract<InitReply, { locked: unknown }>["locked"];

/// From this many wrong tries counted at the home, an unlock offers to
/// set the lock again; at `MAX_TRIES` the home deletes the share.
const WARN_TRIES = 5;
const MAX_TRIES = 10;

/// The screen a locked device opens on: its PIN or passphrase opens it;
/// "Forgot your PIN?" erases it, after saying what is lost.
function Unlock({ locked, onOpen }: { locked: LockedInfo; onOpen: (account: boolean) => void }) {
  const [pin, setPin] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [forgot, setForgot] = useState(false);
  // The home deleted this device's share: nothing here opens again.
  const [gone, setGone] = useState<string | null>(null);
  // Opened after wrong tries the home counted: said before going on,
  // with the proof that opened it to set the lock again.
  const [warned, setWarned] = useState<{
    account: boolean;
    tries: number;
    total: number;
    proof: { pin: string } | { prf: string };
  } | null>(null);
  const passkey = locked.passkey;
  // With a passkey, the PIN is the fallback, shown on request.
  const [withPin, setWithPin] = useState(!passkey);
  const digits = locked.pin?.digits ?? false;
  const noun = locked.pin ? (digits ? "PIN" : "passphrase") : "passkey";
  const open = (request: { op: "unlock"; pin: string } | { op: "unlock"; prf: string }) =>
    client
      .request<{ account: boolean; wrongTries: number; totalTries: number }>(request)
      .then((r) => {
        if (r.wrongTries === 0 && r.totalTries < WARN_TRIES) return onOpen(r.account);
        setBusy(false);
        setWarned({
          account: r.account,
          tries: r.wrongTries,
          total: r.totalTries,
          proof: "pin" in request ? { pin: request.pin } : { prf: request.prf },
        });
      })
      .catch((err: Error) => {
        if (err instanceof WorkerError && err.code === "GONE") setGone(err.message);
        else setError(err.message);
        setPin("");
        setBusy(false);
      });
  const unlock = (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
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
  if (warned) {
    const near = warned.total >= WARN_TRIES;
    const reset = () => {
      setBusy(true);
      setError(null);
      client
        .request({
          op: "lockSet",
          current: warned.proof,
          pin: locked.pin ? "keep" : null,
          passkey: locked.passkey ? "keep" : null,
        })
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
          {warned.tries > 0 &&
            `${warned.tries} wrong ${warned.tries === 1 ? "try was" : "tries were"} made on this device's lock since it was last opened. If they weren't yours, someone may have a copy of this device: remove it from your account on another device. `}
          {near &&
            `Your home server has counted ${warned.total} wrong tries in all; at ${MAX_TRIES}, this device's data can't be opened. If they were yours, set the lock again to start the count again.`}
        </p>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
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
  if (forgot || gone) {
    return (
      <Centered>
        <Logo />
        <h1>{gone ? "This device's data can't be opened" : "Erase this device?"}</h1>
        <p className="muted">
          {gone ?? `Without your ${noun}, nothing kept on this device can be opened.`} Erasing it lets you sign in
          again: your account, friends and servers come back, but messages kept only on this device, and a recovery key
          you haven't saved, are gone.
        </p>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="row">
          {!gone && (
            <button type="button" onClick={() => setForgot(false)} disabled={busy}>
              Back
            </button>
          )}
          <button
            type="button"
            className="danger"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              client
                .request({ op: "eraseDevice" })
                .then(() => location.reload())
                .catch((err: Error) => {
                  setError(err.message);
                  setBusy(false);
                });
            }}
          >
            {busy ? "Erasing…" : "Erase and sign in again"}
          </button>
        </div>
      </Centered>
    );
  }
  return (
    <Centered>
      <Logo />
      <h1>This device is locked</h1>
      {locked.remote && (
        <p className="muted">Remote wipe is on: unlocking asks your home server, {locked.remote}.</p>
      )}
      <div className="stack sign-in">
        {passkey && (
          <button type="button" className="primary" onClick={unlockWithPasskey} disabled={busy}>
            {busy && !withPin ? "Unlocking…" : "Unlock with your passkey"}
          </button>
        )}
        {locked.pin && withPin && (
          <form onSubmit={unlock} className="stack">
            <label>
              <span>Your {noun}</span>
              <input
                type="password"
                inputMode={digits ? "numeric" : undefined}
                value={pin}
                onChange={(e) => setPin(e.target.value)}
                autoComplete="off"
                autoFocus
                disabled={busy}
              />
            </label>
            <button className="primary" type="submit" disabled={busy || !pin}>
              {busy ? "Unlocking…" : "Unlock"}
            </button>
          </form>
        )}
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        {locked.pin && !withPin && (
          <button type="button" className="link" onClick={() => setWithPin(true)} disabled={busy}>
            Use your {noun} instead
          </button>
        )}
        <button type="button" className="link" onClick={() => setForgot(true)} disabled={busy}>
          {locked.pin ? `Forgot your ${noun}?` : "Lost your passkey?"}
        </button>
      </div>
    </Centered>
  );
}

function Centered({ children }: { children: React.ReactNode }) {
  return (
    <main className="centered">
      <div className="card">{children}</div>
    </main>
  );
}

function Logo() {
  return (
    <div className="logo" aria-hidden="true">
      <svg viewBox="0 0 48 48" width="52" height="52">
        <defs>
          <linearGradient id="logo-gradient" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0" className="logo-from" />
            <stop offset="1" className="logo-to" />
          </linearGradient>
        </defs>
        <rect x="2" y="2" width="44" height="44" rx="14" fill="url(#logo-gradient)" />
        <path d="M15 13h18a5 5 0 0 1 5 5v9a5 5 0 0 1-5 5H23l-7 5.5V32h-1a5 5 0 0 1-5-5v-9a5 5 0 0 1 5-5z" className="logo-fg" />
        <path d="M18 22.5v2M22 19.5v8M26 18v11M30 21v5" className="logo-bars" />
      </svg>
    </div>
  );
}

// -- Onboarding ---------------------------------------------------------------

type Stage =
  | { step: "form" }
  | { step: "passkey" }
  | { step: "working" }
  | { step: "password"; reason: string };

/// What a new account here is made for: founding the community, joining
/// it by invite, or moving an account (`address`, now at `from`) here.
type Making =
  | (Route & { page: "claim" | "invite" })
  | { page: "signup" }
  | { page: "moving"; address: string; from: string };

function Onboarding({ route, onDone }: { route: Making; onDone: () => void }) {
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
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [displayName, setDisplayName] = useState("");
  const [communityName, setCommunityName] = useState("");
  const [password, setPassword] = useState("");
  const [stage, setStage] = useState<Stage>({ step: "form" });
  const [error, setError] = useState<string | null>(null);
  // A password first, which works in every browser and app; a passkey
  // where this browser likely makes one, if the person picks it.
  const [usePassword, setUsePassword] = useState(true);
  const [passkeyOffered, setPasskeyOffered] = useState(false);

  useEffect(() => {
    if (route.page === "invite") {
      client
        .request<{ name: string; member_count: number; movedTo?: string }>({ op: "preview", inviteCode: route.code })
        .then((p) => {
          // The community moved to another server: its account is made
          // there, by the same invite.
          if (p.movedTo) location.replace(p.movedTo);
          else setPreview(p);
        })
        .catch((e: Error) => setPreviewError(e.message));
    }
    void passkeysLikely().then(setPasskeyOffered);
  }, [route]);

  const name = displayName.trim();
  const community = communityName.trim();
  const ready = moving !== null || (name.length > 0 && (!founding || community.length > 0));

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!ready) return;
    setError(null);
    const extra = founding ? { communityName: community } : {};
    if (usePassword || stage.step === "password") {
      const problem = await passwordProblem(password, [name]);
      if (problem) {
        setError(problem);
        return;
      }
      setStage({ step: "working" });
      try {
        await client.request({ op: "passwordRegister", displayName: name, admission, password, ...extra });
        onDone();
      } catch (e) {
        setStage({ step: "password", reason: "" });
        setError((e as Error).message);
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
      const made = await makePasskey(options);
      setStage({ step: "working" });
      await client.request({ op: "passkeyFinish", ...made });
      onDone();
    } catch (e) {
      if (e instanceof NoPrf) {
        setUsePassword(true);
        setPasskeyOffered(false);
        setStage({ step: "password", reason: "Your browser's passkeys can't protect an encrypted account here." });
      } else if (e instanceof Cancelled) {
        setStage({ step: "form" });
        setError("The passkey prompt was closed. Try again, or use a password instead.");
      } else {
        setStage({ step: "form" });
        setError(e instanceof WorkerError || e instanceof Error ? e.message : String(e));
      }
    }
  }

  if (previewError) {
    return (
      <Centered>
        <Logo />
        <h1>This invite doesn't work</h1>
        <p className="muted">{previewError}</p>
        <p className="muted">Ask whoever sent it for a new link.</p>
      </Centered>
    );
  }

  const busy = stage.step === "working" || stage.step === "passkey";
  const passwordMode = usePassword || stage.step === "password";
  return (
    <Centered>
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
        {passwordMode && (
          <label>
            <span>Choose a password</span>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="At least 12 characters"
              autoComplete="new-password"
              aria-describedby="new-password-hint"
              disabled={busy}
            />
            <PasswordHint id="new-password-hint" password={password} names={[name]} />
            <small className="muted">
              {stage.step === "password" && stage.reason ? `${stage.reason} ` : ""}
              It unlocks your account on other devices; nobody else can see it, not even the server.
              {passkeyOffered && " A passkey is stronger still, and there's nothing to remember."}
            </small>
          </label>
        )}
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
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
      <p className="fine">
        Your account lives on <strong>{location.hostname}</strong>. Messages are end-to-end encrypted.
      </p>
      {route.page === "invite" && !busy && <ElsewhereAccount code={route.code} onSignedIn={onDone} />}
    </Centered>
  );
}

/// The page a move opens at the new home: it asks the account's page that
/// opened it for the identity, whose workers then talk directly, and makes
/// the account here.
function MoveHere({ onDone }: { onDone: () => void }) {
  const [account, setAccount] = useState<{ address: string; from: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  // One route for the form, whose effects run once per route.
  const making = useMemo<Making | null>(() => account && { page: "moving", ...account }, [account]);
  useEffect(() => {
    const opener = window.opener as Window | null;
    if (!opener) {
      setError("Start a move from your account's page, under Home › Friends › Move home.");
      return;
    }
    const listener = (event: MessageEvent<{ type?: string }>) => {
      if (event.source !== opener || event.data?.type !== "comvoip-move" || !event.ports[0]) return;
      window.removeEventListener("message", listener);
      const port = event.ports[0];
      client
        .request<{ address: string; from: string }>({ op: "moveTake", port, from: event.origin }, [port])
        .then(setAccount, (e: Error) => setError(e.message));
    };
    window.addEventListener("message", listener);
    // Says only that this page is ready; the identity comes on a channel
    // the opener makes, sent to this origin alone.
    opener.postMessage({ type: "comvoip-move-ready" }, "*");
    return () => window.removeEventListener("message", listener);
  }, []);
  if (error) {
    return (
      <Centered>
        <Logo />
        <h1>This move can't go on</h1>
        <p className="muted">{error}</p>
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

/// Starts a move to the server at `host` from this page: opens its page,
/// and once that page says it is ready, hands this worker one end of a
/// channel and that page the other, for the identity to cross. Returns
/// false when the browser blocked the window.
function startMove(host: string): boolean {
  const origin = originOf(host);
  const opened = window.open(`${origin}/move`, "_blank");
  if (!opened) return false;
  const listener = (event: MessageEvent<{ type?: string }>) => {
    if (event.source !== opened || event.origin !== origin || event.data?.type !== "comvoip-move-ready") return;
    window.removeEventListener("message", listener);
    const channel = new MessageChannel();
    void client.request({ op: "moveHandover", port: channel.port1 }, [channel.port1]);
    opened.postMessage({ type: "comvoip-move" }, origin, [channel.port2]);
  };
  window.addEventListener("message", listener);
  return true;
}

/// How a dialog ends once it has nothing left to ask.
function Done({ onClose }: { onClose: () => void }) {
  return (
    <div className="actions">
      <button type="button" className="primary" onClick={onClose}>
        Done
      </button>
    </div>
  );
}

/// Moving this account to another server whose community it belongs to.
function MoveHome({ address, servers, onClose }: { address: string; servers: ServerTab[]; onClose: () => void }) {
  const [error, setError] = useState<string | null>(null);
  const [opened, setOpened] = useState<string | null>(null);
  const [from] = useState(address);
  const [canTell, setCanTell] = useState(true);
  useEffect(() => {
    client.request<boolean>({ op: "canTellHome" }).then(setCanTell, () => undefined);
  }, []);
  // The identity goes only to a server whose community this account is
  // known to be in: that server checks membership only once it holds it.
  const others = servers.filter((s) => s.host !== location.host && s.member);
  function moveTo(host: string) {
    setError(null);
    if (!startMove(host)) {
      setError("Your browser blocked the new window. Allow pop-ups for this site, then try again.");
      return;
    }
    setOpened(host);
  }
  if (address !== from) {
    return (
      <Dialog title="Move home" onClose={onClose}>
        <p role="status">Your account moved. It's {address} now.</p>
        <Done onClose={onClose} />
      </Dialog>
    );
  }
  return (
    <Dialog title="Move home" onClose={onClose}>
      {opened ? (
        <p role="status" className="muted">
          Finish in the window that opened: choose how you'll sign in at {serverName(opened)}.
        </p>
      ) : (
        <div className="stack">
          <p className="muted">
            Your account moves to a server whose community you're a member of. Your friends, servers and conversations
            come along, and your devices follow.
          </p>
          {!canTell && (
            <p role="note">
              This device's sign-in at {serverName(location.host)} has ended, so that server won't learn where you went and
              goes on giving people your old address. Move from a device that is signed in, if you have one.
            </p>
          )}
          {others.length === 0 ? (
            <p>Join the community of the server you want as your home first, from its invite link.</p>
          ) : (
            <ul className="people">
              {others.map((s) => (
                <li key={s.host}>
                  <span className="who">
                    <strong>{s.name ?? serverName(s.host)}</strong>
                    <small className="muted">{serverName(s.host)}</small>
                  </span>
                  <button type="button" onClick={() => moveTo(s.host)}>
                    Make this my home
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
    </Dialog>
  );
}

/// For people with an account on another server: their own app, which
/// holds their keys, does the joining.
function ElsewhereAccount({ code, onSignedIn }: { code: string; onSignedIn: () => void }) {
  const [open, setOpen] = useState(false);
  const [here, setHere] = useState(false);
  const [address, setAddress] = useState("");
  const [error, setError] = useState<string | null>(null);
  if (!open) {
    return (
      <button type="button" className="link" onClick={() => setOpen(true)}>
        Already have a ComVOIP account?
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
  function go(event: FormEvent) {
    event.preventDefault();
    const domain = domainOf(address);
    if (!domain) {
      setError("Enter your address, like ada@chat.example.");
      return;
    }
    if (domain === location.hostname) {
      setHere(true);
      return;
    }
    location.assign(joinLink(domain, location.host, code));
  }
  return (
    <form onSubmit={go} className="stack elsewhere">
      <label>
        <span>Your address</span>
        <input
          value={address}
          onChange={(e) => setAddress(e.target.value)}
          placeholder="you@your.server"
          autoComplete="username"
          autoFocus
        />
        <small className="muted">You'll join from your own app, with the account you already have.</small>
      </label>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <button type="submit">Continue</button>
    </form>
  );
}

// -- Servers ------------------------------------------------------------------

/// The chime of a message arriving, unless this device is deafened in a
/// call: deafened hears nothing.
function chime() {
  if (!calls.snapshot().call?.deafened) play("messageIn");
}

/// How recent a message must be to chime: older ones arriving are history
/// being caught up on, not news.
const FRESH_SECONDS = 60;

/// Chimes for a message from someone else that lands in a channel of
/// `messages` other than the one `shown`, or in any while the app is in the
/// background. Only a channel's newest message counts, and only once it
/// replaces the newest seen before, so loading history never chimes.
function useIncomingSound(messages: Record<number, ChatMessage[]>, me: string | undefined, shown: number | null) {
  const newest = useRef<Map<number, number> | null>(null);
  useEffect(() => {
    const before = newest.current;
    const now = new Map<number, number>();
    let arrived = false;
    for (const [key, list] of Object.entries(messages)) {
      const m = list.at(-1);
      if (!m) continue;
      const channel = Number(key);
      now.set(channel, m.id);
      if (!before || before.get(channel) === m.id || m.sender === me || m.reaction || m.edit) continue;
      if (Date.now() / 1000 - m.serverTime > FRESH_SECONDS) continue;
      if (channel !== shown || document.hidden || !document.hasFocus()) arrived = true;
    }
    newest.current = now;
    if (arrived) chime();
  }, [messages, me, shown]);
}

/// Tells the worker what is shown, a channel of a server or a
/// conversation, and whether the page is seen, so what is seen is read.
function useViewing(place: string, channel: number | null) {
  useEffect(() => {
    const say = () =>
      void client.request({
        op: "viewing",
        place,
        channel,
        visible: document.visibilityState === "visible" && document.hasFocus(),
      });
    say();
    document.addEventListener("visibilitychange", say);
    window.addEventListener("focus", say);
    window.addEventListener("blur", say);
    return () => {
      document.removeEventListener("visibilitychange", say);
      window.removeEventListener("focus", say);
      window.removeEventListener("blur", say);
      void client.request({ op: "viewing", place: null, channel: null, visible: false });
    };
  }, [place, channel]);
}

/// Chimes when a server or conversation the person isn't looking at gets
/// new messages: as its unread mark appears.
function useUnreadSound(screen: Screen) {
  const marked = (screen.servers.filter((s) => s.unread).length) + (screen.home?.conversations.filter((c) => c.unread).length ?? 0);
  const before = useRef(marked);
  useEffect(() => {
    if (marked > before.current) chime();
    before.current = marked;
  }, [marked]);
}

/// Sounds for the call this device is in: joining and leaving it, others
/// joining and leaving (unless deafened), mute and deafen.
function useCallSounds() {
  const { call } = useCall();
  const before = useRef<CallState | null>(null);
  useEffect(() => {
    const was = before.current;
    before.current = call;
    for (const sound of callSounds(was, call)) play(sound);
  }, [call]);
}

/// The server rail beside the shown server's community, and a join the
/// page was opened for.
function Shell({
  screen,
  join,
  hosted,
  link,
}: {
  screen: Screen;
  join: { host: string; code: string } | null;
  /// `join` is this server's own invite page, which an account already in
  /// that community, or not yet known not to be, opens as its app.
  hosted: boolean;
  link: string | null;
}) {
  const [joining, setJoining] = useState(join);
  // Join was pressed: the dialog stays until the join is answered.
  const [taken, setTaken] = useState(false);
  const invited = hosted && joining ? screen.servers.find((s) => s.host === invitedTo(joining.host, joining.code)) : undefined;
  const [adding, setAdding] = useState(false);
  const [linkingFrom, setLinkingFrom] = useState(link);
  useEffect(() => {
    // Not before the server says so: an account taken out while the app
    // was closed still counts as a member here until then.
    if (invited?.confirmed && !taken) setJoining(null);
  }, [invited?.confirmed, taken]);
  useUnreadSound(screen);
  useCallSounds();
  const inCall = useCall().call !== null;
  useMuteKey(calls, inCall);
  useTalkKey(calls, inCall);
  useIdleLock();
  useEffect(() => {
    // The invite's code or the link is held here now; keep it out of the
    // address bar.
    if (join || link) forgetLink();
  }, [join, link]);
  return (
    <div className="shell">
      <ServerRail screen={screen} onAdd={() => setAdding(true)} />
      {screen.atHome && screen.home ? (
        <Home home={screen.home} screen={screen} />
      ) : (
        <Chat key={screen.host} screen={screen} onJoin={() => setAdding(true)} />
      )}
      {joining && (!invited || invited.out !== null || taken) && (
        <JoinDialog
          host={joining.host}
          code={joining.code}
          onJoin={() => setTaken(true)}
          onClose={() => setJoining(null)}
        />
      )}
      {adding && <AddServer onClose={() => setAdding(false)} />}
      {linkingFrom && <LinkDevice link={linkingFrom} onClose={() => setLinkingFrom(null)} />}
      {screen.home && <Ringing conversations={screen.home.conversations} />}
      <Keyboard client={client} screen={screen} />
    </div>
  );
}

function initials(name: string): string {
  const words = name.split(/[\s.]+/).filter(Boolean);
  return (words.length > 1 ? words[0][0] + words[1][0] : name.slice(0, 2)).toUpperCase();
}

/// A number of unread messages or mentions, as a badge; its words are in
/// the label of what it marks.
function Count({ n }: { n: number }) {
  return n > 0 ? <span className="count" aria-hidden="true">{n > 99 ? "99+" : n}</span> : null;
}

/// A channel's unread state in words, for its label.
function unreadWords(b: Badge): string {
  return b.mentions ? `, ${plural(b.mentions, "mention")}, unread` : ", unread";
}

/// "3 mentions", for labels.
function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

function ServerRail({ screen, onAdd }: { screen: Screen; onAdd: () => void }) {
  const waiting = screen.home?.conversations.reduce((n, c) => n + (c.unread ? c.count : 0), 0) ?? 0;
  return (
    <nav className="rail" aria-label="Servers">
      <button
        className={screen.atHome ? "server home active" : "server home"}
        aria-label={`Home${waiting ? `, ${plural(waiting, "unread message")}` : ""}${screen.home?.requests.length ? ", news" : ""}`}
        aria-current={screen.atHome ? "page" : undefined}
        title="Home: friends and conversations"
        onClick={() => void client.request({ op: "home" })}
      >
        <HomeIcon size={20} />
        {!screen.atHome && (waiting > 0 || !!screen.home?.requests.length) && <span className="dot" aria-hidden="true" />}
        <Count n={waiting} />
      </button>
      <ul>
        {screen.servers.map((s: ServerTab) => {
          const name = s.name ?? serverName(s.host);
          const label = `${name}${s.mentions ? `, ${plural(s.mentions, "mention")}` : ""}${s.unread ? ", new messages" : ""}${s.connection === "offline" ? ", offline" : ""}`;
          return (
            <li key={s.host}>
              <button
                className={s.host === screen.host && !screen.atHome ? "server active" : "server"}
                aria-current={s.host === screen.host && !screen.atHome ? "page" : undefined}
                title={`${name} (${serverName(s.host)})`}
                onClick={() => void client.request({ op: "switch", host: s.host })}
              >
                {/* The initials stand in for the server's picture, so they
                    are named as one, by the server's name. */}
                <span role="img" aria-label={label}>
                  {initials(name)}
                </span>
                {s.unread && <span className="dot" aria-hidden="true" />}
                <Count n={s.mentions} />
              </button>
            </li>
          );
        })}
      </ul>
      <button className="server add" onClick={onAdd} aria-label="Add a server" title="Add a server">
        <PlusIcon size={20} />
      </button>
    </nav>
  );
}

/// Joining a server from an invite link someone sent.
function AddServer({ onClose }: { onClose: () => void }) {
  const [link, setLink] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [invite, setInvite] = useState<{ host: string; code: string } | null>(null);
  if (invite) return <JoinDialog host={invite.host} code={invite.code} onClose={onClose} />;
  function next(event: FormEvent) {
    event.preventDefault();
    const parsed = parseInvite(link);
    if (!parsed) {
      setError(`That isn't an invite link. They look like ${location.protocol}//chat.example/invite#…`);
      return;
    }
    setInvite(parsed);
  }
  return (
    <Dialog title="Add a server" onClose={onClose}>
      <form onSubmit={next} className="stack">
        <label>
          <span>Invite link</span>
          <input value={link} onChange={(e) => setLink(e.target.value)} placeholder="Paste the link you were sent" autoFocus />
        </label>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" type="submit" disabled={!link.trim()}>
            Continue
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/// An invite's community, and joining it with this account.
function JoinDialog({ host, code, onJoin, onClose }: { host: string; code: string; onJoin?: () => void; onClose: () => void }) {
  const [preview, setPreview] = useState<{ name: string; member_count: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  useEffect(() => {
    client
      .request<{ name: string; member_count: number }>({ op: "preview", inviteCode: code, host })
      .then(setPreview)
      .catch((e: Error) => setError(e.message));
  }, [host, code]);
  async function join() {
    onJoin?.();
    setWorking(true);
    setError(null);
    try {
      await client.request({ op: "join", host, inviteCode: code });
      onClose();
    } catch (e) {
      setWorking(false);
      setError((e as Error).message);
    }
  }
  function cancel() {
    if (working) void client.request({ op: "cancelJoin", host, inviteCode: code });
    onClose();
  }
  return (
    <Dialog title={preview ? `Join ${preview.name}` : "Join a server"} onClose={cancel}>
      <div className="stack">
        {preview && (
          <p className="muted">
            {preview.name} is on <strong>{serverName(host)}</strong> and has {preview.member_count}{" "}
            {preview.member_count === 1 ? "member" : "members"}. You'll join with the account you have; your messages there are
            end-to-end encrypted.
          </p>
        )}
        {!preview && !error && <p className="muted">Looking up the invite…</p>}
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="actions">
          <button onClick={cancel}>Cancel</button>
          <button className="primary" onClick={() => void join()} disabled={!preview || working}>
            {working ? "Joining…" : preview ? `Join ${preview.name}` : "Join"}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

// -- Chat ---------------------------------------------------------------------

/// Channels the member can see, grouped by category; a category with
/// nothing visible in it shows only to those who can add channels to it.
function sortedChannels(
  channels: Channel[],
  categories: { id: number; name: string; position: number }[],
  showEmpty: boolean,
) {
  const groups: { id: number | null; name: string | null; channels: Channel[] }[] = [];
  const visible = channels.filter((c) => c.canView).sort((a, b) => a.position - b.position || a.id - b.id);
  const loose = visible.filter((c) => c.category === null || !categories.some((k) => k.id === c.category));
  if (loose.length) groups.push({ id: null, name: null, channels: loose });
  for (const k of [...categories].sort((a, b) => a.position - b.position || a.id - b.id)) {
    const inside = visible.filter((c) => c.category === k.id);
    if (inside.length || showEmpty) groups.push({ id: k.id, name: k.name, channels: inside });
  }
  return groups;
}

type Open =
  | { dialog: "settings" }
  | { dialog: "invite" }
  | { dialog: "createChannel"; category: number | null }
  | { dialog: "createCategory" }
  | { dialog: "category"; id: number }
  | { dialog: "channel"; id: number }
  | { dialog: "member"; id: string }
  | { dialog: "members" }
  | { dialog: "search" }
  | { dialog: "reports" }
  | { dialog: "report"; message: ChatMessage; name: string }
  | null;

/// Why this account isn't in the community shown, and how to come back.
function OutOfCommunity({
  screen,
  tab,
  onJoin,
}: {
  screen: Screen;
  tab: ServerTab;
  onJoin: () => void;
}) {
  const name = screen.view?.community?.name;
  const about = {
    left: "You left this community. You can come back with an invite link.",
    removed: "You were removed from this community. To come back, ask someone in it for an invite link.",
    banned: "You were banned from this community. No invite link works until someone who manages it lifts the ban.",
    out: "You're out of this community. To come back, ask someone in it for an invite link.",
    never: "To join it, ask someone in it for an invite link.",
  };
  const title = tab.out === "never" ? `You're not in ${serverName(screen.host)}'s community` : `You're no longer in ${name ?? `${serverName(screen.host)}'s community`}`;
  return (
    <Centered>
      <Logo />
      {/* Keys or a move this device heard of may be why. */}
      <MoveNotices home={screen.home} />
      <h1>{title}</h1>
      <p className="muted">{about[tab.out!]}</p>
      {screen.notice && (
        <p className="error" role="alert">
          {screen.notice}
        </p>
      )}
      <div className="row">
        {!tab.home && <RemoveServer host={screen.host} name={name ?? serverName(screen.host)} />}
        {tab.out !== "banned" && (
          <button className="primary" onClick={onJoin}>
            Use an invite link…
          </button>
        )}
      </div>
    </Centered>
  );
}

/// Takes a server that isn't the account's home off the list of every device.
function RemoveServer({ host, name }: { host: string; name: string }) {
  return (
    <button
      className="danger"
      onClick={() => {
        if (confirm(`Remove ${name} from your servers? The messages your devices kept of it are deleted.`)) {
          void client.request({ op: "forget", host });
        }
      }}
    >
      Remove from your servers
    </button>
  );
}

function Chat({ screen, onJoin }: { screen: Screen; onJoin: () => void }) {
  const [open, setOpen] = useState<Open>(null);
  const community = screen.view?.community ?? null;
  const manageChannels = community ? can(community.permissions, P.manageChannels) : false;
  const editChannels = community ? manageChannels || can(community.permissions, P.manageRoles) : false;
  const groups = useMemo(
    () => (community ? sortedChannels(community.channels, community.categories, manageChannels) : []),
    [community, manageChannels],
  );
  const firstText = groups.flatMap((g) => g.channels).find((c) => c.kind === "text");
  const [selected, setSelected] = useState<number | null>(null);
  // On a screen with room for one pane, which one shows (see `.app[data-pane]`).
  const [pane, setPane] = useState<Pane>("main");
  const paneApp = usePaneFocus(pane);
  const [focus, setFocus] = useState<Focus | null>(null);
  /// The thread open in place of its channel, by its root's id.
  const [thread, setThread] = useState<{ channel: number; root: number } | null>(null);
  const channel =
    community?.channels.find((c) => c.id === selected && c.canView && c.kind === "text") ?? firstText ?? null;
  const members = useMemo(() => new Map((community?.members ?? []).map((m) => [m.id, m])), [community]);
  useIncomingSound(screen.messages, screen.view?.me, channel?.id ?? null);
  useViewing(screen.host, channel?.id ?? null);
  const showChannel = (id: number) => {
    setSelected(id);
    setPane("main");
    setFocus(null);
    setThread(null);
  };
  useWantedChannel(screen.host, showChannel);
  useTitle(community ? (channel ? `#${channel.name} · ${community.name}` : community.name) : null, unreadCount(screen));
  useChannelKeys(
    useMemo(() => groups.flatMap((g) => g.channels).filter((c) => c.kind === "text").map((c) => c.id), [groups]),
    channel?.id ?? null,
    (id) => !!screen.badges[id],
    showChannel,
  );

  if (!community && screen.halted) {
    const home = screen.servers.find((s) => s.host === screen.host)?.home ?? true;
    return (
      <Centered>
        <Logo />
        <h1>This server can't be opened</h1>
        <p className="error">{screen.halted}</p>
        {!home && (
          <div className="row">
            <RemoveServer host={screen.host} name={serverName(screen.host)} />
          </div>
        )}
      </Centered>
    );
  }
  const tab = screen.servers.find((s) => s.host === screen.host);
  if (tab?.out) return <OutOfCommunity screen={screen} tab={tab} onJoin={onJoin} />;
  if (!community) {
    return (
      <Centered>
        <p className="muted">
          {screen.connection === "online" ? "Loading your community…" : "Connecting…"}
        </p>
        {screen.notice && <p className="error">{screen.notice}</p>}
      </Centered>
    );
  }
  const owner = community.members.find((m) => m.id === screen.view?.me)?.owner ?? false;
  const close = () => setOpen(null);
  openReport = (message, name) => setOpen({ dialog: "report", message, name });
  return (
    <div className="app" data-pane={pane} ref={paneApp}>
      <aside className="sidebar">
        <header className="community">
          <h2>{community.name}</h2>
          {mayManage(community.permissions) && (
            <button className="icon-button" onClick={() => setOpen({ dialog: "settings" })} aria-label="Community settings" title="Community settings">
              <SettingsIcon size={16} />
            </button>
          )}
          {!owner && (
            <button
              className="icon-button"
              onClick={() => {
                if (confirm(`Leave ${community.name}? You can come back with an invite, but the messages your devices kept of it are deleted.`)) void client.request({ op: "leave" });
              }}
              aria-label={`Leave ${community.name}`}
              title="Leave community"
            >
              <LogOutIcon size={16} />
            </button>
          )}
        </header>
        {(can(community.permissions, P.createInvite) || community.moderates) && (
          <ul className="sidebar-actions">
            {can(community.permissions, P.createInvite) && (
              <li className="channel-row">
                <button className="channel" onClick={() => setOpen({ dialog: "invite" })}>
                  <span className="sigil" aria-hidden="true">
                    <UsersIcon size={16} />
                  </span>
                  <span className="channel-name">Invite people</span>
                </button>
              </li>
            )}
            {community.moderates && (
              <li className="channel-row">
                <button className={screen.reports?.length ? "channel unread" : "channel"} onClick={() => setOpen({ dialog: "reports" })}>
                  <span className="sigil" aria-hidden="true">
                    <FlagIcon size={16} />
                  </span>
                  <span className="channel-name">Reports</span>
                  {!!screen.reports?.length && (
                    <>
                      <span className="visually-hidden">{` (${screen.reports.length})`}</span>
                      <Count n={screen.reports.length} />
                    </>
                  )}
                </button>
              </li>
            )}
          </ul>
        )}
        <nav aria-label="Channels">
          {(manageChannels || groups[0]?.id === null) && (
            <h3 className="category">
              <span>Channels</span>
              {manageChannels && (
                <span className="row-actions">
                  <button
                    className="icon-button small"
                    onClick={() => setOpen({ dialog: "createChannel", category: null })}
                    aria-label="Create channel"
                    title="Create channel"
                  >
                    <PlusIcon size={16} />
                  </button>
                  <button
                    className="icon-button small"
                    onClick={() => setOpen({ dialog: "createCategory" })}
                    aria-label="Create category"
                    title="Create category"
                  >
                    <FolderPlusIcon size={16} />
                  </button>
                </span>
              )}
            </h3>
          )}
          {groups.map((g) => (
            <section key={g.id ?? "loose"}>
              {g.name && g.id !== null && (
                <h3 className="category">
                  <span>{g.name}</span>
                  {manageChannels && (
                    <span className="row-actions">
                      <button
                        className="icon-button small"
                        onClick={() => setOpen({ dialog: "createChannel", category: g.id })}
                        aria-label={`Create channel in ${g.name}`}
                        title="Create channel"
                      >
                        <PlusIcon size={16} />
                      </button>
                      <button
                        className="icon-button small"
                        onClick={() => setOpen({ dialog: "category", id: g.id! })}
                        aria-label={`Edit category ${g.name}`}
                        title="Edit category"
                      >
                        <SettingsIcon size={16} />
                      </button>
                    </span>
                  )}
                </h3>
              )}
              <ul>
                {g.channels.map((c) => (
                  <li key={c.id} className="channel-row">
                    {c.kind === "text" ? (
                      <button
                        className={`channel${c.id === channel?.id ? " active" : ""}${screen.badges[c.id] && c.id !== channel?.id ? " unread" : ""}`}
                        onClick={() => showChannel(c.id)}
                        aria-current={c.id === channel?.id ? "page" : undefined}
                      >
                        <span className="sigil" aria-hidden="true">
                          {c.forum ? <ForumIcon size={16} /> : <HashIcon size={16} />}
                        </span>
                        <span className="channel-name">{c.name}</span>
                        {c.forum && <span className="visually-hidden"> (forum)</span>}
                        {c.id !== channel?.id && screen.badges[c.id] && (
                          <>
                            <span className="visually-hidden">{unreadWords(screen.badges[c.id])}</span>
                            <Count n={screen.badges[c.id].mentions} />
                          </>
                        )}
                      </button>
                    ) : (
                      <VoiceChannel channel={c} host={screen.host} members={members} />
                    )}
                    {editChannels && (
                      <button
                        className="icon-button small edit"
                        onClick={() => setOpen({ dialog: "channel", id: c.id })}
                        aria-label={`Edit ${c.kind === "text" ? "#" : ""}${c.name}`}
                        title="Edit channel"
                      >
                        <SettingsIcon size={16} />
                      </button>
                    )}
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </nav>
        <CallBar />
        <Me screen={screen} members={members} />
      </aside>
      <main className="conversation">
        <OnePaneCallBar />
        <CallVideos where={screen.host} members={members} />
        {screen.connection !== "online" && (
          <div className="banner" role="status">
            {screen.connection === "connecting" ? "Connecting…" : "Offline. Reconnecting…"}
          </div>
        )}
        {screen.renamed && <RenamedBanner {...screen.renamed} />}
        {screen.recovery && <RecoveryBanner key={screen.recovery} recovery={screen.recovery} until={screen.recoveryUntil} />}
        {screen.callCheck && screen.view?.member && <CallCheck host={screen.host} community={community} />}
        <MoveNotices home={screen.home} />
        {screen.warning && (
          <div className="banner" role="status">
            {screen.warning}
          </div>
        )}
        {channel ? (
          <Conversation
            key={`${channel.id}:${thread?.channel === channel.id ? thread.root : ""}`}
            channel={channel}
            screen={screen}
            where={screen.host}
            members={members}
            roles={community.roles}
            me={screen.view?.me}
            reportAs={screen.view?.me}
            verification={screen.view?.community?.verification}
            verifyWait={screen.view?.community?.verifyWait}
            webhooks={screen.view?.community?.webhooks ?? NO_WEBHOOKS}
            onMembers={() => setOpen({ dialog: "members" })}
            onBack={() => setPane("list")}
            backLabel="Channels"
            onSearch={() => setOpen({ dialog: "search" })}
            focus={focus?.channel === channel.id ? focus : null}
            // The count is the channel's; a thread shows only some of it.
            unread={thread?.channel === channel.id ? 0 : (screen.badges[channel.id]?.count ?? 0)}
            community={{
              pins: screen.pins[channel.id] ?? null,
              loaded: screen.loaded[channel.id] ?? [],
              root: thread?.channel === channel.id ? thread.root : null,
              onThread: (root) => {
                setThread(root === null ? null : { channel: channel.id, root });
                if (root !== null) void client.request({ op: "openThread", channel: channel.id, root });
              },
            }}
          />
        ) : (
          <div className="empty">
            <BackButton label="Channels" onClick={() => setPane("list")} />
            No text channels you can see yet.
            {screen.notice && (
              <p className="notice" role="alert">
                {screen.notice}
              </p>
            )}
          </div>
        )}
      </main>
      <aside className="members" aria-label="Members">
        <MemberList
          community={community}
          channel={channel}
          contacts={screen.contacts}
          onPick={(id) => setOpen({ dialog: "member", id })}
        />
      </aside>
      {open?.dialog === "members" && (
        <Dialog title="Members" onClose={close}>
          <div className="members-dialog">
            <MemberList
              community={community}
              channel={channel}
              contacts={screen.contacts}
              onPick={(id) => setOpen({ dialog: "member", id })}
            />
          </div>
        </Dialog>
      )}
      {open?.dialog === "search" && (
        <SearchDialog
          scope={community.name}
          channels={community.channels}
          members={members}
          webhooks={screen.view?.community?.webhooks}
          onPick={(hit) => {
            setSelected(hit.channel);
            setFocus({ channel: hit.channel, id: hit.id });
            close();
          }}
          onClose={close}
        />
      )}
      {open?.dialog === "settings" && <CommunitySettings client={client} screen={screen} community={community} onClose={close} />}
      {open?.dialog === "report" && <ReportDialog message={open.message} name={open.name} onClose={close} />}
      {open?.dialog === "reports" && (
        <ReportsDialog
          screen={screen}
          community={community}
          members={members}
          onMember={(id) => setOpen({ dialog: "member", id })}
          onClose={close}
        />
      )}
      {open?.dialog === "invite" && <InviteDialog client={client} screen={screen} standing={screen.inviteLink} onClose={close} />}
      {open?.dialog === "createChannel" && (
        <CreateChannel client={client} screen={screen} community={community} category={open.category} onClose={close} />
      )}
      {open?.dialog === "createCategory" && <CreateCategory client={client} screen={screen} onClose={close} />}
      {open?.dialog === "category" &&
        (() => {
          const k = community.categories.find((x) => x.id === open.id);
          return k ? <CategorySettings client={client} screen={screen} community={community} category={k} onClose={close} /> : null;
        })()}
      {open?.dialog === "channel" &&
        (() => {
          const c = community.channels.find((x) => x.id === open.id);
          return c ? <ChannelSettings client={client} screen={screen} community={community} channel={c} onClose={close} /> : null;
        })()}
      {open?.dialog === "member" &&
        (() => {
          const m = members.get(open.id);
          return m ? (
            <MemberCard
              client={client}
              screen={screen}
              community={community}
              member={m}
              onClose={close}
              profile={<MemberProfile member={m} />}
            />
          ) : null;
        })()}
    </div>
  );
}

/// Who can see `channel`, as the member list shows them: online members
/// under their highest hoisted role, then the other online members, then
/// those offline.
function memberGroups(community: Community, channel: Channel | null) {
  const listed = community.members.filter((m) => !channel?.viewers || channel.viewers.includes(m.id));
  const hoisted = community.roles.filter((r) => r.hoist && !r.everyone);
  const groups: { key: string; title: string; members: Member[] }[] = hoisted.map((r) => ({
    key: `r${r.id}`,
    title: r.name,
    members: [],
  }));
  const online: Member[] = [];
  const offline: Member[] = [];
  for (const m of listed) {
    if (!m.online) {
      offline.push(m);
      continue;
    }
    const top = hoisted.findIndex((r) => m.roles.includes(r.id));
    (top >= 0 ? groups[top].members : online).push(m);
  }
  groups.push({ key: "online", title: "Online", members: online }, { key: "offline", title: "Offline", members: offline });
  const byName = (a: Member, b: Member) => Number(b.owner) - Number(a.owner) || label(a).localeCompare(label(b));
  return groups.filter((g) => g.members.length).map((g) => ({ ...g, members: g.members.sort(byName) }));
}

function MemberList({
  community,
  channel,
  contacts,
  onPick,
}: {
  community: Community;
  channel: Channel | null;
  contacts: Contacts;
  onPick: (id: string) => void;
}) {
  const groups = memberGroups(community, channel);
  return (
    <>
      {groups.map((g) => (
        <section key={g.key} aria-label={`${g.title}, ${g.members.length}`}>
          <h3>
            {g.title} — {g.members.length}
          </h3>
          <ul>
            {g.members.map((m) => {
              const color = roleColor(community.roles, m.roles);
              return (
                <li key={m.id}>
                  <button
                    className={m.online ? "member" : "member offline"}
                    title={m.address}
                    onClick={() => onPick(m.id)}
                  >
                    <Avatar name={label(m)} address={m.address} />
                    <MemberName member={m} />
                    <VerifiedBadge identity={m.id} contacts={contacts} />
                    {m.owner && (
                      <span className="badge" title="Owner">
                        owner
                      </span>
                    )}
                    {color && <span className="swatch" aria-hidden="true" ref={(el) => el?.style.setProperty("--swatch", color)} />}
                  </button>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </>
  );
}

/// The colour of a member's highest coloured role, shown as a dot beside
/// their name rather than as the name's colour, which a chosen colour
/// could make unreadable.
function roleColor(roles: { id: number; color: number }[], held: number[]): string | null {
  const top = roles.find((r) => r.color && held.includes(r.id));
  return top ? colorOf(top.color) : null;
}

/// A member's name, with their status line beneath it where their profile
/// has one.
function MemberName({ member }: { member: Member }) {
  const status = useProfile(profiles, member.address)?.profile.status;
  return (
    <span className="member-text">
      <span className="member-name">{label(member)}</span>
      {status && <small className="member-status">{status}</small>}
    </span>
  );
}

function label(m: Member | undefined): string {
  return m ? m.nickname || m.name : "Someone";
}

/// Someone who was in a conversation, by what this device last knew.
function former(id: string, p: { name: string; address?: string }): Member {
  return {
    id,
    identity: id,
    memberKey: false,
    name: p.name,
    address: p.address ?? "",
    nickname: "",
    owner: false,
    roles: [],
    timeoutUntil: 0,
    online: false,
    joinedAt: 0,
    unverified: false,
    former: true,
    bot: null,
  };
}

/// A person's picture where their profile has one, else their initial on
/// a colour taken from their name.
function Avatar({ name, address, large }: { name: string; address?: string; large?: boolean }) {
  const shown = useProfile(profiles, address);
  if (shown?.picture) {
    return <img className={large ? "avatar large" : "avatar"} src={shown.picture} alt="" aria-hidden="true" />;
  }
  return <Initial name={name} large={large} />;
}

function Initial({ name, large }: { name: string; large?: boolean }) {
  let hash = 0;
  for (const ch of name) hash = (hash * 31 + ch.codePointAt(0)!) >>> 0;
  const hue = hash % 360;
  return (
    <span
      className={large ? "avatar large" : "avatar"}
      data-hue={hue}
      aria-hidden="true"
      ref={(el) => el?.style.setProperty("--hue", String(hue))}
    >
      {[...name][0]?.toUpperCase() ?? "?"}
    </span>
  );
}

/// A voice channel: joins its call, and lists who is in it. While this
/// device is in the call, the list is the call's group, which says who
/// can hear; otherwise it is the server's word.
function VoiceChannel({ channel, host, members }: { channel: Channel; host: string; members: Map<string, Member> }) {
  const { call } = useCall();
  const here = call?.where === host && call.channel === channel.id ? call : null;
  // Not in the call: who is in it, by the server's word.
  const people = channel.voice.map((p) => ({ key: p.device, name: label(members.get(p.identity)) }));
  return (
    <div className="voice-channel">
      <button
        className={here ? "channel active" : "channel"}
        disabled={!channel.canConnect}
        title={channel.canConnect ? undefined : "You can't join this channel's calls"}
        aria-label={here ? `${channel.name}, you're in this call` : `Join ${channel.name}`}
        onClick={() => {
          if (!here) void calls.join(host, channel.id, channel.name, channel);
        }}
      >
        <span className="sigil" aria-hidden="true">
          <SpeakerIcon size={16} />
        </span>
        <span className="channel-name">{channel.name}</span>
      </button>
      {here && here.participants.length > 0 ? (
        <ul className="voice-people" aria-label={`In ${channel.name}`}>
          {here.participants.map((p) => {
            const name = p.identity ? label(members.get(p.identity)) : "Joining…";
            return <CallPerson key={p.device} person={p} name={name} avatar={<Avatar name={name} />} />;
          })}
        </ul>
      ) : (
        people.length > 0 && (
          <ul className="voice-people" aria-label={`In ${channel.name}`}>
            {people.map((p) => (
              <li key={p.key}>
                <Avatar name={p.name} />
                <span>{p.name}</span>
              </li>
            ))}
          </ul>
        )
      )}
    </div>
  );
}

/// Starts or joins a conversation's call.
function CallButton({
  conversation,
  title,
  channel,
  call,
}: {
  conversation: string;
  title: string;
  channel: Channel;
  call: ConversationCall | null;
}) {
  const { call: live } = useCall();
  if (live?.where === conversation && live.channel === channel.id) return null;
  // A call this account is in on another device is joined all the same.
  const joining = call !== null;
  return (
    <span className="call-start">
      {joining && !call.mine && <span className="call-status">Call in progress</span>}
      <button
        className={joining ? undefined : "icon-button"}
        disabled={!channel.canConnect}
        title={channel.canConnect ? (joining ? undefined : "Call") : "You can't call in this conversation"}
        aria-label={joining ? "Join the call" : "Call"}
        onClick={() => void calls.join(conversation, channel.id, title, channel)}
      >
        <PhoneIcon size={joining ? 16 : 18} />
        {joining && "Join"}
      </button>
    </span>
  );
}

/// Who is in the conversation's call, while this device is in it.
function CallPeople({ where, channel, members }: { where: string; channel: number; members: Map<string, Member> }) {
  const { call } = useCall();
  if (call?.where !== where || call.channel !== channel) return null;
  return (
    <ul className="call-people voice-people" aria-label="In this call">
      {call.participants.map((p) => {
        const name = p.identity ? label(members.get(p.identity)) : "Joining…";
        return <CallPerson key={p.device} person={p} name={name} avatar={<Avatar name={name} />} />;
      })}
    </ul>
  );
}

/// How long a conversation's call rings for those not in it.
const RING_MS = 60_000;

/// A conversation's call rings for a minute after it starts, wherever the
/// app is, until this account joins it on any device or declines it here.
function Ringing({ conversations }: { conversations: ConversationTab[] }) {
  const { call: live } = useCall();
  const [declined, setDeclined] = useState<Set<string>>(new Set());
  const [now, setNow] = useState(Date.now());
  const ringing = conversations.filter(
    (c) =>
      c.call &&
      !c.call.mine &&
      c.call.canConnect &&
      c.call.startedAt !== null &&
      now - c.call.startedAt < RING_MS &&
      !declined.has(`${c.key} ${c.call.startedAt}`) &&
      live?.where !== c.key,
  );
  const next = Math.min(...ringing.map((c) => c.call!.startedAt! + RING_MS));
  useEffect(() => {
    if (!Number.isFinite(next)) return;
    const t = setTimeout(() => setNow(Date.now()), Math.max(0, next - Date.now()) + 50);
    return () => clearTimeout(t);
  }, [next]);
  // Screens arrive often; take the time afresh with each.
  useEffect(() => setNow(Date.now()), [conversations]);
  useRingTone(ringing.length > 0);
  const c = ringing[0];
  const call = c?.call ?? null;
  const caller = call?.names[0] ?? "Someone";
  const text = !c ? "" : c.kind === "group" ? `${caller} is calling ${c.name}` : `${caller} is calling`;
  // The announcement goes to a live region that is always there, since a
  // region added with its text may not be read out.
  const announce = (
    <div className="sr-only" aria-live="assertive">
      {text}
    </div>
  );
  if (!c || !call) return announce;
  return (
    // Not a modal dialog: it takes no focus from what the person is typing.
    <>
      {announce}
      <section className="ringing" role="region" aria-label="Incoming call">
        <Avatar name={c.kind === "group" ? c.name : caller} />
        <div>
          <strong>{text}</strong>
          <small className="muted">End-to-end encrypted</small>
        </div>
        <div className="row">
          <button
            className="danger"
            onClick={() => setDeclined((d) => new Set(d).add(`${c.key} ${call.startedAt}`))}
          >
            <PhoneOffIcon size={16} />
            Decline
          </button>
          <button
            className="primary accept"
            onClick={() => {
              void client.request({ op: "home", conversation: c.key });
              void calls.join(c.key, call.channel, c.name, call);
            }}
          >
            <PhoneIcon size={16} />
            Join
          </button>
        </div>
      </section>
    </>
  );
}

/// Rings while `on` (sounds.ts's `startRing`). A browser that hasn't yet
/// heard from the person here may keep it silent; the ring shows either
/// way.
function useRingTone(on: boolean) {
  useEffect(() => (on ? startRing() : undefined), [on]);
}

/// The cameras shown in the call this device is in, this device's own
/// included, above whatever is open.
function CallVideos({ where, members }: { where: string | null; members: Map<string, Member> }) {
  const { call } = useCall();
  if (!call) return null;
  // Names are known where the call's members are shown.
  const names = call.where === where ? members : new Map<string, Member>();
  const name = (p: CallState["participants"][number]) =>
    p.identity && names.has(p.identity) ? label(names.get(p.identity)) : "Someone";
  const screens = call.participants.filter((p) => p.screen);
  const cameras = call.participants.filter((p) => p.video);
  if (screens.length === 0 && cameras.length === 0) return null;
  return (
    <section className="call-videos" aria-label="Video">
      {screens.map((p) => (
        <ScreenTile key={`screen ${p.device}`} track={p.screen!} name={p.me ? "Your screen" : `${name(p)}'s screen`} />
      ))}
      {cameras.map((p) => (
        <figure key={p.device} className={p.speaking ? "speaking" : undefined}>
          <VideoTrack track={p.video!} mirrored={p.me} />
          <figcaption>{p.me ? "You" : name(p)}</figcaption>
        </figure>
      ))}
    </section>
  );
}

/// A shared screen: shown whole, never cropped, with a button that fills
/// the screen with it.
function ScreenTile({ track, name }: { track: MediaStreamTrack; name: string }) {
  const ref = useRef<HTMLElement>(null);
  return (
    <figure ref={ref} className="screen">
      <VideoTrack track={track} mirrored={false} />
      <figcaption>{name}</figcaption>
      {document.fullscreenEnabled && (
        <button
          type="button"
          className="icon-button full-screen"
          aria-label={`Show ${name} full screen`}
          title="Full screen"
          onClick={() => void ref.current?.requestFullscreen().catch(() => undefined)}
        >
          <MaximizeIcon size={16} />
        </button>
      )}
    </figure>
  );
}

function VideoTrack({ track, mirrored }: { track: MediaStreamTrack; mirrored: boolean }) {
  const ref = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const video = ref.current;
    if (!video) return;
    video.srcObject = new MediaStream([track]);
    return () => {
      video.srcObject = null;
    };
  }, [track]);
  return <video ref={ref} autoPlay playsInline muted className={mirrored ? "mirrored" : undefined} />;
}

/// Which pane shows where the screen has room for one: the list of
/// channels or conversations, or what is open.
type Pane = "list" | "main";

/// Keeps focus in view as one pane replaces the other (on a phone): the
/// control that switched them is hidden with its pane, so focus moves to
/// the heading of what opened, or to the current item of the list. Returns
/// the ref for the `.app` element.
function usePaneFocus(pane: Pane) {
  const app = useRef<HTMLDivElement>(null);
  const shown = useRef(pane);
  useEffect(() => {
    if (shown.current === pane) return;
    shown.current = pane;
    const focused = document.activeElement as HTMLElement | null;
    if (focused && focused !== document.body && focused.offsetParent !== null) return;
    const target =
      pane === "main"
        ? app.current?.querySelector<HTMLElement>(".conversation h2")
        : (app.current?.querySelector<HTMLElement>('.sidebar [aria-current="page"]') ??
          app.current?.querySelector<HTMLElement>(".sidebar button"));
    if (!target) return;
    if (target.tagName === "H2") target.tabIndex = -1;
    target.focus();
  }, [pane]);
  return app;
}

/// Goes back to the list, where the screen has room for one pane only.
function BackButton({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <button type="button" className="icon-button back one-pane-only" onClick={onClick} aria-label={label} title={label}>
      <ChevronLeftIcon size={20} />
    </button>
  );
}

/// The call's controls above what is open, where the screen has room for
/// one pane and so hides the list that holds them otherwise.
function OnePaneCallBar() {
  const { call, error } = useCall();
  if (!call && !error) return null;
  return (
    <div className="one-pane-only pane-call">
      <CallBar />
    </div>
  );
}

/// The call this device is in, wherever it is: mute, deafen and leave.
function CallBar() {
  const { call, error } = useCall();
  if (!call) {
    return error ? (
      <div className="call-bar" role="alert">
        {error}
      </div>
    ) : null;
  }
  return <ActiveCall calls={calls} call={call} error={error} />;
}

function Me({ screen, members }: { screen: Screen; members: Map<string, Member> }) {
  const me = screen.view ? members.get(screen.view.me) : undefined;
  // The address this device goes by: a log can name another, which the
  // person is asked about first.
  return me ? <Account name={label(me)} address={screen.home?.address ?? me.address} /> : null;
}

/// A member's picture, status line and description, atop their card.
function MemberProfile({ member }: { member: Member }) {
  const shown = useProfile(profiles, member.address);
  return (
    <div className="profile-head">
      <Avatar name={label(member)} address={member.address} large />
      <ProfileDetails shown={shown} />
    </div>
  );
}

/// A friend's name and address, with their status line where their profile
/// has one, and what is still waited for; `children` (a verified mark, say)
/// follow the name.
function FriendName({
  friend,
  waiting,
  children,
}: {
  friend: { name: string; address: string };
  waiting?: string;
  children?: React.ReactNode;
}) {
  const status = useProfile(profiles, friend.address)?.profile.status;
  return (
    <span className="who">
      <strong>
        {friend.name}
        {children}
      </strong>
      <small className="muted">{friend.address}</small>
      {status && <small className="member-status">{status}</small>}
      {waiting && <small className="muted">{waiting}</small>}
    </span>
  );
}

/// Who is signed in, at the foot of the sidebar, with this device's settings.
function Account({ name, address }: { name: string; address: string }) {
  const [settings, setSettings] = useState(false);
  return (
    <>
      <footer className="me">
        <Avatar name={name} address={address} />
        <div>
          <div className="member-name">{name}</div>
          <div className="fine">{address}</div>
        </div>
        <button className="icon-button" onClick={() => setSettings(true)} aria-label="Settings" title="Settings">
          <SettingsIcon size={16} />
        </button>
      </footer>
      {settings && <Settings onClose={() => setSettings(false)} />}
    </>
  );
}

/// The account's profile and recovery key, and this device's own
/// settings, kept in its browser: its sounds and voice.
function Settings({ onClose }: { onClose: () => void }) {
  const sounds = useSoundSettings();
  const screen = useScreen();
  const home = screen?.home ?? null;
  const [open, setOpen] = useState<"profile" | "recovery" | "check" | null>(null);
  const previews = usePreviewSetting();
  if (open === "profile" && home) {
    return (
      <EditProfile
        client={client}
        profiles={profiles}
        address={home.address}
        displayName={home.displayName}
        onClose={onClose}
      />
    );
  }
  if (open === "recovery") {
    return <NewRecoveryKey client={client} holdsCurrent={screen?.recovery != null} onClose={onClose} />;
  }
  if (open === "check") return <CheckRecoveryKey client={client} onClose={onClose} />;
  return (
    <Dialog title="Settings" onClose={onClose}>
      <div className="stack">
        <h3 className="dialog-section">Your account</h3>
        <Setting name="Profile" about="Your picture, name, status and description.">
          <button type="button" aria-label="Edit profile…" disabled={!home} onClick={() => setOpen("profile")}>
            Edit…
          </button>
        </Setting>
        <RecoverySetting client={client} screen={screen} onCheck={() => setOpen("check")} onReplace={() => setOpen("recovery")} />
        <VoiceSettingsSection />
        <h3 className="dialog-section">Sounds</h3>
        <label className="toggle">
          <input
            type="checkbox"
            checked={sounds.effects}
            onChange={(e) => setSoundSettings({ effects: e.target.checked })}
          />
          <span>
            <strong>Sound effects</strong>
            <small className="muted">
              A soft chime for messages that arrive while you're elsewhere, and sounds for calls, mute and deafen.
            </small>
          </span>
        </label>
        <label className="toggle">
          <input type="checkbox" checked={sounds.ring} onChange={(e) => setSoundSettings({ ring: e.target.checked })} />
          <span>
            <strong>Ring for incoming calls</strong>
            <small className="muted">Plays while a friend or a group is calling you.</small>
          </span>
        </label>
        <Setting name="Sample" about="A new message, as it sounds on this device.">
          <button type="button" aria-label="Play a sample" disabled={!sounds.effects} onClick={() => play("messageIn")}>
            Play
          </button>
        </Setting>
        <NotificationSettings client={client} />
        {canPreview && (
          <>
            <h3 className="dialog-section">Messages</h3>
            <label className="toggle">
              <input type="checkbox" checked={previews} onChange={(e) => setPreviewSetting(e.target.checked)} />
              <span>
                <strong>Link previews</strong>
                <small className="muted">
                  This device fetches the links you write and sends a preview, encrypted, with your message. The sites
                  see this device's address; the people reading never fetch anything.
                </small>
              </span>
            </label>
          </>
        )}
        <p className="fine">These settings and your custom emoji are kept on this device only.</p>
        <CustomEmojiSettings />
        <DeviceLock />
      </div>
    </Dialog>
  );
}

/// Whether this device's stored keys are locked, and setting, changing
/// or turning off the lock: a PIN or passphrase, a passkey, or both (the
/// PIN then the fallback). Changing it asks for the current PIN or
/// passkey, so an unlocked device left alone doesn't give its lock away.
function DeviceLock() {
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
  const read = () => client.request<LockState>({ op: "lockState" }).then(setState, () => setState(null));
  useEffect(() => {
    void read();
    void passkeysLikely().then(setOffered);
  }, []);
  if (!state) return null;
  const locked = state.pin || !!state.passkey;
  const setIdle = (idle: number | null) => {
    client
      .request({ op: "lockIdle", idle })
      .then(() => {
        setState({ ...state, idle });
        dispatchEvent(new Event(LOCK_CHANGED));
      })
      .catch((err: Error) => setError(err.message));
  };
  const close = () => {
    setMode(null);
    setCurrent("");
    setPin("");
    setAgain("");
    setError(null);
    setByPasskey(false);
  };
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
          Use a PIN of at least 6 digits, or a passphrase of at least 8 characters. A passphrase is much harder to
          guess for someone who copies this device's files. If you forget it, this device has to be erased and signed in
          again.
        </p>
      )}
      {mode === "remote" && (
        <p className="muted">
          {state.remote
            ? "This device then unlocks without asking your home server. A copy of its files can be guessed at without limit, at the cost of the PIN's slow check."
            : "Your home server then keeps a share this device needs to unlock, so a copy of its files opens nothing once this device is removed from your account, and after 10 wrong tries since the lock was set. This device can't unlock while your home server can't be reached."}
        </p>
      )}
      {mode === "passkey" && (
        <p className="muted">
          Your browser makes a passkey for this device's lock and asks for it each time the app opens.
          {state.pin ? " Your PIN or passphrase stays as the other way in." : " If you lose it, this device has to be erased and signed in again."}
        </p>
      )}
      {state.pin && !byPasskey ? (
        <label>
          <span>Current PIN or passphrase</span>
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
        <>
          <label>
            <span>{state.pin ? "New PIN or passphrase" : "PIN or passphrase"}</span>
            <input
              type="password"
              value={pin}
              onChange={(e) => setPin(e.target.value)}
              autoComplete="new-password"
              disabled={busy}
            />
          </label>
          <label>
            <span>Again</span>
            <input
              type="password"
              value={again}
              onChange={(e) => setAgain(e.target.value)}
              autoComplete="new-password"
              disabled={busy}
            />
          </label>
        </>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <div className="actions">
        <button type="button" onClick={close} disabled={busy}>
          Cancel
        </button>
        <button
          className={mode === "off" || mode === "removePasskey" || (mode === "remote" && state.remote) ? "danger" : "primary"}
          type="submit"
          disabled={busy || (state.pin && !byPasskey && !current) || (mode === "pin" && (!pin || !again))}
        >
          {busy
            ? "Saving…"
            : mode === "off"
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
                      : "Lock"}
        </button>
      </div>
    </form>
  );
  const ways =
    state.pin && state.passkey
      ? "a passkey, with your PIN or passphrase as the other way in"
      : state.passkey
        ? "a passkey"
        : "a PIN or passphrase";
  return (
    <>
      <h3 className="dialog-section">Lock this device</h3>
      {form ??
        (locked ? (
          <>
            <p className="muted">
              This device is locked with {ways}. It's asked for each time the app opens, before anything kept here can
              be read.
            </p>
            {state.remote && (
              <p className="muted">
                Remote wipe is on: your home server keeps a share this device needs to unlock, which goes when this device
                is removed from your account.
              </p>
            )}
            <label>
              <span>Lock again after</span>
              <select
                value={state.idle === null ? "close" : String(state.idle)}
                onChange={(e) => setIdle(e.target.value === "close" ? null : Number(e.target.value))}
              >
                <option value="5">5 minutes without use</option>
                <option value="15">15 minutes without use</option>
                <option value="60">1 hour without use</option>
                <option value="close">Only when the app closes</option>
              </select>
              <small className="muted">
                While locked, the app connects to nothing: calls don't ring and messages wait until you unlock. Never
                during a call.
              </small>
            </label>
            {error && (
              <p role="alert" className="error">
                {error}
              </p>
            )}
            <Setting name="PIN or passphrase" about={state.pin ? "Opens the app." : "Another way in, beside your passkey."}>
              <button type="button" aria-label={state.pin ? "Change PIN or passphrase…" : "Add a PIN or passphrase…"} onClick={() => setMode("pin")}>
                {state.pin ? "Change…" : "Add…"}
              </button>
            </Setting>
            {state.passkey && state.pin && (
              <Setting name="Passkey" about="Opens the app, with your PIN or passphrase as the other way in.">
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
              <Setting name="Remote wipe" about="Once this device is removed from your account, it can't be unlocked.">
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
              Ask for a PIN, a passphrase or a passkey each time the app opens, so a copy of this device's files opens
              nothing without it.
            </p>
            {offered && (
              <Setting name="Passkey" about="Your fingerprint, face or security key.">
                <button type="button" aria-label="Lock with a passkey…" onClick={() => setMode("passkey")}>
                  Lock…
                </button>
              </Setting>
            )}
            <Setting name="PIN or passphrase" about="Typed each time the app opens.">
              <button type="button" aria-label="Lock with a PIN or passphrase…" onClick={() => setMode("pin")}>
                Lock…
              </button>
            </Setting>
          </>
        ))}
    </>
  );
}

/// A conversation whose server has been out of reach for a week, or that
/// another one replaced: what this device kept of it can be read. A gone
/// group can be started again here with the same friends; a replaced
/// conversation or a gone group can be removed from the list.
function GoneBanner({
  conversation,
  kind,
  gone,
  replaced,
  out,
}: {
  conversation: string;
  kind: "direct" | "group";
  gone: boolean;
  replaced: boolean;
  /// A group this account isn't in: taken out of it, or its join is yet to
  /// be taken or was refused.
  out: "removed" | "waiting" | "refused" | null;
}) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const act = (request: Parameters<typeof client.request>[0]) => {
    setBusy(true);
    setError(null);
    client
      .request(request)
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const [label, about] = replaced
    ? [
        "This conversation was replaced",
        "A new conversation took this one's place. You can still read the messages this device received.",
      ]
    : out === "removed"
      ? [
          "You're no longer in this group",
          "You're no longer in this group. You can still read the messages this device received.",
        ]
      : out === "refused"
        ? [
            "You couldn't join this group",
            "You couldn't join this group. It may be full, its owner may have taken you out, or others were changing it at the same moment. Someone in it can add you again.",
          ]
        : out === "waiting"
          ? ["You haven't joined this group yet", "You haven't joined this group yet. It opens here by itself once you have."]
          : [
              "This conversation's server is gone",
              "This conversation's server is gone: it hasn't been reachable for a week. You can still read the messages this device received.",
            ];
  return (
    <div className="banner" role="region" aria-label={label}>
      <p>{about}</p>
      {/* Until its server answers, this account may be in it already, through
          another device. */}
      {(replaced || (kind === "group" && (gone || out !== "waiting"))) && (
        <div className="row">
          <button
            className="danger"
            disabled={busy}
            onClick={() => {
              if (confirm("Remove this conversation from your list? The messages your devices kept of it are deleted.")) {
                act({ op: "removeConversation", key: conversation });
              }
            }}
          >
            Remove from list
          </button>
          {!replaced && !out && (
            <button className="primary" disabled={busy} onClick={() => act({ op: "restartGroup", key: conversation })}>
              Start a new group
            </button>
          )}
        </div>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/// Which server a conversation is on, and moving it to the home of one of
/// its members, where everyone's app follows it; whether its members'
/// homes keep copies of it (`copies`, null where none could; `keptAtHome`
/// once this account's does), and the servers of its server's network
/// (`network`) besides, those named (`named`) keeping them: any member
/// turns either on or off for all.
function MoveConversation({
  conversation,
  host,
  moveTo,
  copies,
  keptAtHome,
  network,
  named,
}: {
  conversation: string;
  host: string;
  moveTo: string[];
  copies: boolean | null;
  keptAtHome: boolean;
  network: string[];
  named: string[];
}) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const setCopies = (on: boolean) => {
    setBusy("copies");
    setError(null);
    client
      .request({ op: "setReplicas", key: conversation, on })
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(null));
  };
  const setNetworkCopies = (on: boolean) => {
    setBusy("copies");
    setError(null);
    client
      .request({ op: "setNetworkCopies", key: conversation, on })
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(null));
  };
  const move = (to: string) => {
    setBusy(to);
    setError(null);
    client
      .request({ op: "moveConversation", key: conversation, to })
      .then(() => setOpen(false))
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(null));
  };
  return (
    <div className="banner" role="region" aria-label="Conversation's server">
      <p>This conversation is on {host}.</p>
      {copies === true && (
        <div className="row">
          <p>
            {keptAtHome ? "Your home server keeps a copy" : "Its members' home servers keep copies"} of its history, so it can be
            read while {host} is down.
          </p>
          <button disabled={busy !== null} onClick={() => setCopies(false)}>
            Stop keeping copies
          </button>
        </div>
      )}
      {copies === false && (
        <div className="row">
          <p>Its history depends on {host} alone: no member's home server keeps a copy.</p>
          <button disabled={busy !== null} onClick={() => setCopies(true)}>
            Keep copies on members' servers
          </button>
        </div>
      )}
      {named.length > 0 && (
        <div className="row">
          <p>Copies are also kept on {named.join(", ")}.</p>
          <button disabled={busy !== null} onClick={() => setNetworkCopies(false)}>
            Stop keeping copies on the network
          </button>
        </div>
      )}
      {named.length === 0 && network.length > 0 && (
        <div className="row">
          <p>
            {host} is in a network with {network.join(", ")}, which can keep copies of its history.
          </p>
          <button disabled={busy !== null} onClick={() => setNetworkCopies(true)}>
            Keep copies on {host}'s network
          </button>
        </div>
      )}
      {!open && moveTo.length > 0 && (
        <div className="row">
          <button onClick={() => setOpen(true)}>Move it…</button>
        </div>
      )}
      {open && (
        <>
          <p>
            Moving it copies its messages to the new server, then everyone's app follows it there. Do this if {host} is slow or
            unreliable.
          </p>
          <div className="row">
            <button disabled={busy !== null} onClick={() => setOpen(false)}>
              Cancel
            </button>
            {moveTo.map((to) => (
              <button key={to} disabled={busy !== null} onClick={() => move(to)}>
                {busy === to ? `Moving to ${to}…` : `Move this conversation to ${to}`}
              </button>
            ))}
          </div>
        </>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/// On a device whose account moved to another server: it keeps nothing
/// new here, and signing in at the new home goes on with the account.
/// Whoever didn't move it can take it back.
function MovedBanner({ moved, onRefuse }: { moved: NonNullable<HomeScreen["moved"]>; onRefuse: () => void }) {
  const here = serverName(location.host);
  return (
    <div className="banner" role="region" aria-label="Your account moved">
      <p>
        Your account moved to {moved.address}. Sign in there to keep using it on this device: here it only shows what it
        has, and sends nothing to {here}.
        {moved.untold &&
          ` ${here} doesn't know, because this device's sign-in there has ended. It still gives people your old address, so tell them the new one.`}
      </p>
      <div className="row">
        <button className="primary" onClick={() => location.assign(originOf(moved.host))}>
          Sign in at {moved.address.slice(moved.address.lastIndexOf("@") + 1)}
        </button>
        <button onClick={onRefuse}>I didn't move it</button>
      </div>
    </div>
  );
}

/// A move no signed-in device told this device's home of, so whoever holds
/// a copy of the account's key could have made it up. `followed`: an app up
/// to 0.6.2 took it all the same.
function HeardMoveBanner({ address, followed, onRefuse }: { address: string; followed?: boolean; onRefuse: () => void }) {
  const here = serverName(location.host);
  return (
    <div className="banner" role="region" aria-label="Did you move your account?">
      <p>
        <strong>Did you move your account to {address}?</strong> Something signed with your account's keys says so, but
        your server, {here}, has no word of it from you.{" "}
        {followed ? "Until you answer, this device sends nothing there." : "Nothing has changed on this device."} If it
        wasn't you, someone else has your keys.
      </p>
      <div className="row">
        <button onClick={() => client.request({ op: "followMove" })}>I moved it</button>
        <button onClick={onRefuse}>I didn't move it</button>
      </div>
    </div>
  );
}

/// A removal of this device that its home has no word of.
function HeardRemovalBanner({ address, onRefuse }: { address: string | null; onRefuse: () => void }) {
  const [deleting, setDeleting] = useState(false);
  return (
    <div className="banner" role="region" aria-label="Did you remove this device?">
      <p>
        <strong>Did you remove this device from your account?</strong> Something signed with your account's keys says so
        {address && ` and moves the account to ${address}`}, but your server, {serverName(location.host)}, has no word of
        it from you. Nothing was deleted here. If it wasn't you, someone else has your keys.
      </p>
      <div className="row">
        <button onClick={() => setDeleting(true)}>I removed it</button>
        <button onClick={onRefuse}>I didn't remove it</button>
      </div>
      {deleting && <DeleteHere onDelete={() => client.request({ op: "followMove" })} onClose={() => setDeleting(false)} />}
    </div>
  );
}

/// New keys that a log holds, signed with the recovery key, and that no
/// home has from a signed-in device.
function HeardKeysBanner() {
  const [deleting, setDeleting] = useState(false);
  const [notMe, setNotMe] = useState(false);
  return (
    <div className="banner" role="region" aria-label="Did you change your keys?">
      <p>
        <strong>Did you change your account's keys?</strong> Something signed with your recovery key says so, but your
        server, {serverName(location.host)}, has no word of it from you. Nothing was deleted here.
      </p>
      {notMe && (
        <p role="status">
          Then someone else has your recovery key. Keep this device as it is: make a new recovery key, then change your
          keys.
        </p>
      )}
      <div className="row">
        <button onClick={() => setNotMe(true)}>I didn't change them</button>
        <button className="danger" onClick={() => setDeleting(true)}>
          I changed them: delete everything on this device…
        </button>
      </div>
      {deleting && <DeleteHere onDelete={() => client.request({ op: "followKeys" })} onClose={() => setDeleting(false)} />}
    </div>
  );
}

function DeleteHere({ onDelete, onClose }: { onDelete: () => void; onClose: () => void }) {
  return (
    <Dialog title="Delete your account from this device?" onClose={onClose}>
      <div className="stack">
        <p>This device is signed out, and everything it kept is deleted.</p>
        <div className="actions">
          <button onClick={onClose}>Cancel</button>
          <button className="primary danger" onClick={onDelete}>
            Delete
          </button>
        </div>
      </div>
    </Dialog>
  );
}

/// What this device knows of a change to the account that its person may
/// not have made, and the way back, which stays open once there is nothing
/// left to say.
function MoveNotices({ home }: { home: HomeScreen | null }) {
  const [refusing, setRefusing] = useState(false);
  const refuse = () => setRefusing(true);
  const { moved, heardMove: heard } = home ?? {};
  return (
    <>
      {moved && !moved.unsure && <MovedBanner moved={moved} onRefuse={refuse} />}
      {moved?.unsure && <HeardMoveBanner address={moved.address} followed onRefuse={refuse} />}
      {heard?.removed && <HeardRemovalBanner address={heard.address} onRefuse={refuse} />}
      {heard && !heard.removed && heard.address && <HeardMoveBanner address={heard.address} onRefuse={refuse} />}
      {home?.heardKeys && <HeardKeysBanner />}
      {refusing && <RefuseMove onClose={() => setRefusing(false)} />}
    </>
  );
}

/// Takes the account back from a move its person didn't make, then offers
/// new keys, without which whoever made it can do it again.
function RefuseMove({ onClose }: { onClose: () => void }) {
  const [stage, setStage] = useState<"ask" | "working" | "kept" | "keys">("ask");
  const [error, setError] = useState<string | null>(null);
  async function keep() {
    setStage("working");
    setError(null);
    try {
      await client.request({ op: "refuseMove" });
      setStage("kept");
    } catch (e) {
      setError((e as Error).message);
      setStage("ask");
    }
  }
  if (stage === "keys") return <ChangeKeys onClose={onClose} />;
  if (stage === "kept") {
    return (
      <Dialog title="Your account stays" onClose={onClose}>
        <div className="stack">
          <p role="status">
            People find you at the address you had, and every device signed in to your account is on it. One that isn't
            keeps its messages, and asks. Now change your keys: until you do, whoever has a copy of them can do this again
            and act as you.
          </p>
          <div className="actions">
            <button onClick={onClose}>Later</button>
            <button className="primary" onClick={() => setStage("keys")}>
              Change keys…
            </button>
          </div>
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title="Keep your account here" onClose={onClose}>
      <div className="stack">
        <p>
          Your account keeps the address and the devices it had. If you did make the change yourself, close this
          instead.
        </p>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="actions">
          <button onClick={onClose}>Cancel</button>
          <button className="primary" disabled={stage === "working"} onClick={() => void keep()}>
            Keep it here
          </button>
        </div>
      </div>
    </Dialog>
  );
}

/// How long a test call may take to connect before it counts as failed:
/// LiveKit gives up on a peer connection after 15 s.
const CALL_CHECK_MS = 25_000;

/// Offers the owner who just set the server up a short call with no one,
/// which shows whether a browser reaches the call server; a firewall that
/// blocks its ports is the usual reason it doesn't. "Later" hides the offer
/// until the next visit; "Done" and "Skip" end it.
function CallCheck({ host, community }: { host: string; community: View["community"] }) {
  const { call, error } = useCall();
  const [state, setState] = useState<"idle" | "testing" | "works" | "failed">("idle");
  const [hidden, setHidden] = useState(false);
  const [why, setWhy] = useState<string | null>(null);
  /// The failed attempt reached the call server's signalling, so only its
  /// media ports were out of reach.
  const [signalled, setSignalled] = useState(false);
  const voice = community?.channels.find((c) => c.kind === "voice" && c.canConnect) ?? null;
  const channel = voice?.id ?? null;
  const testing = state === "testing";
  /// This attempt's call has begun, so an error after it is this attempt's.
  const began = useRef(false);
  const reached = useRef(false);
  useEffect(() => {
    if (!testing) return;
    const ours = call?.where === host && call.channel === channel;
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
  }, [testing, call, error, host, channel]);
  if (!voice || hidden) return null;
  const test = voice;
  /// Another call is on: a test would end it.
  const busy = !testing && call !== null;
  function start() {
    began.current = false;
    reached.current = false;
    setState("testing");
    setWhy(null);
    // Joined muted: no microphone is asked for.
    void calls.join(host, test.id, test.name, { canSpeak: false, canVideo: false, canShareScreen: false });
  }
  const done = () => void client.request({ op: "callChecked" });
  return (
    <div className="banner call-check" role="region" aria-label="Server check">
      {/* Mounted in every state, so the result is announced when it arrives. */}
      <p role="status">{state === "works" ? "Calls work on this server." : ""}</p>
      {state === "works" ? (
        <>
          <div className="row">
            <button className="primary" onClick={done}>
              Done
            </button>
          </div>
        </>
      ) : state === "failed" ? (
        <>
          <div role="alert">
            {signalled ? (
              <p>
                Calls can't connect to this server yet. The call server answers, but the call itself can't get through:
                allow TCP port 7881 and UDP port 7882 to this machine in its firewall, and check that COMVOIP_PUBLIC_IP in
                the server's .env file is this machine's public address. Then try again.
              </p>
            ) : (
              <>
                <p>
                  Calls can't connect to this server yet. The call server doesn't answer: check that its call service is
                  running (docker compose ps on the server) and that nothing in front of the server blocks its /livekit
                  address. Then try again.
                </p>
                {why && <p className="muted">{why}</p>}
              </>
            )}
          </div>
          {busy && <p className="muted">Leave your call first to test.</p>}
          <div className="row">
            <button onClick={done}>Skip</button>
            <button className="primary" onClick={start} disabled={busy}>
              Try again
            </button>
          </div>
        </>
      ) : (
        <>
          <p>Check that people can call each other here: a short test call, with no one else and no microphone.</p>
          {busy && <p className="muted">Leave your call first to test.</p>}
          <div className="row">
            <button onClick={() => setHidden(true)} disabled={testing}>
              Later
            </button>
            <button className="primary" onClick={start} disabled={testing || busy}>
              {testing ? "Testing…" : "Test a call"}
            </button>
          </div>
        </>
      )}
    </div>
  );
}

/// After a move to a server where the account's name was taken: the name
/// it has there, which the person types to sign in.
function RenamedBanner({ from, address }: { from: string; address: string }) {
  return (
    <div className="banner" role="region" aria-label="Your new name">
      <p>
        Your address is now <strong>{address}</strong>. Someone here already has the name “{from}”: perhaps you, with an
        account from before. Sign in with the new name from now on.
      </p>
      <div className="row">
        <button className="primary" onClick={() => client.request({ op: "renamedRead" })}>
          Got it
        </button>
      </div>
    </div>
  );
}

function RecoveryBanner({ recovery, until }: { recovery: string; until: number }) {
  const [open, setOpen] = useState(false);
  const [hidden, setHidden] = useState(false);
  if (hidden) return null;
  return (
    <div className="banner recovery" role="region" aria-label="Recovery key">
      {open ? (
        <>
          <p>
            Keep this somewhere safe, like a password manager. You need it to lock out a lost device that someone else may be using.
            Until you've saved it, anyone using this device can see it here, and on {new Date(until).toLocaleDateString()} it goes.
            Nobody can give your account another one after that.
          </p>
          <code className="recovery-key">{recovery}</code>
          <div className="row">
            <button onClick={() => navigator.clipboard?.writeText(recovery).catch(() => undefined)}>
              <CopyIcon size={16} />
              Copy
            </button>
            <button className="primary" onClick={() => client.request({ op: "recoverySaved" })}>
              I've saved it
            </button>
          </div>
        </>
      ) : (
        <>
          <p>Save your recovery key, so you can lock out a lost device that someone else may be using.</p>
          <div className="row">
            <button onClick={() => setHidden(true)}>Later</button>
            <button className="primary" onClick={() => setOpen(true)}>
              Show key
            </button>
          </div>
        </>
      )}
    </div>
  );
}

/// The day a message was sent, as its divider in a conversation names it.
function day(seconds: number): string {
  const date = new Date(seconds * 1000);
  const today = new Date();
  const yesterday = new Date(today);
  yesterday.setDate(today.getDate() - 1);
  if (date.toDateString() === today.toDateString()) return "Today";
  if (date.toDateString() === yesterday.toDateString()) return "Yesterday";
  return date.toLocaleDateString([], {
    weekday: "long",
    month: "long",
    day: "numeric",
    year: date.getFullYear() === today.getFullYear() ? undefined : "numeric",
  });
}

function sameDay(a: number, b: number): boolean {
  return new Date(a * 1000).toDateString() === new Date(b * 1000).toDateString();
}

// Made once: a formatter costs far more to make than to use, and a long
// conversation formats two times per message.
const FULL = new Intl.DateTimeFormat(undefined, { dateStyle: "full", timeStyle: "short" });
const CLOCK = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const DATED = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

function full(seconds: number): string {
  return FULL.format(seconds * 1000);
}

/// The time of day alone.
function clock(seconds: number): string {
  return CLOCK.format(seconds * 1000);
}

/// The time of day, with the date unless it is today.
function time(seconds: number): string {
  const date = new Date(seconds * 1000);
  return date.toDateString() === new Date().toDateString() ? CLOCK.format(date) : DATED.format(date);
}

/// Shared so a conversation with no webhooks passes the same list each
/// render, and the memoized message list keeps its rows.
const NO_WEBHOOKS: Webhook[] = [];

/// The name a message shows under when it is a post relayed for one of
/// `webhooks`.
function webhookName(message: { webhook?: number | null } | undefined, webhooks: Webhook[]): string | undefined {
  return message?.webhook != null ? webhooks.find((w) => w.id === message.webhook)?.name : undefined;
}

function Conversation({
  channel,
  screen,
  where,
  members,
  roles = [],
  me,
  webhooks = NO_WEBHOOKS,
  onMembers,
  conversation,
  title,
  call,
  readOnly = null,
  onBack,
  backLabel,
  onSearch,
  onDetails,
  focus = null,
  peer = null,
  community,
  reportAs,
  verification,
  verifyWait: verifyWaitLeft = 0,
  unread = 0,
}: {
  channel: Channel;
  /// The community's webhooks, whose posts show under their names.
  webhooks?: Webhook[];
  screen: Pick<Screen, "messages" | "pending" | "uploads" | "ready" | "earlier" | "banner" | "notice">;
  /// The server's host, or the conversation's key: where its files live.
  where: string;
  members: Map<string, Member>;
  /// The community's roles, highest first; none in a conversation.
  roles?: Role[];
  /// This member's identity.
  me: string | undefined;
  onMembers?: () => void;
  /// A conversation's key, when this is one rather than a community's channel.
  conversation?: string;
  /// Shown in place of the channel's name.
  title?: string;
  /// A conversation's call under way.
  call?: ConversationCall | null;
  /// Its server is gone, or can't be reached (its history is read from a
  /// copy), another conversation replaced it, or this account is no longer
  /// or not yet in it: nothing can be sent.
  readOnly?: "gone" | "reading" | "replaced" | "removed" | "waiting" | "refused" | null;
  /// Goes back to the list of channels or conversations, named `backLabel`.
  onBack: () => void;
  backLabel: string;
  /// Opens the search of its messages.
  onSearch?: () => void;
  /// Opens a group's name and members.
  onDetails?: () => void;
  /// A message of this channel to show and scroll to: a search's match.
  focus?: Focus | null;
  /// In a direct conversation: the other person (hex identity key), whom
  /// it offers to verify, and the notice that their key changed, until
  /// acknowledged.
  peer?: { identity: string; name: string; contacts: Contacts; keyChange: KeyChange | null } | null;
  /// A community channel's threads and pins: `root` is the thread shown in
  /// place of the channel, `onThread` opens one (null: back to the channel).
  community?: {
    /// Null until the channel's pin lists are read, so a pin never
    /// replaces a list not yet known.
    pins: ThreadRef[] | null;
    loaded: ChatMessage[];
    root: number | null;
    onThread: (root: number | null) => void;
  };
  /// In a community: this member, who may report others' messages.
  reportAs?: string;
  /// In a community: its verification level, which may hold this member back.
  verification?: Verification;
  /// Seconds until the wait level stops holding this member back.
  verifyWait?: number;
  /// Messages from others not yet read when it opened: marked "New".
  unread?: number;
}) {
  const pages = screen.messages[channel.id] ?? NO_MESSAGES;
  // Each list is kept while what it is made of is, so typing in the
  // composer re-renders none of the messages.
  const loaded = community?.loaded;
  const all = useMemo(() => (loaded ? known(pages, loaded) : pages), [pages, loaded]);
  // Reactions and edits fold into the messages they name, wherever those
  // show; they are never rows of their own.
  const shownAll = useMemo(() => fold(all, me), [all, me]);
  const rootId = community?.root ?? null;
  const root = useMemo(
    () => (rootId === null ? null : (all.find((m) => m.id === rootId && !m.reaction && !m.edit) ?? null)),
    [all, rootId],
  );
  const forum = channel.forum && !root;
  const threaded = !!community;
  const messages = useMemo(() => {
    const rows = root ? [root, ...repliesOf(root, all)] : threaded ? topLevel(pages) : null;
    if (!rows) return shownAll;
    const ids = new Set(rows.map((m) => m.id));
    return shownAll.filter((s) => ids.has(s.message.id));
  }, [root, all, pages, threaded, shownAll]);
  const rootOnly = useMemo(() => (root ? messages.slice(0, 1) : null), [root, messages]);
  const replies = useMemo(() => messages.slice(1), [messages]);
  const pending = screen.pending.filter((p) => p.channel === channel.id && (p.thread ?? null) === (root?.id ?? null));
  const slowWait = useCountdown(channel.slowWait);
  const self = reportAs === undefined ? undefined : members.get(reportAs);
  const heldBack = self?.unverified ? verification : undefined;
  const verifyWait = useCountdown(heldBack === "wait" ? verifyWaitLeft : 0);
  const [postTitle, setPostTitle] = useState("");
  const [showPins, setShowPins] = useState(false);
  const pins = community?.pins ?? NO_PINS;
  const pinnedIds = useMemo(() => new Set(pins.map((p) => p.id)), [pins]);
  const mayPin = threaded && community.pins !== null && channel.canManageMessages && !readOnly;
  const counts = useMemo(
    () => (threaded && !root ? new Map(messages.map(({ message: m }) => [m.id, replyCount(m, all)])) : undefined),
    [threaded, root, messages, all],
  );
  // Rows hold functions that call the newest of these, through objects
  // that stay the same, so the list needn't re-render as the draft
  // changes.
  const latest = useRef({ pin, onThread: community?.onThread, startReply, startEdit, react });
  latest.current = { pin, onThread: community?.onThread, startReply, startEdit, react };
  const rowActions = useMemo(
    () => ({
      counts,
      pinned: threaded ? pinnedIds : undefined,
      onThread: threaded && !root && !readOnly ? (id: number) => latest.current.onThread?.(id) : undefined,
      onPin: mayPin ? (m: ChatMessage) => latest.current.pin(m) : undefined,
    }),
    [counts, threaded, pinnedIds, root, readOnly, mayPin],
  );

  function setPins(next: ThreadRef[]) {
    void client.request({ op: "setPins", channel: channel.id, pins: next });
  }

  function unpin(id: number) {
    setPins(pins.filter((p) => p.id !== id));
  }

  function pin(m: ChatMessage) {
    const ref = refOf(m);
    if (!ref) return;
    if (pinnedIds.has(m.id)) unpin(m.id);
    else if (pins.length >= MAX_PINS) alert(`A channel holds up to ${MAX_PINS} pinned messages. Unpin one first.`);
    else setPins([ref, ...pins]);
  }
  const files = screen.uploads.filter((u) => u.channel === channel.id);
  const uploading = files.some((u) => !u.ready);
  const [draft, setDraft] = useState("");
  /// The message a reply answers, or the message being edited.
  const [replying, setReplying] = useState<Shown | null>(null);
  const [editing, setEditing] = useState<Shown | null>(null);
  const [picking, setPicking] = useState(false);
  const custom = useEmojiLibrary();
  const composer = useRef<HTMLTextAreaElement>(null);
  const [fileProblem, setFileProblem] = useState<string | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  const ready = screen.ready.includes(channel.id);
  const [verifying, setVerifying] = useState(false);
  const held = peer?.keyChange?.hold === true;
  const maySend = channel.canSend && !readOnly && !held;
  const previewsFor = useLinkPreviews(maySend ? draft : "");
  // The bots that read this channel, and the commands they list.
  const bots = [...members.values()].filter((m) => m.bot?.reads.includes(channel.id));
  const commands = bots.flatMap((b) => b.bot!.commands.map((c) => ({ ...c, bot: b })));
  const typed = draft.startsWith("/") ? draft.slice(1).split(/\s/, 1)[0].toLowerCase() : null;
  const hints = typed === null || draft.includes(" ") ? [] : commands.filter((c) => c.name.startsWith(typed));
  const mayAttach = maySend && channel.canAttach;
  const options = useMemo(
    () => mentionOptions([...members.values()].filter((m) => !m.former), roles, me, conversation !== undefined || channel.canMentionEveryone),
    [members, roles, me, conversation, channel.canMentionEveryone],
  );
  const mentions = useMentions(draft, setDraft, options);
  // The draft stays with its channel or thread while another is shown.
  const keptAt = draftKey(where, channel.id, rootId);
  useLayoutEffect(() => {
    const kept = keptDraft(keptAt);
    if (kept) setDraft(mentions.restore(kept));
  }, []);
  useEffect(() => {
    if (!editing) keepDraft(keptAt, draft ? mentions.sent(draft) : "");
  }, [keptAt, draft, editing]);
  const roleById = useMemo(() => new Map(roles.map((r) => [r.id, r])), [roles]);
  const nameOf = useCallback((identity: string) => label(members.get(identity)), [members]);

  const log = useRef<HTMLDivElement>(null);
  // Earlier messages load as the reader nears the top, one page at a time.
  const asking = useRef(false);
  const mayEarlier = !root && screen.earlier.includes(channel.id);
  const earlier = useCallback(() => {
    if (asking.current) return;
    asking.current = true;
    void client
      .request({ op: "earlier", channel: channel.id, conversation })
      .finally(() => (asking.current = false));
  }, [channel.id, conversation]);
  const scroll = useLogScroll(log, messages[0]?.message.id, messages.length + pending.length, mayEarlier ? earlier : null);

  // Where the messages not yet read start, marked "New" once known: counted
  // back from the newest over the same messages the unread count counts
  // (worker.ts `badges`: others', replies in threads included, not
  // reactions or edits), then marked on the first of those this list shows.
  const [newFrom, setNewFrom] = useState<number | null>(null);
  // As it was when opened: the worker counts it read once it is shown.
  const [unreadAtOpen] = useState(unread);
  const opened = useRef(false);
  useLayoutEffect(() => {
    if (opened.current || messages.length === 0) return;
    opened.current = true;
    let left = unreadAtOpen;
    for (let i = pages.length - 1; i >= 0 && left > 0; i--) {
      const m = pages[i];
      if (m.sender === me || m.reaction || m.edit) continue;
      left -= 1;
      if (left === 0) {
        const from = m.id;
        setNewFrom(messages.find((s) => s.message.id >= from)?.message.id ?? null);
      }
    }
  }, [messages.length]);
  useLayoutEffect(() => {
    if (newFrom !== null && !focus) log.current?.querySelector(".new-divider")?.scrollIntoView({ block: "center" });
  }, [newFrom]);

  // Esc, as in other chat apps: done with what's new here.
  useEffect(() => {
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return;
      if (document.querySelector("dialog[open]")) return;
      setNewFrom(null);
      scroll.toPresent();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [scroll.toPresent]);

  // A search's match: the kept messages back to it are shown, then it is
  // scrolled to and marked.
  const [focused, setFocused] = useState<number | null>(null);
  const [focusProblem, setFocusProblem] = useState<string | null>(null);
  const asked = useRef<Focus | null>(null);
  useEffect(() => {
    if (!focus) return;
    if (messages.some((m) => m.message.id === focus.id)) {
      if (asked.current === focus && focused === focus.id) return;
      asked.current = focus;
      setFocusProblem(null);
      setFocused(focus.id);
      log.current?.querySelector(`[data-message="${focus.id}"]`)?.scrollIntoView({ block: "center" });
      return;
    }
    if (asked.current === focus) return;
    asked.current = focus;
    void client.request({ op: "showFrom", channel: channel.id, id: focus.id, conversation }).then(
      (shown) => {
        if (!shown) setFocusProblem("That message is too far back to show here. Use Show earlier messages to reach it.");
      },
      (e: unknown) => setFocusProblem(e instanceof Error ? e.message : String(e)),
    );
  }, [focus, messages, focused]);

  /// Sent once its files finish uploading.
  const [waiting, setWaiting] = useState(false);

  // Sends a waiting message once its files are up; a file that failed
  // meanwhile leaves it unsent, the draft kept, so the reason is read
  // before anything goes.
  const fileCount = useRef(files.length);
  useEffect(() => {
    const lost = files.length < fileCount.current;
    fileCount.current = files.length;
    if (!waiting) return;
    if (lost) setWaiting(false);
    else if (!uploading) send();
  }, [waiting, uploading, files.length]);

  function send() {
    const text = draft.trim();
    if (slowWait > 0) return;
    if (editing) {
      if (!text) return;
      const sent = mentions.sent(text);
      const ref = editing.message.ref;
      if (ref && sent !== editing.text) {
        // Emoji the message already carried stay usable in its new text.
        const known = [...editing.emoji.filter((e) => !custom.some((c) => c.name === e.name)), ...custom];
        void client.request({
          op: "edit",
          channel: channel.id,
          conversation,
          target: editing.message.id,
          targetRef: ref,
          text: sent,
          emoji: named(sent, known),
          previews: previewsFor(sent),
          ...(editing.message.thread ? { thread: editing.message.thread } : {}),
        });
      }
      setEditing(null);
      setDraft("");
      mentions.reset();
      return;
    }
    if ((!text && files.length === 0) || (forum && !postTitle.trim())) {
      setWaiting(false);
      return;
    }
    if (uploading) {
      setWaiting(true);
      return;
    }
    setWaiting(false);
    setDraft("");
    mentions.reset();
    setFileProblem(null);
    scroll.sent();
    play("messageOut");
    // "/name args" for a bot here goes to that bot alone, sealed.
    const slash = files.length === 0 && !forum && !root && !replying && /^\/([a-z0-9_-]{1,32})(?:\s+([\s\S]*))?$/i.exec(text);
    const command = slash && commands.find((c) => c.name === slash[1].toLowerCase());
    if (slash && command) {
      void client.request({
        op: "command",
        channel: channel.id,
        bot: command.bot.id,
        name: command.name,
        args: (slash[2] ?? "").trim(),
      });
      return;
    }
    const thread = root ? refOf(root) : null;
    const to = replying?.message.ref ? { id: replying.message.id, ref: replying.message.ref } : undefined;
    setReplying(null);
    const emoji = named(text, custom);
    const previews = previewsFor(text);
    void client.request({
      op: "send",
      channel: channel.id,
      text: mentions.sent(text),
      conversation,
      files: files.map((f) => f.id),
      ...(thread ? { thread } : {}),
      ...(forum ? { title: postTitle.trim() } : {}),
      ...(to ? { replyTo: to } : {}),
      ...(emoji.length ? { emoji } : {}),
      ...(previews.length ? { previews } : {}),
    });
    setPostTitle("");
  }

  function react(m: Shown, emoji: string, customEmoji: Reacted["custom"], remove: boolean) {
    if (!m.message.ref) return;
    void client.request({
      op: "react",
      channel: channel.id,
      conversation,
      target: m.message.id,
      targetRef: m.message.ref,
      emoji,
      ...(customEmoji ? { custom: customEmoji } : {}),
      remove,
      ...(m.message.thread ? { thread: m.message.thread } : {}),
    });
  }

  function startReply(m: Shown) {
    setEditing(null);
    setReplying(m);
    composer.current?.focus();
  }

  function startEdit(m: Shown) {
    setReplying(null);
    setEditing(m);
    setDraft(mentions.restore(m.text));
    composer.current?.focus();
  }

  function cancel() {
    if (editing) {
      setDraft("");
      mentions.reset();
    }
    setEditing(null);
    setReplying(null);
  }

  function insert(text: string) {
    const box = composer.current;
    const at = box?.selectionStart ?? draft.length;
    const end = box?.selectionEnd ?? draft.length;
    setDraft(draft.slice(0, at) + text + draft.slice(end));
    setPicking(false);
    requestAnimationFrame(() => {
      box?.focus();
      box?.setSelectionRange(at + text.length, at + text.length);
    });
  }

  const actions = useMemo<RowActions>(
    () => ({
      reply: (m) => latest.current.startReply(m),
      edit: (m) => latest.current.startEdit(m),
      react: (m, emoji, custom, remove) => latest.current.react(m, emoji, custom, remove),
    }),
    [],
  );

  function attach(list: FileList | File[]) {
    const chosen = [...list];
    if (chosen.length === 0) return;
    if (!mayAttach) {
      setFileProblem("You can't attach files here.");
      return;
    }
    if (files.length + chosen.length > MAX_FILES) {
      setFileProblem(`Send up to ${MAX_FILES} files at once.`);
      return;
    }
    setFileProblem(null);
    for (const file of chosen) {
      client
        .request({ op: "attach", channel: channel.id, conversation, file })
        .catch((e: unknown) => setFileProblem(e instanceof Error ? e.message : String(e)));
    }
  }

  function onPaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    if (event.clipboardData.files.length === 0) return;
    event.preventDefault();
    attach(event.clipboardData.files);
  }

  function onDragOver(event: DragEvent<HTMLElement>) {
    if (event.dataTransfer.types.includes("Files")) event.preventDefault();
  }

  function onDrop(event: DragEvent<HTMLElement>) {
    if (event.dataTransfer.files.length === 0) return;
    event.preventDefault();
    attach(event.dataTransfer.files);
  }

  function onKey(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (mentions.onKey(event)) return;
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      send();
    } else if (event.key === "Escape" && (editing || replying)) {
      event.preventDefault();
      cancel();
    } else if (event.key === "ArrowUp" && !draft && !editing && maySend) {
      // As in most chat apps: the up arrow edits the newest of one's own.
      const mine = messages.findLast((m) => m.message.sender === me && m.message.webhook == null && m.text && m.message.ref);
      if (mine) {
        event.preventDefault();
        startEdit(mine);
      }
    }
  }

  return (
    <>
      <header className="channel-header">
        {root ? (
          <>
            <button
              type="button"
              className="icon-button back"
              onClick={() => community?.onThread(null)}
              aria-label={`Back to #${channel.name}`}
              title={`Back to #${channel.name}`}
            >
              <ChevronLeftIcon size={20} />
            </button>
            <div className="channel-title">
              <h2>
                <span className="sigil" aria-hidden="true">
                  <ThreadIcon size={18} />
                </span>
                <span className="channel-name">
                  {rootOnly?.[0]?.held && !channel.canManageMessages ? "Hidden post" : root.title || "Thread"}
                </span>
              </h2>
              <p className="muted">in #{channel.name}</p>
            </div>
          </>
        ) : (
          <>
            <BackButton label={backLabel} onClick={onBack} />
            <div className="channel-title">
              <h2>
                {!title && (
                  <span className="sigil" aria-hidden="true">
                    {channel.forum ? <ForumIcon size={18} /> : <HashIcon size={18} />}
                  </span>
                )}
                <span className="channel-name">{title ?? channel.name}</span>
                {peer && <VerifiedBadge identity={peer.identity} contacts={peer.contacts} />}
              </h2>
              {channel.topic && <p className="muted">{channel.topic}</p>}
              {bots.length > 0 && (
                <span className="channel-bots" title="Bots that can read this channel">
                  <span className="badge">Bot</span>
                  {bots.map((b) => label(b)).join(", ")}
                </span>
              )}
            </div>
          </>
        )}
        <span className="lock" title="End-to-end encrypted">
          <LockIcon size={12} />
          <span className="header-word">Encrypted</span>
        </span>
        {community && !root && (
          <button
            type="button"
            className="icon-button"
            onClick={() => setShowPins(true)}
            title="Pinned messages"
          >
            <PinIcon size={18} />
            <span className="visually-hidden">Pinned messages </span>
            {pins.length > 0 && <span className="count">{pins.length}</span>}
          </button>
        )}
        {onSearch && (
          <button className="icon-button" onClick={onSearch} aria-label="Search messages" title="Search messages">
            <SearchIcon size={18} />
          </button>
        )}
        {peer && (
          <button
            type="button"
            className="icon-button"
            onClick={() => setVerifying(true)}
            aria-label="Verify"
            title={`Check that this is really ${peer.name}`}
          >
            <ShieldCheckIcon size={18} />
          </button>
        )}
        {onDetails && (
          <button className="icon-button" onClick={onDetails} aria-label="Group details" title="Group details">
            <UsersIcon size={18} />
          </button>
        )}
        {conversation && readOnly !== "removed" && readOnly !== "waiting" && readOnly !== "refused" && <CallButton conversation={conversation} title={title ?? channel.name} channel={channel} call={call ?? null} />}
        {onMembers && (
          <button className="icon-button narrow-only" onClick={onMembers} aria-label="Members" title="Members">
            <UsersIcon size={18} />
          </button>
        )}
      </header>
      {conversation && <CallPeople where={conversation} channel={channel.id} members={members} />}
      <div
        ref={log}
        className="messages"
        role="log"
        aria-label={`Messages in ${title ?? channel.name}`}
        onDragOver={onDragOver}
        onDrop={onDrop}
      >
        {!root && screen.earlier.includes(channel.id) && (
          <button type="button" className="earlier" onClick={earlier}>
            Show earlier messages
          </button>
        )}
        {messages.length === 0 && pending.length === 0 && (
          <div className="empty">
            {!ready
              ? "Setting up encryption for this conversation…"
              : forum
                ? `No posts in ${channel.name} yet. Start one below.`
                : `This is the start of ${title ?? `#${channel.name}`}. Say hello!`}
          </div>
        )}
        {forum && community && (
          <ul className="posts" aria-label={`Posts in ${channel.name}`}>
            {[...messages]
              .sort((a, b) => lastActivity(b.message, all) - lastActivity(a.message, all) || b.message.id - a.message.id)
              .map(({ message: m, text, held }) => {
                const count = replyCount(m, all);
                return (
                  <li key={m.id}>
                    <button type="button" className="post" onClick={() => community.onThread(m.id)}>
                      {held && !channel.canManageMessages ? (
                        <>
                          <strong>Hidden post</strong>
                          <span className="muted snippet">Hidden by this server's rule "{held}".</span>
                        </>
                      ) : (
                        <>
                          <strong>{m.title || plain(text).split("\n")[0] || "Untitled post"}</strong>
                          {held && <span className="muted snippet">Hidden from members by this server's rule "{held}".</span>}
                          {text && <span className="muted snippet">{plain(text, true)}</span>}
                        </>
                      )}
                      <small className="muted">
                        {webhookName(m, webhooks) ? `${webhookName(m, webhooks)}, relayed by ${label(members.get(m.sender))}` : label(members.get(m.sender))} · {count === 1 ? "1 reply" : `${count} replies`} · {time(lastActivity(m, all))}
                      </small>
                    </button>
                  </li>
                );
              })}
          </ul>
        )}
        {!forum && (
          <MessageList
            messages={rootOnly ?? messages}
            members={members}
            webhooks={webhooks}
            roles={roleById}
            where={where}
            canDelete={channel.canManageMessages}
            focused={focused}
            newFrom={newFrom}
            reportAs={reportAs}
            me={me}
            maySend={maySend}
            actions={actions}
            {...rowActions}
          />
        )}
        {root && (
          <>
            <div className="thread-divider" role="separator">
              {(() => {
                const n = replyCount(root, all);
                return n === 1 ? "1 reply" : `${n} replies`;
              })()}
            </div>
            <MessageList
              messages={replies}
              after={root.serverTime}
              members={members}
              webhooks={webhooks}
              roles={roleById}
              where={where}
              canDelete={channel.canManageMessages}
              focused={focused}
              reportAs={reportAs}
              me={me}
              maySend={maySend}
              actions={actions}
              {...rowActions}
            />
          </>
        )}
        {pending.map((p) => (
          <div key={p.key} className={p.failed ? "message pending failed" : "message pending"}>
            <div className="body">
              {p.text && (
                <p>
                  <MentionText text={p.text} names={mentionNames(p.text, members, roleById)} />
                </p>
              )}
              {p.files.map((name, i) => (
                <p key={i} className="file-name muted">
                  {name}
                </p>
              ))}
              <small className="muted">{p.failed ? "Not sent" : "Sending…"}</small>
            </div>
          </div>
        ))}
      </div>
      {scroll.away && (
        <button type="button" className="jump-present" onClick={scroll.toPresent}>
          {scroll.unseen > 0 && `${scroll.unseen} new ${scroll.unseen === 1 ? "message" : "messages"} · `}
          Jump to present
        </button>
      )}
      {peer?.keyChange && <KeyChangeNotice client={client} change={peer.keyChange} />}
      {verifying && peer && (
        <VerifyDialog
          client={client}
          identity={peer.identity}
          name={peer.name}
          contacts={peer.contacts}
          onClose={() => setVerifying(false)}
        />
      )}
      {screen.banner && (
        <p className="banner" role="status">
          {screen.banner}
        </p>
      )}
      {focusProblem && (
        <p className="notice" role="alert">
          {focusProblem}
        </p>
      )}
      {screen.notice && (
        <p className="notice" role="alert">
          {screen.notice}
        </p>
      )}
      {fileProblem && (
        <p className="notice" role="alert">
          {fileProblem}
        </p>
      )}
      {files.length > 0 && (
        <ul className="uploads" aria-label="Files to send">
          {files.map((f) => (
            <li key={f.id} className="upload">
              <span className="file-name">{f.name}</span>
              <progress value={f.sent} max={f.total} aria-label={`Uploading ${f.name}`} />
              <small className="muted">{f.ready ? "Ready" : `${Math.floor((100 * f.sent) / Math.max(1, f.total))}%`}</small>
              <button
                type="button"
                className="icon-button small"
                aria-label={`Remove ${f.name}`}
                title="Remove"
                onClick={() => void client.request({ op: "unattach", id: f.id })}
              >
                <CloseIcon size={14} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {previewsFor(draft).length > 0 && (
        <p className="composing-previews muted" aria-label="Link previews to send">
          {previewsFor(draft).map((p) => (
            <span key={p.url}>Preview: {p.title || p.site}</span>
          ))}
        </p>
      )}
      {(replying || editing) && (
        <div className="composing" role="status">
          {editing ? (
            <span>Editing your message</span>
          ) : (
            <span>
              Replying to <strong>{webhookName(replying!.message, webhooks) ?? label(members.get(replying!.message.sender))}</strong>
            </span>
          )}
          <button type="button" className="icon-button small" aria-label={editing ? "Stop editing" : "Stop replying"} title="Cancel (Esc)" onClick={cancel}>
            <CloseIcon size={14} />
          </button>
        </div>
      )}
      {hints.length > 0 && (
        <ul className="command-hints" aria-label="Bot commands">
          {hints.map((c) => (
            <li key={`${c.bot.id}/${c.name}`}>
              <button type="button" onClick={() => setDraft(`/${c.name} `)}>
                <strong>/{c.name}</strong>
                <span className="muted">
                  {c.description ? `${c.description} · ` : ""}
                  {label(c.bot)}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      <form
        className={forum && maySend ? "composer forum" : "composer"}
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
        onDragOver={onDragOver}
        onDrop={onDrop}
      >
        {/* A post's title first, on a line of its own above the rest. */}
        {forum && maySend && (
          <input
            className="post-title"
            value={postTitle}
            onChange={(e) => setPostTitle(e.target.value)}
            placeholder="Post title"
            aria-label="Post title"
            maxLength={MAX_TITLE}
          />
        )}
        {mayAttach && (
          <>
            <button
              type="button"
              className="icon-button attach"
              aria-label="Attach files"
              title="Attach files"
              onClick={() => picker.current?.click()}
            >
              <PaperclipIcon size={18} />
            </button>
            <input
              ref={picker}
              type="file"
              multiple
              hidden
              onChange={(e) => {
                attach(e.target.files ?? []);
                e.target.value = "";
              }}
            />
          </>
        )}
        {mentions.open && (
          <ul className="mention-picker" role="listbox" id={`mentions-${where}-${channel.id}`} aria-label="Mention someone">
            {mentions.offered.map((o, i) => (
              <li
                key={o.token}
                id={`mention-${where}-${channel.id}-${i}`}
                role="option"
                aria-selected={i === mentions.index}
                onMouseDown={(e) => {
                  e.preventDefault();
                  mentions.pick(o, composer.current);
                }}
              >
                <strong>{o.shown}</strong> <span className="muted">{o.detail}</span>
              </li>
            ))}
          </ul>
        )}
        {maySend && (
          <div className="picker-anchor">
            <button
              type="button"
              className="icon-button"
              aria-label="Add emoji"
              aria-expanded={picking}
              title="Emoji"
              onClick={() => setPicking(!picking)}
            >
              <SmileIcon size={18} />
            </button>
            {picking && <EmojiPicker label="Emoji" onPick={(e) => insert(e)} onClose={() => setPicking(false)} />}
          </div>
        )}
        <textarea
          ref={composer}
          value={draft}
          onChange={(e) => {
            setDraft(e.target.value);
            mentions.track(e.target);
          }}
          onSelect={(e) => mentions.track(e.currentTarget)}
          aria-autocomplete="list"
          aria-controls={mentions.open ? `mentions-${where}-${channel.id}` : undefined}
          aria-activedescendant={mentions.open ? `mention-${where}-${channel.id}-${mentions.index}` : undefined}
          onKeyDown={onKey}
          onPaste={onPaste}
          placeholder={
            root && maySend
              ? "Reply in thread"
              : forum && maySend
                ? "Write a new post"
                : readOnly === "replaced"
              ? "A new conversation replaced it"
              : readOnly === "removed"
                ? "You're no longer in this group"
              : readOnly === "waiting" || readOnly === "refused"
                ? "You haven't joined this group"
              : readOnly === "gone"
                ? "Its server is gone"
                : readOnly === "reading"
                  ? "Its server can't be reached"
                  : held
                    ? "Paused: read the notice above"
                    : channel.canSend
                      ? `Message ${title ?? `#${channel.name}`}`
                      : heldBack === "approval"
                        ? "A moderator must approve you"
                        : heldBack === "wait" && verifyWait > 0
                          ? `You can send here in ${Math.ceil(verifyWait / 60)} minute${Math.ceil(verifyWait / 60) === 1 ? "" : "s"}.`
                          : "You can't send messages here"
          }
          disabled={!maySend}
          rows={1}
          aria-label={root ? "Reply in thread" : forum ? "New post" : `Message ${title ?? `#${channel.name}`}`}
          maxLength={4000}
        />
        <button
          className={waiting ? "primary send" : "primary send icon-only"}
          type="submit"
          disabled={
            !maySend ||
            waiting ||
            slowWait > 0 ||
            (!draft.trim() && (files.length === 0 || !!editing)) ||
            (forum && !postTitle.trim())
          }
          title={waiting ? undefined : "Send (Enter)"}
        >
          {waiting ? (
            "Sending after upload…"
          ) : (
            <>
              <SendIcon size={18} />
              <span className="visually-hidden">Send</span>
            </>
          )}
        </button>
      </form>
      {showPins && community && (
        <Dialog title={`Pinned in #${channel.name}`} onClose={() => setShowPins(false)}>
          {pins.length === 0 ? (
            <p className="muted">Nothing is pinned here yet.</p>
          ) : (
            <ul className="pins" aria-label="Pinned messages">
              {pins.map((p) => {
                const found = pinned(p, all);
                const m = found === null || found === "changed" ? found : (shownAll.find((x) => x.message === found) ?? null);
                const hook = m === null || m === "changed" ? undefined : webhookName(m.message, webhooks);
                return (
                  <li key={p.id}>
                    {m === null || m === "changed" ? (
                      <div className="pin-gone">
                        {m === null ? (
                          <p className="muted">This message hasn't loaded. It may have been deleted.</p>
                        ) : (
                          <p className="warning">This pinned message doesn't match the message the server now has under its id.</p>
                        )}
                        {mayPin && (
                          <button type="button" onClick={() => unpin(p.id)}>
                            Unpin
                          </button>
                        )}
                      </div>
                    ) : (
                      <MessageRow
                        shown={m}
                        name={hook ?? label(members.get(m.message.sender))}
                        address={hook ? undefined : members.get(m.message.sender)?.address}
                        mark={hook ? "webhook" : members.get(m.message.sender)?.bot ? "bot" : undefined}
                        relayedBy={hook ? label(members.get(m.message.sender)) : undefined}
                        grouped={false}
                        today={new Date().toDateString()}
                        where={where}
                        canDelete={false}
                        canAct={false}
                        canEdit={false}
                        names={nameOf}
                        mentioned={mentionNames(m.text, members, roleById)}
                        actions={actions}
                        focused={false}
                        canReport={reportAs !== undefined && m.message.sender !== reportAs}
                        pinned
                        onPin={rowActions.onPin}
                        onThread={
                          m.message.thread
                            ? undefined
                            : (id) => {
                                setShowPins(false);
                                community.onThread(id);
                              }
                        }
                        replies={m.message.thread ? 0 : replyCount(m.message, all)}
                      />
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </Dialog>
      )}
      {maySend && channel.slowmode > 0 && (
        <p className="slowmode muted" role="status">
          {slowWait > 0
            ? `Slow mode: you can send again in ${slowWait} second${slowWait === 1 ? "" : "s"}.`
            : `Slow mode is on: one message every ${slowmodeText(channel.slowmode)}.`}
        </p>
      )}
    </>
  );
}

const NO_MESSAGES: ChatMessage[] = [];
const NO_PINS: ThreadRef[] = [];
/// Seconds left of a wait the view gave as `seconds`, counting down while
/// shown; restarts whenever the view gives another.
function useCountdown(seconds: number): number {
  const [until, setUntil] = useState(() => Date.now() + seconds * 1000);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = Date.now();
    setUntil(t + seconds * 1000);
    setNow(t);
  }, [seconds]);
  useEffect(() => {
    if (until <= now) return;
    const timer = setTimeout(() => setNow(Date.now()), Math.min(1000, until - now));
    return () => clearTimeout(timer);
  }, [until, now]);
  return Math.max(0, Math.ceil((until - now) / 1000));
}

/// Opens the report dialog for a message; set by the community screen.
let openReport: ((m: ChatMessage, name: string) => void) | null = null;

const REASONS: [ReportReason, string][] = [
  ["spam", "Spam"],
  ["harassment", "Harassment"],
  ["harmful", "Harmful or illegal"],
  ["other", "Something else"],
];

function ReportDialog({ message, name, onClose }: { message: ChatMessage; name: string; onClose: () => void }) {
  const [reason, setReason] = useState<ReportReason>("spam");
  const [comment, setComment] = useState("");
  return (
    <Dialog title="Report message" onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void client.request({ op: "report", channel: message.channel, id: message.id, reason, comment: comment.trim() });
          onClose();
        }}
      >
        <blockquote className="reported">
          <strong>{name}</strong>
          {message.title && <p className="report-title">{message.title}</p>}
          <p>{message.text || "(files only)"}</p>
        </blockquote>
        <p className="muted">
          Moderators will see this message and your reason, but not who reported it. This server's operator can see that you
          filed a report, but not which one.
        </p>
        <fieldset className="choice stack">
          <legend>Reason</legend>
          {REASONS.map(([value, text]) => (
            <label key={value}>
              <input type="radio" name="report-reason" checked={reason === value} onChange={() => setReason(value)} /> {text}
            </label>
          ))}
        </fieldset>
        <label>
          <span>Anything moderators should know (optional)</span>
          <textarea value={comment} onChange={(e) => setComment(e.target.value)} rows={3} maxLength={1000} />
        </label>
        <div className="actions">
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" type="submit">
            Send report
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/// Open reports for a moderator: each message as its author signed it,
/// checked on this device, with what can be done about it.
function ReportsDialog({
  screen,
  community,
  members,
  onMember,
  onClose,
}: {
  screen: Screen;
  community: Community;
  members: Map<string, Member>;
  onMember: (id: string) => void;
  onClose: () => void;
}) {
  useEffect(() => {
    void client.request({ op: "fetchReports" });
  }, []);
  const reports = screen.reports;
  const mayTimeout = can(community.permissions, P.timeoutMembers);
  return (
    <Dialog title="Reports" onClose={onClose} wide>
      <div className="stack">
        {reports === null ? (
          <p className="muted">Loading reports…</p>
        ) : reports.length === 0 ? (
          <p className="muted">No open reports.</p>
        ) : (
          <ul className="reports">
            {reports.map((r) => (
              <ReportItem
                key={r.id}
                report={r}
                channel={community.channels.find((c) => c.id === r.channel)?.name ?? "a deleted channel"}
                sender={r.sender ? members.get(r.sender) : undefined}
                edited={editedBy(r, screen)}
                mayTimeout={mayTimeout}
                onMember={onMember}
              />
            ))}
          </ul>
        )}
        {screen.notice && (
          <p className="error" role="alert">
            {screen.notice}
          </p>
        )}
      </div>
    </Dialog>
  );
}

/// The message a reported edit changes, where this device has it and its
/// sender sent the edit too (as `editsMessage` checks); null when it
/// doesn't, undefined when the report isn't of an edit.
function editedBy(r: Report, screen: Screen): ChatMessage | null | undefined {
  if (!r.edits || r.sender === null) return undefined;
  const { id, ref } = r.edits;
  const list = [...(screen.messages[r.channel] ?? []), ...(screen.loaded[r.channel] ?? [])];
  return list.find((m) => m.id === id && m.ref === ref && m.sender === r.sender && id < r.message) ?? null;
}

function ReportItem({
  report,
  channel,
  sender,
  edited,
  mayTimeout,
  onMember,
}: {
  report: Report;
  channel: string;
  sender: Member | undefined;
  /// The message a reported edit changes: deleted with it.
  edited: ChatMessage | null | undefined;
  mayTimeout: boolean;
  onMember: (id: string) => void;
}) {
  const reason = REASONS.find(([v]) => v === report.reason)?.[1] ?? "Something else";
  const who = sender ? label(sender) : "someone no longer here";
  return (
    <li className="report">
      <p className="muted">
        {reason} in #{channel} · {time(report.createdAt)}
      </p>
      {report.problem ? (
        <p className="warning">This report's message couldn't be checked, so it isn't shown: {report.problem}.</p>
      ) : (
        <blockquote className="reported">
          <strong>{who}</strong>
          {report.title && <p className="report-title">{report.title}</p>}
          <p>{report.text || "(files only)"}</p>
        </blockquote>
      )}
      {edited !== undefined && (
        <p className="muted">
          {edited
            ? "This is an edit: deleting it deletes the message it changed too."
            : "This is an edit of a message not loaded on this device: deleting it leaves that message. Open the channel or thread it was sent in to delete that too."}
        </p>
      )}
      {report.comment && <p>“{report.comment}”</p>}
      <div className="actions">
        {sender && (
          <button aria-label={`Open profile of ${who}`} onClick={() => onMember(sender.id)}>
            Open profile
          </button>
        )}
        {sender && mayTimeout && !sender.owner && (
          <button
            className="danger"
            onClick={() => {
              if (!confirm(`Time ${who} out for 1 hour? They can read but not send or speak.`)) return;
              void act(client, { kind: "timeout", member: sender.id, until: Math.floor(Date.now() / 1000) + 3600 });
            }}
          >
            Time out 1 hour
          </button>
        )}
        {!report.problem && (
          <button
            className="danger"
            onClick={() => {
              if (!confirm(`Delete this message from ${who} for everyone?`)) return;
              void act(client, { kind: "deleteMessage", channel: report.channel, id: report.message });
              if (edited) void act(client, { kind: "deleteMessage", channel: report.channel, id: edited.id });
            }}
          >
            Delete message
          </button>
        )}
        <button onClick={() => void client.request({ op: "closeReport", id: report.id })}>Close report</button>
      </div>
    </li>
  );
}

function deleteMessage(m: ChatMessage, sender: string) {
  if (!confirm(`Delete this message from ${sender} for everyone?`)) return;
  void act(client, { kind: "deleteMessage", channel: m.channel, id: m.id });
}

/// What a message row's buttons do, kept the same object across renders so
/// the rows needn't re-render as a draft is typed.
interface RowActions {
  reply: (m: Shown) => void;
  edit: (m: Shown) => void;
  react: (m: Shown, emoji: string, custom: Reacted["custom"], remove: boolean) => void;
}

/// A channel's messages. Kept apart from the composer, so typing a
/// message re-renders none of them.
const MessageList = memo(function MessageList({
  messages,
  members,
  roles,
  webhooks = NO_WEBHOOKS,
  where,
  canDelete,
  focused,
  counts,
  pinned,
  onThread,
  onPin,
  reportAs,
  me,
  maySend,
  actions,
  after,
  newFrom = null,
}: {
  messages: Shown[];
  members: Map<string, Member>;
  roles: Map<number, Role>;
  webhooks?: Webhook[];
  where: string;
  canDelete: boolean;
  /// The id of a search's match, scrolled to.
  focused: number | null;
  /// Replies counted under each root shown, by id; none in a thread.
  counts?: Map<number, number>;
  /// The ids of the channel's pinned messages.
  pinned?: Set<number>;
  /// Opens a message's thread, and pins or unpins a message; each is
  /// stable across renders.
  onThread?: (id: number) => void;
  onPin?: (m: ChatMessage) => void;
  /// This member, who may report others' messages; unset where nothing is
  /// reported (a conversation).
  reportAs?: string;
  /// This member's identity: only its own messages can be edited.
  me: string | undefined;
  maySend: boolean;
  actions: RowActions;
  /// The server time of a message shown just above the list (a thread's
  /// root above its replies): the first row names its day only when
  /// that is another day.
  after?: number;
  /// The first message not yet read when the list opened, marked "New".
  newFrom?: number | null;
}) {
  // Rows compare it, so a time shown without its date gains one at midnight.
  const today = new Date().toDateString();
  const names = useCallback((identity: string) => label(members.get(identity)), [members]);
  return messages.map((m, i) => {
    const message = m.message;
    const previous = messages[i - 1]?.message;
    const before = previous?.serverTime ?? after;
    const newDay = before === undefined || !sameDay(before, message.serverTime);
    const sender = members.get(message.sender);
    const webhook = message.webhook != null ? webhooks.find((w) => w.id === message.webhook) : undefined;
    const commandBot = message.commandFor ? members.get(message.commandFor) : undefined;
    // A reply shows what it answers, so it starts a group of its own.
    const grouped =
      previous !== undefined &&
      !newDay &&
      m.replied === undefined &&
      previous.sender === message.sender &&
      (previous.webhook ?? null) === (message.webhook ?? null) &&
      message.serverTime - previous.serverTime < 300;
    const canAct = maySend && !!message.ref;
    return (
      <Fragment key={message.id}>
        {newDay && (
          <div className="day-divider" role="separator" aria-label={day(message.serverTime)}>
            <span aria-hidden="true">{day(message.serverTime)}</span>
          </div>
        )}
        {message.id === newFrom && (
          <div className="new-divider" role="separator" aria-label="New messages">
            <span aria-hidden="true">New</span>
          </div>
        )}
        <ErrorBoundary what={`message ${message.id}`} fallback={rowFailed}>
        <MessageRow
          shown={m}
          name={webhook ? webhook.name : label(sender)}
          address={webhook ? undefined : sender?.address}
          mark={webhook ? "webhook" : sender?.bot ? "bot" : undefined}
          relayedBy={webhook ? label(sender) : undefined}
          commandFor={message.commandFor ? (commandBot ? label(commandBot) : "a bot") : undefined}
          repliedAs={webhookName(m.replied?.message, webhooks)}
          grouped={grouped}
          today={today}
          mentioned={mentionNames(m.text, members, roles)}
          where={where}
          canDelete={canDelete}
          focused={message.id === focused}
          replies={counts?.get(message.id) ?? 0}
          pinned={pinned?.has(message.id) ?? false}
          onThread={message.hash && !message.thread ? onThread : undefined}
          onPin={message.hash ? onPin : undefined}
          canReport={reportAs !== undefined && message.sender !== reportAs}
          canAct={canAct}
          canEdit={canAct && message.sender === me && message.webhook == null && !!m.text}
          names={names}
          actions={actions}
        />
        </ErrorBoundary>
      </Fragment>
    );
  });
});

/// Shown in place of a message whose row couldn't be made.
function rowFailed() {
  return (
    <div className="message unshown" role="note">
      <p className="muted">This message can't be shown.</p>
    </div>
  );
}

/// Whether two renderings of a message row would differ. The worker sends
/// every message afresh with each update, and the fold makes each row
/// anew, so rows compare what they show rather than which object they
/// were given.
function sameRow(a: MessageRowProps, b: MessageRowProps): boolean {
  const x = a.shown;
  const y = b.shown;
  return (
    a.name === b.name &&
    a.address === b.address &&
    a.mark === b.mark &&
    a.relayedBy === b.relayedBy &&
    a.commandFor === b.commandFor &&
    a.repliedAs === b.repliedAs &&
    a.grouped === b.grouped &&
    a.today === b.today &&
    a.mentioned.length === b.mentioned.length &&
    a.mentioned.every((n, i) => n === b.mentioned[i]) &&
    a.where === b.where &&
    a.canDelete === b.canDelete &&
    a.focused === b.focused &&
    a.replies === b.replies &&
    a.pinned === b.pinned &&
    !a.onThread === !b.onThread &&
    !a.onPin === !b.onPin &&
    a.canReport === b.canReport &&
    a.canAct === b.canAct &&
    a.canEdit === b.canEdit &&
    sameNames(a, b) &&
    a.actions === b.actions &&
    sameMessage(x.message, y.message) &&
    x.text === y.text &&
    x.edited === y.edited &&
    x.held === y.held &&
    sameList(x.emoji, y.emoji, (e, f) => e.name === f.name && e.type === f.type && e.image === f.image) &&
    sameList(
      x.previews,
      y.previews,
      (p, q) =>
        p.url === q.url &&
        p.title === q.title &&
        p.description === q.description &&
        p.site === q.site &&
        p.imageType === q.imageType &&
        p.image === q.image,
    ) &&
    sameList(
      x.reactions,
      y.reactions,
      (r, q) => r.key === q.key && r.mine === q.mine && r.who.length === q.who.length && r.who.every((w, i) => w === q.who[i]),
    ) &&
    (x.replied === y.replied ||
      (!!x.replied && !!y.replied && x.replied.text === y.replied.text && sameMessage(x.replied.message, y.replied.message)))
  );
}

/// Whether each member the row names (who it replies to, who reacted)
/// is named the same: `names` is made anew whenever the members are.
function sameNames(a: MessageRowProps, b: MessageRowProps): boolean {
  if (a.names === b.names) return true;
  const shown = [a.shown.replied?.message.sender, ...a.shown.reactions.flatMap((r) => r.who)];
  return shown.every((id) => id === undefined || a.names(id) === b.names(id));
}

function sameMessage(x: ChatMessage, y: ChatMessage): boolean {
  return (
    x.id === y.id &&
    x.channel === y.channel &&
    x.sender === y.sender &&
    x.serverTime === y.serverTime &&
    x.ref === y.ref &&
    x.invalidState === y.invalidState &&
    x.mention === y.mention &&
    x.held === y.held &&
    sameList(
      x.attachments,
      y.attachments,
      (f, g) => f.blob === g.blob && f.name === g.name && f.type === g.type && f.size === g.size,
    )
  );
}

function sameList<T>(a: T[], b: T[], same: (x: T, y: T) => boolean): boolean {
  return a.length === b.length && a.every((x, i) => same(x, b[i]));
}

interface MessageRowProps {
  shown: Shown;
  /// The sender's name as shown.
  name: string;
  /// The sender's address, whose profile picture shows.
  address?: string;
  /// Marks a message a webhook posted, or one a bot sent.
  mark?: "webhook" | "bot";
  /// The member who relayed a webhook's post.
  relayedBy?: string;
  /// The bot a slash command went to, by name.
  commandFor?: string;
  /// The webhook's name, when the message this one replies to is a post
  /// relayed for it.
  repliedAs?: string;
  /// Follows a message from the same sender within five minutes, so shows
  /// no name or avatar of its own.
  grouped: boolean;
  /// The date of the render (`toDateString`); see `time`.
  today: string;
  /// The names its mentions show, from `mentionNames`.
  mentioned: string[];
  where: string;
  canDelete: boolean;
  /// Replies in the thread it roots, shown as a link that opens it.
  replies: number;
  pinned: boolean;
  /// Open its thread, and pin or unpin it: stable across renders, so rows
  /// compare only whether they are given.
  onThread?: (id: number) => void;
  onPin?: (m: ChatMessage) => void;
  /// A search's match, scrolled to.
  focused: boolean;
  canReport: boolean;
  /// May be replied and reacted to.
  canAct: boolean;
  canEdit: boolean;
  /// A member's name as shown, by identity.
  names: (identity: string) => string;
  actions: RowActions;
}

/// Without a pointer to hover with, a tap on a message gives it focus, and
/// what has focus shows its actions.
const TAP_FOCUS = matchMedia("(hover: none)").matches ? -1 : undefined;

const MessageRow = memo(function MessageRow({
  shown,
  name,
  address,
  mark,
  relayedBy,
  commandFor,
  repliedAs,
  grouped,
  where,
  canDelete,
  canAct,
  canEdit,
  names,
  mentioned,
  actions,
  replies,
  pinned,
  onThread: openThread,
  onPin: pinIt,
  focused,
  canReport,
}: MessageRowProps) {
  const message = shown.message;
  const onDelete = canDelete ? () => deleteMessage(message, name) : undefined;
  const onThread = openThread ? () => openThread(message.id) : undefined;
  const onPin = pinIt ? () => pinIt(message) : undefined;
  const onReply = canAct ? () => actions.reply(shown) : undefined;
  const onEdit = canEdit ? () => actions.edit(shown) : undefined;
  const onReact = canAct
    ? (emoji: string, custom: Reacted["custom"], remove: boolean) => actions.react(shown, emoji, custom, remove)
    : undefined;
  const [picking, setPicking] = useState(false);
  const emoji = useMemo(() => emojiMap(shown.emoji), [shown.emoji]);
  const mentions = useMemo(() => mentionsShown(shown.text, mentioned), [shown.text, mentioned]);
  const [revealed, setRevealed] = useState(false);
  const hidden = Boolean(shown.held) && !revealed;
  return (
    <div
      className={["message", grouped && "grouped", message.mention && "mentioned", focused && "focused"].filter(Boolean).join(" ")}
      data-message={message.id}
      id={`message-${message.id}`}
      tabIndex={TAP_FOCUS}
    >
      {grouped ? (
        <time className="gutter muted" dateTime={new Date(message.serverTime * 1000).toISOString()} title={full(message.serverTime)}>
          {clock(message.serverTime)}
        </time>
      ) : (
        <Avatar name={name} address={address} />
      )}
      <div className="body">
        {shown.replied !== undefined && <RepliedTo replied={shown.replied} names={names} as={repliedAs} />}
        {!grouped && (
          <div className="meta">
            <strong>{name}</strong>
            {mark === "webhook" && (
              <>
                <span className="badge">Webhook</span>
                <small className="muted">relayed by {relayedBy}</small>
              </>
            )}
            {mark === "bot" && <span className="badge">Bot</span>}
            <time className="muted" dateTime={new Date(message.serverTime * 1000).toISOString()} title={full(message.serverTime)}>
              {time(message.serverTime)}
            </time>
          </div>
        )}
        {hidden && (
          <p className="held muted">
            Hidden by this server's rule "{shown.held}".
            {canDelete && (
              <>
                {" "}
                <button type="button" className="link" onClick={() => setRevealed(true)}>
                  Show
                </button>
              </>
            )}
          </p>
        )}
        {!hidden && shown.text && (
          <div className={onlyEmoji(shown.text, emoji) ? "text jumbo" : "text"}>
            <Markdown text={shown.text} emoji={emoji} mentions={mentions} />
            {shown.edited && <small className="muted edited"> (edited)</small>}
          </div>
        )}
        {commandFor && <p className="muted command-used">Used a command for {commandFor}</p>}
        {!hidden && message.attachments.map((a, index) => {
          const ref = { where, channel: message.channel, message: message.id, index };
          return shownInline(a.type, a.size) ? (
            <AttachedImage key={index} file={a} at={ref} />
          ) : (
            <AttachedFile key={index} file={a} at={ref} />
          );
        })}
        <Previews previews={shown.previews} />
        <Reactions
          reactions={shown.reactions}
          names={names}
          onToggle={onReact ? (r) => onReact(r.emoji, r.custom, r.mine) : undefined}
        />
        {message.invalidState && (
          <small className="warning">Sent with an invalid community state</small>
        )}
        {pinned && (
          <small className="muted pinned-mark">
            <PinIcon size={12} aria-hidden="true" /> Pinned
          </small>
        )}
        {replies > 0 && onThread && (
          <button type="button" className="link replies" onClick={onThread}>
            {replies === 1 ? "1 reply" : `${replies} replies`}
          </button>
        )}
      </div>
      <div className="message-actions">
        {onReact && (
          <div className="picker-anchor">
            <button
              className="icon-button small message-action"
              onClick={() => setPicking(!picking)}
              aria-label="Add reaction"
              aria-expanded={picking}
              title="Add reaction"
            >
              <SmilePlusIcon size={15} />
            </button>
            {picking && (
              <EmojiPicker
                label="Reaction"
                onPick={(e, custom) => {
                  setPicking(false);
                  const mine = shown.reactions.find((r) => r.emoji === e && r.mine && r.custom?.image === custom?.image);
                  onReact(e, custom, !!mine);
                }}
                onClose={() => setPicking(false)}
              />
            )}
          </div>
        )}
        {onReply && (
          <button className="icon-button small message-action" onClick={onReply} aria-label="Reply" title="Reply">
            <ReplyIcon size={15} />
          </button>
        )}
        {onThread && (
          <button className="icon-button small message-action" onClick={onThread} aria-label="Reply in thread" title="Reply in thread">
            <ThreadIcon size={15} />
          </button>
        )}
        {onEdit && (
          <button className="icon-button small message-action" onClick={onEdit} aria-label="Edit message" title="Edit">
            <PencilIcon size={15} />
          </button>
        )}
        {onPin && (
          <button
            className="icon-button small message-action"
            onClick={onPin}
            aria-label={pinned ? "Unpin message" : "Pin message"}
            title={pinned ? "Unpin message" : "Pin message"}
          >
            {pinned ? <PinOffIcon size={15} /> : <PinIcon size={15} />}
          </button>
        )}
        {canReport && (
          <button
            className="icon-button small message-action"
            onClick={() => openReport?.(shown.current, name)}
            aria-label="Report message"
            title="Report message"
          >
            <FlagIcon size={15} />
          </button>
        )}
        {onDelete && (
          <button className="icon-button small message-action" onClick={onDelete} aria-label="Delete message" title="Delete message">
            <TrashIcon size={15} />
          </button>
        )}
      </div>
    </div>
  );
}, sameRow);

/// Where a file is: its message's place, and its place in the message.
interface FileRef {
  where: string;
  channel: number;
  message: number;
  index: number;
}

/// Images opened, newest last: their object URLs, kept so a message shown
/// again doesn't fetch its image again. Past `OPENED_MAX`, the oldest no
/// image shows and that has opened are let go.
const opened = new Map<string, { url: Promise<string>; users: number; settled: boolean }>();
const OPENED_MAX = 40;

/// Takes the URL of an image to show; `release` once it is no longer shown.
function takeOpened(at: FileRef): { url: Promise<string>; release(): void } {
  const key = `${at.where}|${at.channel}|${at.message}|${at.index}`;
  let entry = opened.get(key);
  if (entry) {
    opened.delete(key);
  } else {
    const made = client.request<Blob>({ op: "openFile", ...at }).then((b) => URL.createObjectURL(b));
    const fresh = { url: made, users: 0, settled: false };
    made.then(
      () => (fresh.settled = true),
      // A failure is tried again next time.
      () => opened.get(key) === fresh && opened.delete(key),
    );
    entry = fresh;
  }
  opened.set(key, entry);
  entry.users += 1;
  for (const [old, e] of opened) {
    if (opened.size <= OPENED_MAX) break;
    if (e.users > 0 || !e.settled) continue;
    opened.delete(old);
    void e.url.then((u) => URL.revokeObjectURL(u));
  }
  const taken = entry;
  return { url: taken.url, release: () => (taken.users -= 1) };
}

function size(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  if (bytes < 1_000_000) return `${(bytes / 1000).toFixed(1)} KB`;
  if (bytes < 1_000_000_000) return `${(bytes / 1_000_000).toFixed(1)} MB`;
  return `${(bytes / 1_000_000_000).toFixed(1)} GB`;
}

/// An image, fetched once its place in the conversation scrolls into view.
function AttachedImage({ file, at }: { file: FileInfo; at: FileRef }) {
  const [url, setUrl] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [seen, setSeen] = useState(false);
  const box = useRef<HTMLElement>(null);
  useEffect(() => {
    const element = box.current;
    if (!element || seen) return;
    const watch = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) setSeen(true);
    });
    watch.observe(element);
    return () => watch.disconnect();
  }, [seen]);
  useEffect(() => {
    if (!seen) return;
    let live = true;
    const image = takeOpened(at);
    image.url.then(
      (u) => live && setUrl(u),
      (e: unknown) => live && setProblem(e instanceof Error ? e.message : String(e)),
    );
    return () => {
      live = false;
      image.release();
    };
  }, [seen, at.where, at.channel, at.message, at.index]);
  if (problem) return <AttachedFile file={file} at={at} problem={problem} />;
  return (
    <figure className="attachment image" ref={box}>
      {url ? <img src={url} alt={file.name} /> : <div className="image-placeholder muted">Loading {file.name}…</div>}
    </figure>
  );
}

function AttachedFile({ file, at, problem }: { file: FileInfo; at: FileRef; problem?: string }) {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(problem ?? null);
  async function download() {
    setBusy(true);
    setFailed(null);
    try {
      const blob = await client.request<Blob>({ op: "openFile", ...at });
      await saveFile(blob, file.name);
    } catch (e) {
      setFailed(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="attachment file">
      <FileIcon size={20} className="file-icon" />
      <div>
        <span className="file-name">{file.name}</span> <small className="muted">{size(file.size)}</small>
        {failed && <small className="error"> {failed}</small>}
      </div>
      <button type="button" onClick={() => void download()} disabled={busy}>
        <DownloadIcon size={16} />
        {busy ? "Downloading…" : "Download"}
      </button>
    </div>
  );
}

/// The Android app's bridge for saving files into Downloads, whose WebView
/// ignores download links: a save opened by name and type, written in
/// pieces of at most 1 MB as base64, then finished or aborted. Each call
/// answers what it gives, or "!" and why it failed.
interface SaveBridge {
  open(name: string, type: string): string;
  write(handle: string, base64: string): string;
  finish(handle: string): string;
  abort(handle: string): void;
}

const SAVE_PIECE = 1_000_000;

/// A bridge answer, or what it says went wrong as an error.
function bridged(answer: string): string {
  if (answer.startsWith("!")) throw new Error(answer.slice(1));
  return answer;
}

async function saveFile(blob: Blob, name: string): Promise<void> {
  const bridge = (globalThis as { comvoipFiles?: SaveBridge }).comvoipFiles;
  if (bridge) {
    const handle = bridged(bridge.open(name, blob.type || "application/octet-stream"));
    try {
      for (let at = 0; at < blob.size; at += SAVE_PIECE) {
        const bytes = new Uint8Array(await blob.slice(at, at + SAVE_PIECE).arrayBuffer());
        let text = "";
        for (let i = 0; i < bytes.length; i += 0x8000) {
          text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
        }
        bridged(bridge.write(handle, btoa(text)));
      }
      alertSaved(bridged(bridge.finish(handle)));
    } catch (e) {
      bridge.abort(handle);
      throw e;
    }
    return;
  }
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  // The browser has taken the file by then; long enough for a slow one.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

function alertSaved(where: string) {
  const note = document.createElement("div");
  note.className = "toast";
  note.setAttribute("role", "status");
  note.textContent = `Saved to ${where}`;
  document.body.append(note);
  setTimeout(() => note.remove(), 4000);
}

/// Friends, friend requests and conversations with friends.
function Home({ home, screen }: { home: HomeScreen; screen: Screen }) {
  const [grouping, setGrouping] = useState(false);
  const open = home.conversation;
  useTitle(open?.name ?? "Home", unreadCount(screen));
  const [pane, setPane] = useState<Pane>(open ? "main" : "list");
  const paneApp = usePaneFocus(pane);
  // A conversation opened from elsewhere (joining a call that rings) shows.
  const openKey = open?.key;
  useEffect(() => {
    if (openKey) setPane("main");
  }, [openKey]);
  const show = (conversation: string) => {
    setPane("main");
    void client.request({ op: "home", conversation });
  };
  return (
    <div className="app home-view" data-pane={pane} ref={paneApp}>
      <aside className="sidebar">
        <header className="community">
          <h2>Home</h2>
        </header>
        <nav aria-label="Conversations">
          <ul>
            <li className="channel-row">
              <button
                className={open ? "channel" : "channel active"}
                aria-current={open ? undefined : "page"}
                onClick={() => show("")}
              >
                <span className="sigil" aria-hidden="true">
                  <UsersIcon size={18} />
                </span>
                <span className="channel-name">Friends</span>
                {home.requests.length > 0 && (
                  <>
                    <span className="visually-hidden">{`, ${plural(home.requests.length, "request")}`}</span>
                    <Count n={home.requests.length} />
                  </>
                )}
              </button>
            </li>
          </ul>
          <h3 className="category">
            <span>Conversations</span>
            <span className="row-actions">
              <button
                className="icon-button small"
                onClick={() => setGrouping(true)}
                aria-label="Start a group"
                title="Start a group"
              >
                <PlusIcon size={16} />
              </button>
            </span>
          </h3>
          <ul>
            {home.conversations.map((c) => (
              <li key={c.key} className="channel-row">
                <button
                  className={open?.key === c.key ? "channel active" : "channel"}
                  aria-current={open?.key === c.key ? "page" : undefined}
                  onClick={() => show(c.key)}
                >
                  <Avatar name={c.name} />
                  {/* Named by its content, not an aria-label, so the name
                      is the one shown plus its state, without the avatar's
                      letter. */}
                  <span className="channel-name" aria-hidden="true">
                    {c.name}
                  </span>
                  {c.replaced && (
                    <span className="fine" aria-hidden="true">
                      replaced
                    </span>
                  )}
                  <span className="visually-hidden">
                    {`${c.name}${c.replaced ? ", replaced" : ""}${c.call && !c.call.mine ? ", call in progress" : ""}${c.unread ? `, ${plural(c.count, "unread message")}` : ""}`}
                  </span>
                  {c.call && (
                    <span className="in-call" aria-hidden="true" title="Call in progress">
                      <SpeakerIcon size={16} />
                    </span>
                  )}
                  {c.unread && <Count n={c.count} />}
                </button>
              </li>
            ))}
          </ul>
        </nav>
        <CallBar />
        <Account name={home.displayName} address={home.address} />
      </aside>
      <main className="conversation">
        <OnePaneCallBar />
        <CallVideos
          where={open?.key ?? null}
          members={new Map((open?.view?.community?.members ?? []).map((m) => [m.id, m]))}
        />
        {open && open.connection !== "online" && (
          <div className="banner" role="status">
            {open.connection === "connecting" ? "Connecting…" : "Offline. Reconnecting…"}
          </div>
        )}
        {screen.renamed && <RenamedBanner {...screen.renamed} />}
        {screen.recovery && <RecoveryBanner key={screen.recovery} recovery={screen.recovery} until={screen.recoveryUntil} />}
        <MoveNotices home={screen.home} />
        {open && (open.gone || outOf(open)) && (
          <GoneBanner conversation={open.key} kind={open.kind} gone={open.gone} replaced={open.replaced} out={outOf(open)} />
        )}
        {open?.reading && !open.gone && (
          <div className="banner" role="status">
            {open.reading} can't be reached, so this is the history{" "}
            {open.readFrom ? `${open.readFrom} keeps` : "your home server keeps"}. Nothing can be sent until{" "}
            {open.reading} is back.
          </div>
        )}
        {open &&
          !open.gone &&
          !open.view?.removed &&
          !open.joining &&
          (open.moveTo.length > 0 ||
            open.homes.length > 0 ||
            open.network.length > 0 ||
            (open.view?.community?.replicaServers.length ?? 0) > 0) && (
            <MoveConversation
              key={open.key}
              conversation={open.key}
              host={open.host}
              moveTo={open.moveTo}
              copies={open.homes.length > 0 ? (open.view?.community?.replicasOnHomes ?? null) : null}
              keptAtHome={open.keptAtHome}
              network={open.network}
              named={open.view?.community?.replicaServers ?? []}
            />
          )}
        {open ? (
          <ConversationPane
            conversation={open}
            call={home.conversations.find((c) => c.key === open.key)?.call ?? null}
            unread={home.conversations.find((c) => c.key === open.key)?.count ?? 0}
            onBack={() => setPane("list")}
            contacts={screen.contacts}
            friends={home.friends}
          />
        ) : (
          <Friends home={home} servers={screen.servers} onBack={() => setPane("list")} contacts={screen.contacts} />
        )}
      </main>
      {grouping && <StartGroup home={home} onClose={() => setGrouping(false)} />}
    </div>
  );
}

/// Why this account isn't in group `c`, or null: it is, or `c` is no group.
function outOf(c: NonNullable<HomeScreen["conversation"]>): "removed" | "waiting" | "refused" | null {
  return c.kind === "group" && c.view?.removed ? "removed" : c.joining;
}

function ConversationPane({
  conversation,
  call,
  unread,
  onBack,
  contacts,
  friends,
}: {
  conversation: NonNullable<HomeScreen["conversation"]>;
  call: ConversationCall | null;
  unread: number;
  onBack: () => void;
  contacts: Contacts;
  friends: HomeScreen["friends"];
}) {
  const community = conversation.view?.community ?? null;
  const channel = conversationChannel(conversation.view);
  // With those no longer in it, whose messages keep their names.
  const members = useMemo(
    () =>
      new Map([
        ...Object.entries(conversation.people).map(([id, p]) => [id, former(id, p)] as const),
        ...(community?.members ?? []).map((m) => [m.id, m] as const),
      ]),
    [community, conversation.people],
  );
  useIncomingSound(conversation.messages, conversation.view?.me, channel?.id ?? null);
  const [searching, setSearching] = useState(false);
  const [details, setDetails] = useState(false);
  const [focus, setFocus] = useState<Focus | null>(null);
  useViewing(conversation.key, channel?.id ?? null);
  if (!community || !channel) {
    return (
      <Centered>
        <BackButton label="Conversations" onClick={onBack} />
        {conversation.joining !== "refused" && (
          <p className="muted">
            {conversation.connection === "online" ? "Setting up the conversation…" : "Connecting…"}
          </p>
        )}
        {conversation.notice && <p className="error">{conversation.notice}</p>}
      </Centered>
    );
  }
  // Deleting others' messages is a community moderator's tool.
  const plain = { ...channel, canManageMessages: false };
  const other =
    conversation.kind === "direct" ? community.members.find((m) => m.id !== conversation.view?.me) : undefined;
  const out = outOf(conversation);
  return (
    <>
    <Conversation
      key={conversation.key}
      channel={plain}
      readOnly={
        conversation.replaced
          ? "replaced"
          : out
            ? out
            : conversation.gone
              ? "gone"
              : conversation.reading
                ? "reading"
                : null
      }
      screen={conversation}
      where={conversation.key}
      members={members}
      me={conversation.view?.me}
      conversation={conversation.key}
      title={conversation.name}
      call={call}
      onBack={onBack}
      backLabel="Conversations"
      onSearch={() => setSearching(true)}
      onDetails={conversation.kind === "group" ? () => setDetails(true) : undefined}
      focus={focus}
      unread={unread}
      peer={
        other
          ? { identity: other.id, name: conversation.name, contacts, keyChange: conversation.keyChange }
          : null
      }
    />
    {searching && (
      <SearchDialog
        scope={conversation.name}
        conversation={conversation.key}
        members={members}
        onPick={(hit) => {
          setFocus({ channel: hit.channel, id: hit.id });
          setSearching(false);
        }}
        onClose={() => setSearching(false)}
      />
    )}
    {details && (
      <GroupDetails
        key={conversation.key}
        group={conversation}
        community={community}
        friends={friends}
        onClose={() => setDetails(false)}
      />
    )}
    </>
  );
}

/// A group's name and the people in it: anyone in it may rename it, add
/// friends and leave; its owner may take people out.
function GroupDetails({
  group,
  community,
  friends,
  onClose,
}: {
  group: NonNullable<HomeScreen["conversation"]>;
  community: Community;
  friends: HomeScreen["friends"];
  onClose: () => void;
}) {
  // What was typed and not yet saved; the field follows the name otherwise.
  const [draft, setDraft] = useState<string | null>(null);
  const name = draft ?? group.name;
  const [adding, setAdding] = useState(false);
  const [added, setAdded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { call } = useCall();
  const me = community.members.find((m) => m.id === group.view?.me);
  const fixed = group.gone || group.replaced || group.reading !== null || !group.view?.member;
  const run = (request: Parameters<typeof client.request>[0], then?: () => void) => {
    setBusy(true);
    setError(null);
    setAdded(false);
    client
      .request(request)
      .then(then, (e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const invited = friends.filter((f) => group.invited.includes(f.hex));
  // By members who are their friends: their names come once they join.
  const strangers = group.invited.filter((id) => !friends.some((f) => f.hex === id));
  const others = friends.filter((f) => !community.members.some((m) => m.id === f.hex) && !invited.includes(f));
  const room = GROUP_SIZE - community.members.length - group.invited.length;
  const remove = (id: string, name: string, about = `Remove ${name} from ${group.name}? You can add them again later.`) => (
    <button
      type="button"
      className="danger"
      disabled={busy}
      aria-label={`Remove ${name}`}
      onClick={() => {
        if (confirm(about)) {
          run({ op: "removeFromGroup", key: group.key, member: id });
        }
      }}
    >
      Remove
    </button>
  );
  if (adding) {
    return (
      <AddToGroup
        group={group}
        friends={others}
        room={room}
        onClose={() => setAdding(false)}
        onAdded={() => {
          setAdding(false);
          setAdded(true);
        }}
      />
    );
  }
  const full = room <= 0;
  return (
    <Dialog title="Group details" onClose={onClose}>
      <div className="stack">
        {can(community.permissions, P.manageServer) && !fixed ? (
          <form
            className="field-row"
            onSubmit={(e) => {
              e.preventDefault();
              run({ op: "renameGroup", key: group.key, name }, () => setDraft(null));
            }}
          >
            <label>
              Group name
              <input value={name} onChange={(e) => setDraft(e.target.value)} maxLength={100} />
            </label>
            <button type="submit" disabled={busy || !name.trim() || name.trim() === group.name}>
              Save
            </button>
          </form>
        ) : (
          <h3>{group.name}</h3>
        )}
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        <section className="stack" aria-labelledby="group-people">
          <h3 className="dialog-section" id="group-people">{plural(community.members.length, "member")}</h3>
          <ul className="group-people">
            {community.members.map((m) => (
              <li key={m.id}>
                <Avatar name={label(m)} />
                <span>
                  <strong>{label(m)}</strong>
                  <small className="muted">
                    {m.address}
                    {m.id === me?.id ? " · You" : ""}
                    {m.owner ? " · Owner" : ""}
                  </small>
                </span>
                {me?.owner && m !== me && !fixed && remove(m.id, label(m))}
              </li>
            ))}
            {invited.map((f) => (
              <li key={f.hex} className="invited">
                <Avatar name={f.name} />
                <span>
                  <strong>{f.name}</strong>
                  <small className="muted">Invited · {f.address}</small>
                </span>
                {me?.owner && !fixed && remove(f.hex, f.name)}
              </li>
            ))}
            {me?.owner &&
              !fixed &&
              strangers.map((id, i) => {
                const name = strangers.length > 1 ? `Someone invited (${i + 1})` : "Someone invited";
                return (
                  <li key={id} className="invited">
                    <Avatar name="?" />
                    <span>
                      <strong>{name}</strong>
                      <small className="muted">Not your friend</small>
                    </span>
                    {remove(
                      id,
                      name.toLowerCase(),
                      `Take back this invite to ${group.name}? They can't join then. To add them later, be their friend first.`,
                    )}
                  </li>
                );
              })}
          </ul>
          {strangers.length > 0 && (!me?.owner || fixed) && (
            <p className="fine">
              {plural(strangers.length, "person", "people")} who {strangers.length === 1 ? "isn't" : "aren't"} among your friends{" "}
              {strangers.length === 1 ? "is" : "are"} invited too.
            </p>
          )}
          {!fixed && (
            <Setting
              name="Add friends"
              about={
                full
                  ? `A group holds up to ${GROUP_SIZE} people, those invited included.`
                  : others.length === 0
                    ? "All your friends are in this group or invited."
                    : "They can read the messages already here."
              }
            >
              <button type="button" disabled={busy || full || others.length === 0} onClick={() => setAdding(true)}>
                Add…
              </button>
            </Setting>
          )}
          <p className="fine" role="status">
            {added ? "Invited. They join once their app opens." : ""}
          </p>
        </section>
        {!fixed && (
          <div className="stack apart">
            <Setting name="Leave group" about="It comes off your list, and the messages your devices kept are deleted.">
              <button
                type="button"
                className="danger"
                disabled={busy}
                aria-label="Leave group"
                onClick={() => {
                  if (!confirm(`Leave ${group.name}? The messages your devices kept of it are deleted.`)) return;
                  // A call goes on if leaving is refused.
                  run({ op: "leaveGroup", key: group.key }, () => {
                    if (call?.where === group.key) void calls.leave();
                  });
                }}
              >
                Leave
              </button>
            </Setting>
          </div>
        )}
      </div>
    </Dialog>
  );
}

/// Chooses friends to add to `group`, which has room for `room` more.
function AddToGroup({
  group,
  friends,
  room,
  onClose,
  onAdded,
}: {
  group: NonNullable<HomeScreen["conversation"]>;
  friends: HomeScreen["friends"];
  room: number;
  onClose: () => void;
  onAdded: () => void;
}) {
  const [chosen, setChosen] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title={`Add to ${group.name}`} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          setBusy(true);
          setError(null);
          client
            .request({ op: "addToGroup", key: group.key, identities: chosen })
            .then(onAdded, (e: Error) => {
              setError(e.message);
              setBusy(false);
            });
        }}
      >
        <PickFriends friends={friends} room={room} chosen={chosen} onChange={setChosen} />
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" type="submit" disabled={busy || chosen.length === 0}>
            Add to group
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/// Tick boxes for the friends to add to a group with room for `room` more.
function PickFriends({
  friends,
  room,
  chosen,
  onChange,
}: {
  friends: HomeScreen["friends"];
  room: number;
  chosen: string[];
  onChange: (chosen: string[]) => void;
}) {
  return (
    <fieldset className="stack">
      <legend>Friends to add (up to {room})</legend>
      {friends.map((f) => (
        <label key={f.identity}>
          <input
            type="checkbox"
            checked={chosen.includes(f.identity)}
            disabled={!chosen.includes(f.identity) && chosen.length >= room}
            onChange={(e) =>
              onChange(e.target.checked ? [...chosen, f.identity] : chosen.filter((x) => x !== f.identity))
            }
          />
          <span>{f.name}</span>
        </label>
      ))}
    </fieldset>
  );
}

/// A message to show and scroll to. A new one each time a match is picked,
/// so picking the same one again scrolls to it again.
interface Focus {
  channel: number;
  id: number;
}

/// How long a search waits for typing to pause before it runs.
const SEARCH_PAUSE_MS = 250;

/// Searches the messages this device kept of a community (`channels`) or
/// a conversation (`conversation`), and hands the match picked to `onPick`.
function SearchDialog({
  scope,
  channels,
  conversation,
  members,
  webhooks = NO_WEBHOOKS,
  onPick,
  onClose,
}: {
  /// The community's or conversation's name.
  scope: string;
  channels?: Channel[];
  conversation?: string;
  members: Map<string, Member>;
  /// The community's webhooks, whose posts show under their names.
  webhooks?: Webhook[];
  onPick: (hit: SearchHit) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState("");
  const [result, setResult] = useState<SearchResult | null | undefined>(undefined);
  const [searched, setSearched] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(0);

  useEffect(() => {
    const wanted = query.trim();
    if (terms(wanted).length === 0) {
      latest.current += 1;
      setResult(undefined);
      setSearched("");
      setBusy(false);
      setError(null);
      return;
    }
    const run = ++latest.current;
    setBusy(true);
    const timer = setTimeout(() => {
      client.request({ op: "search", query: wanted, conversation }).then(
        (value) => {
          if (run !== latest.current) return;
          setResult(value as SearchResult | null);
          setSearched(wanted);
          setError(null);
          setBusy(false);
        },
        (e: unknown) => {
          if (run !== latest.current) return;
          setError(e instanceof Error ? e.message : String(e));
          setBusy(false);
        },
      );
    }, SEARCH_PAUSE_MS);
    return () => clearTimeout(timer);
  }, [query, conversation]);

  const marked = terms(searched);
  return (
    <Dialog title={`Search ${scope}`} onClose={onClose} wide>
      <form className="search" role="search" onSubmit={(e) => e.preventDefault()}>
        <label>
          Search messages
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            autoFocus
            autoComplete="off"
            maxLength={200}
          />
        </label>
      </form>
      <div className="search-status" role="status">
        {error ? null : busy ? (
          "Searching…"
        ) : result === undefined ? (
          "Finds messages this device has kept, by the words they start with."
        ) : result === null ? (
          "This device doesn't keep messages, so there is nothing to search."
        ) : (
          [
            result.hits.length === 0
              ? "No messages found."
              : result.capped
                ? `Showing the newest ${result.hits.length} matches. Add words to narrow it down.`
                : `${result.hits.length} ${result.hits.length === 1 ? "match" : "matches"}.`,
            result.partial ? " Older messages are still being added to search, so some may be missing." : "",
          ].join("")
        )}
      </div>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {!busy && result && result.hits.length > 0 && (
        <ul className="search-results" aria-label="Matches">
          {result.hits.map((hit) => {
            const webhook = webhookName(hit, webhooks);
            const sender = webhook ?? label(members.get(hit.sender));
            const where = channels?.find((c) => c.id === hit.channel)?.name;
            return (
              <li key={`${hit.channel}:${hit.id}`}>
                <button type="button" className="search-hit" onClick={() => onPick(hit)}>
                  <span className="meta">
                    <strong>{sender}</strong>
                    {webhook && <small className="muted">relayed by {label(members.get(hit.sender))}</small>}
                    {where && <span className="muted">#{where}</span>}
                    <time className="muted" dateTime={new Date(hit.serverTime * 1000).toISOString()}>
                      {time(hit.serverTime)}
                    </time>
                  </span>
                  {hit.text && <Marked text={hit.text} terms={marked} />}
                  {hit.files.map((name, i) => (
                    <span key={i} className="file-name muted">
                      <Marked text={name} terms={marked} />
                    </span>
                  ))}
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </Dialog>
  );
}

/// `text` with each word that begins with one of `terms` marked.
function Marked({ text, terms }: { text: string; terms: string[] }) {
  return (
    <span className="search-text">
      {segments(text).map((s, i) =>
        s.word && terms.some((t) => s.word!.startsWith(t)) ? <mark key={i}>{s.text}</mark> : <Fragment key={i}>{s.text}</Fragment>,
      )}
    </span>
  );
}

function Friends({
  home,
  servers,
  onBack,
  contacts,
}: {
  home: HomeScreen;
  servers: ServerTab[];
  onBack: () => void;
  contacts: Contacts;
}) {
  const [movingHome, setMovingHome] = useState(false);
  const [verifying, setVerifying] = useState<{ identity: string; name: string } | null>(null);
  const [address, setAddress] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [changingKeys, setChangingKeys] = useState(false);
  const [linkingDevice, setLinkingDevice] = useState(false);
  const [settings, setSettings] = useState(false);

  async function run(action: () => Promise<unknown>) {
    setError(null);
    setBusy(true);
    try {
      await action();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="friends">
      <header className="channel-header">
        <BackButton label="Conversations" onClick={onBack} />
        <h2>Friends</h2>
      </header>
      <div className="friends-body">
        <form
          className="add-friend"
          onSubmit={(e: FormEvent) => {
            e.preventDefault();
            void run(async () => {
              await client.request({ op: "addFriend", address });
              setAddress("");
            });
          }}
        >
          <label>
            Add a friend by their address
            <input
              value={address}
              onChange={(e) => setAddress(e.target.value)}
              placeholder="name@chat.example"
              autoComplete="off"
              spellCheck={false}
            />
          </label>
          <button className="primary" type="submit" disabled={busy || !address.trim()}>
            Send request
          </button>
        </form>
        {(error ?? home.notice) && (
          <p className="error" role="alert">
            {error ?? home.notice}
          </p>
        )}
        {home.requests.length > 0 && (
          <section aria-label="Friend requests">
            <h3>Friend requests</h3>
            <ul className="people">
              {home.requests.map((r) => (
                <li key={r.id}>
                  <Avatar name={r.name} />
                  <span className="who">
                    <strong>{r.name}</strong>
                    <small className="muted">{r.address}</small>
                  </span>
                  <button
                    disabled={busy}
                    onClick={() => void run(() => client.request({ op: "answerRequest", id: r.id, accept: false }))}
                  >
                    Decline
                  </button>
                  <button
                    disabled={busy}
                    onClick={() => void run(() => client.request({ op: "answerRequest", id: r.id, accept: true }))}
                  >
                    Accept
                  </button>
                </li>
              ))}
            </ul>
          </section>
        )}
        {home.asked.length > 0 && (
          <section aria-label="Sent requests">
            <h3>Sent requests</h3>
            <ul className="people">
              {home.asked.map((a) => (
                <li key={a.identity}>
                  <Avatar name={a.name} />
                  <span className="who">
                    <strong>{a.name}</strong>
                    <small className="muted">{a.address}</small>
                    <small className="muted">{a.waiting ? "Waiting to deliver" : "Waiting for them to accept"}</small>
                  </span>
                  <button
                    disabled={busy}
                    aria-label={`Cancel the request to ${a.name}`}
                    onClick={() => void run(() => client.request({ op: "cancelRequest", identity: a.identity }))}
                  >
                    Cancel
                  </button>
                </li>
              ))}
            </ul>
          </section>
        )}
        <section aria-label="Your friends">
          <h3>Your friends</h3>
          {home.friends.length === 0 ? (
            <p className="muted">No friends yet. Ask someone for their address, then add them above.</p>
          ) : (
            <ul className="people">
              {home.friends.map((f) => (
                <li key={f.identity}>
                  <Avatar name={f.name} address={f.address} />
                  <FriendName
                    friend={f}
                    waiting={f.conversation ? undefined : f.waiting ? "Waiting to deliver" : "Setting up messages…"}
                  >
                    <VerifiedBadge identity={f.hex} contacts={contacts} />
                  </FriendName>
                  {f.conversation && (
                    <button onClick={() => void client.request({ op: "home", conversation: f.conversation! })}>
                      Message
                    </button>
                  )}
                  <button
                    className="icon-button small"
                    aria-label={`Verify ${f.name}`}
                    title="Verify"
                    onClick={() => setVerifying({ identity: f.hex, name: f.name })}
                  >
                    <ShieldCheckIcon size={15} />
                  </button>
                  <button
                    className="icon-button small"
                    aria-label={`Remove ${f.name} from friends`}
                    title="Remove friend"
                    onClick={() => {
                      if (confirm(`Remove ${f.name} from your friends?`)) {
                        void run(() => client.request({ op: "removeFriend", identity: f.identity }));
                      }
                    }}
                  >
                    <TrashIcon size={15} />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>
        <label className="toggle">
          <input
            type="checkbox"
            checked={home.dmsAtHome}
            onChange={(e) => void run(() => client.request({ op: "settings", dmsAtHome: e.target.checked }))}
          />
          <span>
            <strong>Keep direct messages on my server</strong>
            <small className="muted">New direct conversations go on your server instead of your friend's.</small>
          </span>
        </label>
        <section aria-label="Your devices">
          <h3>Your devices</h3>
          <p className="muted">
            To use this account on another device, open this site there and sign in, or choose "Use a signed-in
            device" there and link it from here.
          </p>
          <ul className="people">
            {home.devices.map((d) => (
              <li key={d.device}>
                <span className="who">
                  <strong>{d.label || "Unnamed device"}</strong>
                  <small className="muted">
                    Added {new Date(d.issuedAt * 1000).toLocaleDateString()}
                    {d.current ? " · This device" : ""}
                  </small>
                </span>
                {!d.current && (
                  <button
                    className="icon-button small"
                    aria-label={`Remove ${d.label || "Unnamed device"}`}
                    title="Remove device"
                    onClick={() => {
                      const name = d.label || "Unnamed device";
                      if (confirm(`Remove ${name} from your account? It's signed out everywhere and deletes what it kept.`)) {
                        void run(() => client.request({ op: "removeDevice", device: d.device }));
                      }
                    }}
                  >
                    <TrashIcon size={15} />
                  </button>
                )}
              </li>
            ))}
            {home.signedOut.map((d) => (
              <li key={d.device}>
                <span className="who">
                  <strong>{d.label || "Unnamed device"}</strong>
                  <small className="muted">Signed out. It may still hold messages.</small>
                </span>
                <button
                  className="small"
                  aria-label={`Erase it: ${d.label || "Unnamed device"}`}
                  onClick={() => {
                    const name = d.label || "Unnamed device";
                    if (
                      confirm(
                        `Erase ${name}? No device signed in to your account removed it. If it's yours and you didn't remove it, someone has your account's keys: keep it, and change your keys.`,
                      )
                    ) {
                      void run(() => client.request({ op: "eraseOther", device: d.device }));
                    }
                  }}
                >
                  Erase it
                </button>
              </li>
            ))}
          </ul>
          <div className="row">
            <button type="button" onClick={() => setLinkingDevice(true)}>
              Link a device…
            </button>
            <button type="button" onClick={() => setChangingKeys(true)}>
              Change keys…
            </button>
          </div>
          {linkingDevice && <LinkDevice onClose={() => setLinkingDevice(false)} />}
          {verifying && (
            <VerifyDialog
              client={client}
              identity={verifying.identity}
              name={verifying.name}
              contacts={contacts}
              onClose={() => setVerifying(null)}
            />
          )}
          {changingKeys && <ChangeKeys onClose={() => setChangingKeys(false)} />}
        </section>
        {/* Settings opens from the sidebar's foot too, which narrow screens hide. */}
        <section aria-label="This device" className="narrow-settings">
          <h3>This device</h3>
          <div className="row">
            <button type="button" onClick={() => setSettings(true)}>
              <SettingsIcon size={16} />
              Settings…
            </button>
          </div>
          {settings && <Settings onClose={() => setSettings(false)} />}
        </section>
        <section aria-label="Your home">
          <h3>Your home</h3>
          <p className="muted">
            Your account is {home.address}. Its server keeps your sign-in and your saved lists. If you'd rather it lived
            on another server you're a member of, move it there.
          </p>
          <div className="row">
            <button type="button" onClick={() => setMovingHome(true)}>
              Move home…
            </button>
          </div>
          {movingHome && <MoveHome address={home.address} servers={servers} onClose={() => setMovingHome(false)} />}
        </section>
      </div>
    </div>
  );
}

/// Adds a new device to this account from the link it shows under "Use a
/// signed-in device", once the code it shows is typed here.
function LinkDevice({ link, onClose }: { link?: string; onClose: () => void }) {
  const [text, setText] = useState(link ?? "");
  const [address, setAddress] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const [stage, setStage] = useState<"form" | "working" | "done" | "ended">("form");
  const [error, setError] = useState<string | null>(null);

  async function open(from: string) {
    setError(null);
    setStage("working");
    try {
      const accepted = await client.request<{ address: string }>({ op: "linkAccept", link: from });
      setAddress(accepted.address);
      setStage("form");
    } catch (e) {
      setError((e as Error).message);
      setStage("form");
    }
  }
  useEffect(() => {
    // Opened on the next turn, so a mount that is undone at once (as React's
    // development checks do) opens nothing.
    const opening = link ? setTimeout(() => void open(link), 0) : undefined;
    return () => {
      clearTimeout(opening);
      void client.request({ op: "linkCancel" });
    };
    // Opens the link it was given once; the dialog's own form does the rest.
  }, []);

  async function confirmCode(event: FormEvent) {
    event.preventDefault();
    setError(null);
    setStage("working");
    try {
      await client.request({ op: "linkConfirm", code });
      setStage("done");
    } catch (e) {
      setError((e as Error).message);
      setCode("");
      setStage(e instanceof WorkerError && e.code === "LINK_ENDED" ? "ended" : "form");
    }
  }

  const busy = stage === "working";
  return (
    <Dialog title="Link a device" onClose={onClose}>
      {stage === "done" ? (
        <>
          <p role="status">The new device is signed in as {address}.</p>
          <Done onClose={onClose} />
        </>
      ) : stage === "ended" ? (
        <>
          <p role="alert" className="error">
            {error}
          </p>
          <Done onClose={onClose} />
        </>
      ) : address === null ? (
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            void open(text);
          }}
        >
          <p className="muted">
            On the new device, open this site and choose "Use a signed-in device". Scan the QR code it shows with
            this device's camera, or paste its link here.
          </p>
          <label>
            <span>Link from the new device</span>
            <input value={text} onChange={(e) => setText(e.target.value)} disabled={busy} autoFocus />
          </label>
          {error && (
            <p role="alert" className="error">
              {error}
            </p>
          )}
          <div className="actions">
            <button type="button" onClick={onClose}>
              Cancel
            </button>
            <button className="primary" type="submit" disabled={busy || !text.trim()}>
              {busy ? "Opening…" : "Continue"}
            </button>
          </div>
        </form>
      ) : (
        <form className="stack" onSubmit={confirmCode}>
          <p className="link-warning" role="note">
            <strong>Only continue if the new device is in front of you.</strong> It will be signed in as {address},
            with your conversations and friends. Never type a code that someone sends or reads to you.
          </p>
          <label>
            <span>Code shown on the new device</span>
            <input
              value={code}
              onChange={(e) => setCode(e.target.value.replace(/\D/g, "").slice(0, 4))}
              inputMode="numeric"
              autoComplete="one-time-code"
              disabled={busy}
              autoFocus
            />
          </label>
          {error && (
            <p role="alert" className="error">
              {error}
            </p>
          )}
          <div className="actions">
            <button type="button" onClick={onClose}>
              Cancel
            </button>
            <button className="primary" type="submit" disabled={busy || code.length !== 4}>
              {busy ? "Linking…" : "Link device"}
            </button>
          </div>
        </form>
      )}
    </Dialog>
  );
}

/// Locks out every other device, for one that may be in someone else's
/// hands: new keys, a new passkey or password in place of every old one.
function ChangeKeys({ onClose }: { onClose: () => void }) {
  const [recovery, setRecovery] = useState("");
  const [password, setPassword] = useState("");
  const [needs, setNeeds] = useState<{ password: boolean; passkey: boolean; names: string[] } | null>(null);
  const [stage, setStage] = useState<"form" | "working" | "passkey">("form");
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    Promise.all([client.request<{ password: boolean; names: string[] }>({ op: "keyChangeNeeds" }), passkeysLikely()])
      .then(([account, passkey]) => setNeeds({ password: account.password || !passkey, passkey, names: account.names }))
      .catch((e: Error) => setError(e.message));
  }, []);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!needs) return;
    setError(null);
    const problem = needs.password ? await passwordProblem(password, needs.names) : null;
    if (problem) {
      setError(problem);
      return;
    }
    setStage("working");
    try {
      const options = await client.request<Parameters<typeof makePasskey>[0] | null>({
        op: "changeKeysStart",
        recovery,
        passkey: needs.passkey,
        password: needs.password ? password : null,
      });
      let passkey = null;
      if (needs.passkey && options) {
        setStage("passkey");
        passkey = await makePasskey(options);
        setStage("working");
      }
      await client.request({ op: "changeKeysFinish", passkey });
      onClose();
    } catch (e) {
      setStage("form");
      if (e instanceof NoPrf) {
        // A password replaces the passkey this browser can't use.
        setNeeds({ ...needs, password: true, passkey: false });
        setError("Your browser's passkeys can't protect an encrypted account here. Choose a password instead.");
      } else if (e instanceof Cancelled) {
        setError("The passkey prompt was closed. Try again.");
      } else {
        setError(e instanceof Error ? e.message : String(e));
      }
    }
  }

  const busy = stage !== "form";
  return (
    <Dialog title="Change keys" onClose={onClose}>
      <form onSubmit={submit} className="stack">
        <p>
          If a device you no longer have may be in someone else's hands, change your keys. Every other device is
          signed out and deletes what it kept, and your old passkeys and password stop working: you make new ones now.
        </p>
        {needs?.passkey && (
          <p className="muted">
            If your passkeys sync through an account someone else could open, such as a keychain on a stolen phone,
            secure that account too: it will hold your new passkey as well.
          </p>
        )}
        <label>
          <span>Recovery key</span>
          <input
            value={recovery}
            onChange={(e) => setRecovery(e.target.value)}
            autoComplete="off"
            spellCheck={false}
            disabled={busy}
            autoFocus
          />
          <small className="muted">
            You need your recovery key to change keys. Without it, remove the device and change your passkey
            provider's and password's own security.
          </small>
        </label>
        {needs?.password && (
          <label>
            <span>New password</span>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="At least 12 characters"
              autoComplete="new-password"
              aria-describedby="changed-password-hint"
              disabled={busy}
            />
            <PasswordHint id="changed-password-hint" password={password} names={needs.names} />
          </label>
        )}
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onClose} disabled={busy}>
            Cancel
          </button>
          <button className="primary" type="submit" disabled={!needs || !recovery.trim() || busy}>
            {stage === "passkey" ? "Waiting for your passkey…" : stage === "working" ? "Changing keys…" : "Change keys"}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

function StartGroup({ home, onClose }: { home: HomeScreen; onClose: () => void }) {
  const [chosen, setChosen] = useState<string[]>([]);
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title="Start a group" onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          setBusy(true);
          setError(null);
          client
            .request({ op: "startGroup", identities: chosen, name })
            .then(onClose, (e: Error) => setError(e.message))
            .finally(() => setBusy(false));
        }}
      >
        <label>
          Group name
          <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} placeholder="Weekend plans" />
        </label>
        {home.friends.length > 0 ? (
          <PickFriends friends={home.friends} room={GROUP_SIZE - 1} chosen={chosen} onChange={setChosen} />
        ) : (
          <p className="muted">A group is made of friends. Add one by their address under Friends first.</p>
        )}
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" type="submit" disabled={busy || chosen.length === 0 || !name.trim()}>
            Start group
          </button>
        </div>
      </form>
    </Dialog>
  );
}
