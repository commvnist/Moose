// What these do on loading runs in this order, and their stylesheets stand in
// it (`calls.css` before `status.css`): keep them first.
import "./AccountNotices";
import { appServers } from "./appServers";
import "./Blocking";
import "./calls/CallStage";
import "./calls/Ringing";
import { seedSteps } from "./steps";

import { useEffect, useMemo, useRef, useState } from "react";
import { calls, useInCall } from "./calls/live";
import { stepAtStart } from "./ui/back";
import { Leaving, useLeaving, useStays } from "./Leaving";
import { APP } from "./shared/name";
import { watchUse } from "./activity";
import { showUnreadOnIcon } from "./appBadge";
import { cameAnew, WorkerError } from "./client";
import { client } from "./session";
import { Centered, Logo } from "./ui/Card";
import { quietly, say } from "./ui/Notice";
import { FriendLinkHere } from "./KeyDoubts";
import { store as storeDrafts } from "./drafts";
import { AddFirst, PasteLink } from "./HomeScreen";
import { askToKeep, forgetHadAccount, forgetsUnvisited, hadAccount, noteAccount, noteDamaged } from "./keep";
import { forgetDoor, openedAt } from "./arrive";
import { stirred } from "./quiet";
import { JoinInApp } from "./InApp";
import { openAnyway, useKeyStoreSlow } from "./system";
import { forgetOldNames } from "./typedName";
import { platform } from "./platform";
import { clearBrowser, noPushes, useNotifications, useOpenedFor } from "./notify";
import type { InitReply, Opened } from "./shared/protocol";
import { route, forgetLink } from "./entry/route";
import { SignedOut } from "./entry/SignedOut";
import { triedAgain, noteReload, saidStays, sayStays } from "./entry/reload";
import { SignIn, PasskeyFor } from "./entry/SignInForms";
import { type LockedInfo, PuttingBack, KeyStoreSlow, Unlock } from "./entry/Unlock";
import { Unread, CopyInTheWay, CopyLeft, Lost } from "./entry/Damaged";
import { Onboarding, MoveHere } from "./entry/Onboarding";
import { StartedOver } from "./entry/StartedOver";
import { Shell } from "./shell/Shell";

const { inApp, inPhoneApp } = platform;

showUnreadOnIcon(client);
watchUse(client, () => calls.snapshot().call !== null);

/// Lets the app start anew by itself after a full disk, but not in a call, and
/// says so after it did.
function useStartingAnew() {
  const inCall = useRef(false);
  inCall.current = useInCall();
  useEffect(() => {
    client.mayStartAnew = () => {
      if (inCall.current) return false;
      storeDrafts();
      return true;
    };
    if (cameAnew) say("There is room on this device again, so the app started anew.");
    return () => void (client.mayStartAnew = () => true);
  }, []);
}

export function App() {
  const [account, setAccount] = useState<boolean | null>(null);
  /// Null as the page opens, or with no account. Drawn anew after it failed,
  /// the app goes on with what the worker runs: opened a second time there,
  /// the account's sessions would run twice.
  const [going] = useState(() => (client.screen()?.home ? client.screen() : null));
  const [screen, setScreen] = useState(going);
  useStartingAnew();
  const [failure, setFailure] = useState<Error | null>(null);
  const [removed, setRemoved] = useState<{ keysChanged: boolean; copy: boolean } | null>(null);
  const leaving = useLeaving();
  const stays = useStays();
  // It is said beside the page's own words while the app goes on with it.
  const undeleted = failure instanceof WorkerError && /^(UNDELETED$|LEFT_)/.test(failure.code ?? "");
  const [goesOn, setGoesOn] = useState(false);
  if (undeleted && leaving && !goesOn) setGoesOn(true);
  useEffect(() => {
    if (goesOn && !leaving) location.reload();
  }, [goesOn, leaving]);
  const [moved, setMoved] = useState(false);
  const [signup, setSignup] = useState<"closed" | "open" | "making">("closed");
  const [locked, setLocked] = useState<LockedInfo | null>(null);
  const here = useMemo(route, []);
  // The page was opened with an account here already: one made or signed in
  // to on an invite page joins with that invite itself.
  const [arrived, setArrived] = useState(false);
  // No account is here, and the person didn't take it away.
  const [lost, setLost] = useState(false);
  /// Deleted at the person's word, as it couldn't be read.
  const [erased, setErased] = useState(false);
  /// Where a copy of it is kept.
  const [copy, setCopy] = useState<Opened["copy"]>();
  // Whether the account is one kept from before this server was set up anew,
  // which a setup or invite link waits to know (null until then), and
  // whether the person went on to the app with it all the same.
  const [before, setBefore] = useState<boolean | null>(null);
  const [oldKept, setOldKept] = useState(false);
  /// The link opened here is an app's, to be signed in with a passkey.
  const [forApp, setForApp] = useState(!inApp && openedAt.searchParams.get("by") === "passkey");
  const keyStoreSlow = useKeyStoreSlow();
  useNotifications(client, screen?.notify);
  useOpenedFor(client, screen);

  const took = (r: Opened, erased = false) => {
    setFailure(null);
    if (r.kept) seedSteps(r.kept);
    setErased(erased);
    const gone = !r.account && (erased || (!!r.fresh && hadAccount()));
    if (gone && r.damaged && !erased) noteDamaged();
    setLost(gone);
    setCopy(r.copy);
    // Nothing is left to say at the next start.
    if (erased) r.copy ? noteAccount() : forgetHadAccount();
    setAccount(r.account);
    setArrived(r.account);
    if (!r.account) {
      noPushes();
      appServers?.signedOut();
      quietly(
        client
          .request<boolean>({ op: "signupOpen" })
          .then((open) => setSignup((now) => (open && now === "closed" ? "open" : now))),
      );
    }
  };

  useEffect(() => {
    forgetOldNames();
    const stop = client.onScreen((screen) => {
      stirred();
      setScreen(screen);
    });
    const stopRemoved = client.onRemoved((keysChanged, copy) => {
      void clearBrowser();
      setRemoved({ keysChanged, copy });
      setAccount(false);
      setScreen(null);
    });
    const start = going ? Promise.resolve<InitReply>({ account: true }) : client.open<InitReply>({ op: "init", step: stepAtStart(), stays: saidStays() }, setFailure);
    start
      .then((r) => {
        if (!("locked" in r)) return took(r);
        setFailure(null);
        setLocked(r.locked);
      })
      .catch((error: Error) => setFailure(error));
    return () => {
      stop();
      stopRemoved();
    };
  }, []);

  useEffect(() => {
    if (!account) return;
    forgetDoor();
    appServers?.signedIn();
    noteAccount();
    void askToKeep(false);
  }, [account]);

  useEffect(() => {
    if (!arrived || (here.page !== "claim" && here.page !== "invite")) return;
    client
      .request<boolean>({ op: "fromBefore", claim: here.page === "claim" ? here.token : null })
      .then(setBefore, () => setBefore(false));
  }, [arrived, here]);

  if (removed) {
    // There are no copies on a phone, whatever failed there. Where one is left,
    // they are to quit the app for it, which waits while the page has to stay.
    const copyLeft = removed.copy && !inPhoneApp;
    return (
      <SignedOut saysLeaving>
        <Logo />
        {removed.keysChanged ? (
          <>
            <h1>Your account's keys were changed.</h1>
            <p className="muted">
              This device still had the old ones, so what was stored here {leaving ? "is to be deleted" : "is deleted"}: your messages on this device
              {copyLeft || inPhoneApp || leaving ? "" : `, and any copy ${APP} kept of them after a damage`}.
            </p>
            <Leaving />
            {copyLeft && !stays && <CopyLeft />}
            <p className="muted">
              To use your account here again, sign in with your new {inApp ? "password and account code, or from a signed-in device" : "passkey, or password and account code"}. Your
              communities, friends and conversations come back. Messages that were only on this device can't be brought back.
            </p>
          </>
        ) : (
          <>
            <h1>This device was removed from your account.</h1>
            <p className="muted">{leaving ? "What was stored here is to be deleted." : copyLeft ? "What was stored here is deleted." : "Nothing of your account is kept on it now."} To use it again, sign in.</p>
            <Leaving />
            {copyLeft && !stays && <CopyLeft />}
          </>
        )}
        <button className="primary" disabled={stays} onClick={() => location.reload()}>
          Sign in
        </button>
      </SignedOut>
    );
  }

  if (locked && account === null) {
    return (
      <Unlock
        locked={locked}
        onUnread={(error) => {
          setLocked(null);
          setFailure(error);
        }}
        onOpen={(opened) => {
          setLocked(null);
          setAccount(opened);
          setArrived(opened);
        }}
      />
    );
  }

  if (failure instanceof WorkerError && failure.code === "UNREAD") return <Unread why={failure.message} onErased={(r) => took(r, true)} />;
  if (failure) {
    const code = failure instanceof WorkerError ? failure.code : undefined;
    const full = /(^|_)FULL$/.test(code ?? "");
    return (
      <SignedOut saysLeaving>
        <Logo />
        <h1>
          {full && !undeleted
            ? "This device is out of space"
            : code === "IN_USE"
              ? `What ${APP} stored here is still in use`
              : code === "MEND_UNREAD"
                ? `What ${APP} stored here couldn't be read`
                : code === "UNSURE" || code === "LEAVING"
                  ? "Your account isn't opened yet"
                  : undeleted
                    ? `What ${APP} stored here isn't deleted yet`
                    : "Something went wrong"}
        </h1>
        {goesOn ? <Leaving /> : <p className="muted">{failure.message}</p>}
        {code === "IN_USE" && triedAgain && (
          <p className="error" role="alert">
            Still in use. Reloading alone doesn't help while something has it open.
          </p>
        )}
        {code === "MEND_UNREAD" && triedAgain && (
          <p className="error" role="alert">
            It still can't be read.
          </p>
        )}
        <button
          className="primary"
          disabled={stays}
          onClick={() => {
            noteReload();
            location.reload();
          }}
        >
          Reload
        </button>
        {full && <CopyInTheWay />}
        {code === "UNSURE" && (
          <>
            <p className="muted">If that doesn't help and you didn't sign out here, you can open your account.</p>
            <button
              type="button"
              className="link"
              onClick={() => {
                sayStays();
                location.reload();
              }}
            >
              I didn't sign out: open it
            </button>
          </>
        )}
        {(code === "LEFT_IN_USE" || code === "LEFT_UNREAD" || code === "LEFT_MEND_FULL") && (
          <>
            <p className="muted">
              {full ? "If you can't free that much" : "If that doesn't help"}, {APP} can delete it without mending what is damaged first.
            </p>
            <button type="button" className="link" onClick={() => void openAnyway().then(() => location.reload())}>
              Delete it all the same
            </button>
          </>
        )}
        {(code === "IN_USE" || code === "MEND_UNREAD" || code === "MEND_FULL") && (
          <>
            <p className="muted">
              {full ? "If you can't free that much" : "If that doesn't help"}, you can open it as it is.{" "}
              {!full && !inPhoneApp && `${APP} keeps a copy first if it can. `}What is stored here may then be deleted, with every
              message that is only on this device. You'd then need your password, passkey or recovery key to sign in again.
            </p>
            <button type="button" className="link" onClick={() => void openAnyway().then(() => location.reload())}>
              Open it as it is
            </button>
          </>
        )}
      </SignedOut>
    );
  }
  if (account === null) {
    return (
      <Centered>
        <p className="muted">Loading…</p>
        {keyStoreSlow && <KeyStoreSlow />}
        <PuttingBack />
      </Centered>
    );
  }
  if (!account && lost) {
    return (
      <Lost
        copy={copy}
        erased={erased}
        onDone={() => {
          setLost(false);
          setArrived(true);
          setAccount(true);
        }}
        onWithout={() => {
          forgetHadAccount();
          setLost(false);
        }}
      />
    );
  }
  if (here.page === "move") {
    if (account && !moved) {
      return (
        <Centered>
          <Logo />
          <h1>This {inApp ? "app" : "browser"} already has an account here</h1>
          <p className="muted">
            To move another account to {location.hostname}, use a browser that isn't signed in here, or{" "}
            {inApp ? "sign out of the one here" : "remove this device from its account"} first.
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
  // One who signs in here goes on with the link; others take it with them.
  if (here.page === "friend" && !account) {
    return (
      <SignedOut>
        <Logo />
        <FriendLinkHere link={here.link} address={here.address} />
        <h2>Is your account on {location.hostname}?</h2>
        <SignIn onDone={() => setAccount(true)} />
      </SignedOut>
    );
  }
  // What it shows is on its way: none of the pages for who isn't signed in.
  if (account && !screen) {
    return (
      <Centered>
        <p className="muted">Loading…</p>
      </Centered>
    );
  }
  const linked = arrived && (here.page === "claim" || here.page === "invite");
  if (linked && before === null) {
    return (
      <Centered>
        <p className="muted">Loading…</p>
      </Centered>
    );
  }
  // One that left the community here, or was put out of it, is told that:
  // it may have joined since.
  const leftHere = /^(left|removed|banned)$/.test(screen?.servers.find((s) => s.home)?.out ?? "");
  // Without a link, an account in use on other servers goes on: a banner in
  // the app says it.
  if (
    account &&
    screen &&
    !oldKept &&
    (linked ? before : screen.startedOver && !leftHere && screen.servers.every((s) => s.home))
  ) {
    return <StartedOver screen={screen} leftHere={leftHere} next={linked ? openedAt.href : null} onKeep={() => setOldKept(true)} />;
  }
  if (account && screen) {
    return (
      <Shell
        screen={screen}
        join={here.page === "join" ? here : here.page === "invite" && arrived ? { host: location.host, code: here.code } : null}
        hosted={here.page === "invite"}
        link={here.page === "link" ? here.link : null}
        befriends={here.page === "friend"}
      />
    );
  }
  if (here.page === "link" && forApp) {
    return (
      <SignedOut>
        <Logo />
        <h1>Sign in the app with your passkey</h1>
        <PasskeyFor link={here.link} onBack={() => setForApp(false)} />
      </SignedOut>
    );
  }
  if (here.page === "link") {
    return (
      <SignedOut>
        <Logo />
        <h1>Open this on your signed-in device</h1>
        <p className="muted">
          This link adds a new device to an account at {location.host}. Open it on a phone or computer that is already
          signed in here, or paste it there under Settings › Privacy and security › Link a device.
        </p>
        <p className="muted">
          If your account is on another server, this link can't add to it: on the new device, open Moose at that server's
          address, and choose "Use a signed-in device" there.
        </p>
        {!inApp && (
          <button type="button" className="primary" onClick={() => setForApp(true)}>
            Sign in the app with your passkey
          </button>
        )}
        <button
          className="link"
          onClick={() => {
            forgetLink();
            location.reload();
          }}
        >
          Sign in on this device instead
        </button>
      </SignedOut>
    );
  }
  if (here.page === "join") {
    return (
      <SignedOut>
        <Logo />
        <h1>Sign in to join</h1>
        <p className="muted">
          You aren't signed in to {location.hostname} {inApp ? "in this app" : "in this browser"} yet. Sign in, and the join
          continues.
        </p>
        <SignIn onDone={() => setAccount(true)} />
        {!inApp && <JoinInApp host={here.host} code={here.code} />}
      </SignedOut>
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
    <SignedOut>
      <Logo />
      <h1>Welcome to {APP}</h1>
      <AddFirst />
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
      <PasteLink />
      <h2>Already have an account here?</h2>
      {forgetsUnvisited && (
        <p className="muted">
          If your account was here, sign in to use it again: this browser may have deleted it.
        </p>
      )}
      <SignIn second={signup === "open"} onDone={() => setAccount(true)} />
    </SignedOut>
  );
}
