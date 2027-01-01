import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { KeyTaken, ListsFrom, NewSignIns, NoPassword, PasskeysChanged, PasswordChanged, PasswordWaiting, useLockLeft } from "./AccountNotices";
import { appServers } from "./appServers";
import { BlockButton, BlockedBanner } from "./Blocking";
import { CallBar } from "./calls/CallBar";
import { CallSide } from "./calls/CallStage";
import { calls, useCallSounds, useInCall } from "./calls/live";
import { Ringing } from "./calls/Ringing";
import { useMuteKey, useTalkKey } from "./callHotkeys";
import { seedSteps, useOnePane, usePlace } from "./steps";
import { WentOn } from "./WentOn";
import { stepAtStart, useBack } from "./ui/back";
import { Keyboard } from "./Keyboard";
import { Leaving, useLeaving, useStays } from "./Leaving";
import { useTitle } from "./title";
import { APP } from "./shared/name";
import { lacksNames } from "./shared/names";
import { NewPassword } from "./NewPassword";
import { watchUse } from "./activity";
import { showUnreadOnIcon, unreadCount } from "./appBadge";
import { cameAnew, WorkerError } from "./client";
import { client } from "./session";
import { ErrorBoundary, Part, Row, type Retry } from "./ErrorBoundary";
import { Avatar } from "./ui/Avatar";
import { ask } from "./ui/ask";
import { Centered, Logo } from "./ui/Card";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { useHeldOrder } from "./ui/heldOrder";
import { useToday } from "./ui/today";
import { useListsHere } from "./ui/listsHere";
import { Notice, orSay, quietly, say, wordsOf } from "./ui/Notice";
import { NeedsOwner } from "./NeedsOwner";
import { NoticeBar, NoticeDialogs } from "./NoticeBar";
import { RecoveryNotices } from "./RecoveryNotices";
import { HelperNotices, HelpThem } from "./HelpFromFriends";
import { StrictLock, useStrict } from "./Stricter";
import { useNotice } from "./notices";
import { EditsWithout, MachineNotices, useChangeLost } from "./MachineNotices";
import { HomeIcon, LockIcon, PlusIcon, SettingsIcon, ShieldCheckIcon, SpeakerIcon, TrashIcon, UsersIcon } from "./icons/index";
import { Foot, RailFoot, StatusLine, useLine } from "./Status";
import { stateOf, STATE_NAMES, type MemberStatus } from "./shared/status";
import { MutedMark, PlaceMenu, placeRow } from "./PlaceMenu";
import { useRestartable } from "./restart";
import { RepairMessages } from "./RepairMessages";
import { OwnSettings } from "./Settings";
import { ChangeKeys } from "./changeKeys";
import { LinkDevice } from "./devices";
import { LOCK_CHANGED, openSettings, useRun } from "./settingsState";
import { LastSight, SetupCard } from "./Setup";
import { keyHere } from "./recovery";
import { useWayIn } from "./WayIn";
import { FriendLinkHere, KeyDoubtNotices, YourFriendLink, openedLink, useBefriend } from "./KeyDoubts";
import { VerifiedBadge, VerifyDialog } from "./Verify";
import { store as storeDrafts } from "./drafts";
import { AddFirst, PasteLink } from "./HomeScreen";
import { askToKeep, forgetHadAccount, forgetsUnvisited, hadAccount, noteAccount, noteDamaged } from "./keep";
import { forgetDoor, openedAt } from "./arrive";
import { stirred } from "./quiet";
import { INVITE_AGAIN_MS, isRefusedInvite, isToWait } from "./shared/refusal";
import { domainOf, invitedTo, isServer, originOf, parseInvite, parseServer, parseServerLink, serverName, typedUrl } from "./shared/links";
import { JoinInApp } from "./InApp";
import { openAnyway, useKeyStoreSlow } from "./system";
import { forgetOldNames } from "./typedName";
import { platform } from "./platform";
import { NotificationOffer, clearBrowser, noPushes, useNotifications, useOpenedFor } from "./notify";
import type {
  Contacts,
  ConversationTab,
  Friend,
  HomeScreen,
  InitReply,
  Opened,
  LockState,
  Screen,
  ServerTab,
} from "./shared/protocol";
import { route, forgetLink } from "./entry/route";
import { SignedOut } from "./entry/SignedOut";
import { triedAgain, noteReload, saidStays, sayStays } from "./entry/reload";
import { SignIn, PasskeyFor } from "./entry/SignInForms";
import { type LockedInfo, PuttingBack, KeyStoreSlow, Unlock } from "./entry/Unlock";
import { Unread, CopyInTheWay, CopyLeft, Lost } from "./entry/Damaged";
import { Onboarding, MoveHere } from "./entry/Onboarding";
import { StartFresh, StartedOver } from "./entry/StartedOver";
import { INPUTS } from "./inputs";
import { ConversationServer } from "./conversation/MoveConversation";
import { StartGroup } from "./group/StartGroup";
import { Count, plural } from "./counts";
import { Chat } from "./conversation/Chat";
import { outOf, ConversationPane } from "./conversation/ConversationPane";
import { useUnreadSound } from "./conversation/arrivals";
import { type Pane, usePaneFocus, BackButton } from "./ui/pane";
import { ConnectionBanner } from "./shell/ConnectionBanner";

const { inApp, inPhoneApp } = platform;

showUnreadOnIcon(client);
watchUse(client, () => calls.snapshot().call !== null);

/// Locks a locked device again after its chosen time without input, by
/// reloading into the unlock screen, and after `AWAY_MINUTES` at most where the
/// person chose that for all devices; never during a call, and the time counts
/// from its end. What is done in the Android app's window for a move, which
/// lies over this page, counts as input here.
const AWAY_MINUTES = 5;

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

function useIdleLock() {
  const away = useStrict("lockAway");
  const inCall = useRef(false);
  inCall.current = useInCall();
  useEffect(() => {
    let idle: number | null = null;
    let last = Date.now();
    const read = () =>
      client.request<LockState>({ op: "lockState" }).then(
        (s) => (idle = !s.asks ? null : away ? Math.min(s.idle ?? AWAY_MINUTES, AWAY_MINUTES) : s.idle),
        () => (idle = null),
      );
    void read();
    const seen = () => (last = Date.now());
    const check = () => {
      if (inCall.current) last = Date.now();
      else if (idle !== null && Date.now() - Math.max(last, platform.moveUsed()) >= idle * 60_000) location.reload();
    };
    for (const name of INPUTS) addEventListener(name, seen, { capture: true, passive: true });
    addEventListener(LOCK_CHANGED, read);
    document.addEventListener("visibilitychange", check);
    const timer = setInterval(check, 15_000);
    return () => {
      for (const name of INPUTS) removeEventListener(name, seen, { capture: true });
      removeEventListener(LOCK_CHANGED, read);
      document.removeEventListener("visibilitychange", check);
      clearInterval(timer);
    };
  }, [away]);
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
              To use your account here again, sign in with your new {inApp ? "password, or from a signed-in device" : "passkey or password"}. Your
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

/// The server rail beside the shown server's community, and a join the
/// page was opened for.
function Shell({
  screen,
  join,
  hosted,
  link,
  befriends,
}: {
  screen: Screen;
  join: { host: string; code: string } | null;
  /// `join` is this server's own invite page, which an account already in
  /// that community, or not yet known not to be, opens as its app.
  hosted: boolean;
  link: string | null;
  /// Opened with a friend link, which Friends takes.
  befriends: boolean;
}) {
  // The notices and what is open name days too.
  useToday();
  const [joining, setJoining] = useState(join);
  // Join was pressed: the dialog stays until the join is answered.
  const [taken, setTaken] = useState(false);
  const invited = hosted && joining ? screen.servers.find((s) => s.host === invitedTo(joining.host, joining.code)) : undefined;
  const [adding, setAdding] = useState(false);
  const [linkingFrom, setLinkingFrom] = useState(link);
  useEffect(() => {
    // Not before the server says so: an account taken out while the app
    // was closed still counts as a member here until then.
    if (!invited?.confirmed || taken) return;
    // It may hold the key of the names here, for one who lacks it.
    if (joining && lacksNames(screen.view)) quietly(client.request({ op: "join", host: joining.host, inviteCode: joining.code }));
    setJoining(null);
  }, [invited?.confirmed, taken]);
  useUnreadSound(screen);
  useCallSounds();
  useRenamed(screen.renamed);
  useLockLeft(screen.home?.lockLeft);
  const conversation = screen.atHome ? (screen.home?.conversation ?? null) : null;
  useChangeLost(client, (screen.atHome ? conversation : screen)?.changesLost?.[0], conversation?.key);
  const inCall = useInCall();
  useMuteKey(calls, inCall);
  useTalkKey(calls, inCall);
  useIdleLock();
  const parts = [screen, screen.home?.conversation];
  useRestartable(inCall, parts.some((at) => !!at && at.pending.length + at.uploads.length > 0));
  useEffect(() => {
    // The invite's code or the link is held here now; keep it out of the
    // address bar.
    // A setup link that someone signed in opened has nothing left to do.
    if (join || link || befriends || location.pathname === "/claim") forgetLink();
    if (befriends && openedLink.text) orSay(client.request({ op: "home", conversation: null }));
  }, [join, link, befriends]);
  return (
    <div className="shell">
      <LastSight screen={screen} />
      <ErrorBoundary what="the notices" fallback={noticesFailed}>
        <NoticeBar />
        <ListsFrom at={screen.home?.listsFrom ? screen.home.listsFrom / 1000 : null} />
        <KeyDoubtNotices home={screen.home} />
        <MoveNotices home={screen.home} />
        <AccountWarning screen={screen} />
        <MachineNotices host={screen.home?.hostState} />
        <EditsWithout screen={screen} />
        <NeedsOwner home={screen.home} />
        <StrictLock screen={screen} />
        <RecoveryNotices screen={screen} />
        {screen.home && <HelperNotices screen={screen} home={screen.home} />}
        <NotificationOffer client={client} screen={screen} />
        {screen.home && <NoPassword home={screen.home} />}
      </ErrorBoundary>
      <ServerRail screen={screen} onAdd={() => setAdding(true)} />
      <Part what="the place shown" reset={screen.atHome ? null : screen.host}>
        {screen.atHome && screen.home ? (
          <Home home={screen.home} screen={screen} />
        ) : (
          <Chat key={screen.host} screen={screen} onJoin={() => setAdding(true)} />
        )}
      </Part>
      {joining && (!invited || invited.out !== null || taken) && (
        <JoinDialog
          host={joining.host}
          code={joining.code}
          waits={screen.joinWaits}
          onJoin={() => setTaken(true)}
          onClose={() => setJoining(null)}
        />
      )}
      {adding && <AddServer waits={screen.joinWaits} onClose={() => setAdding(false)} />}
      <OwnSettings screen={screen} />
      {linkingFrom && <LinkDevice link={linkingFrom} onClose={() => setLinkingFrom(null)} />}
      <ErrorBoundary what="a notice" fallback={noticesFailed}>
        <PlaceMenu screen={screen} />
        {screen.home && <Ringing conversations={screen.home.conversations} />}
        <Keyboard client={client} screen={screen} />
        {screen.home && (
          <>
            <PasswordChanged home={screen.home} />
            <KeyTaken places={screen.keyTakenIn} />
            <PasswordWaiting home={screen.home} />
            <PasskeysChanged home={screen.home} />
            <NewSignIns home={screen.home} keyHere={keyHere(screen)} />
          </>
        )}
        <NoticeDialogs />
      </ErrorBoundary>
    </div>
  );
}

/// Stands where a notice would: it may have been one about the account.
const noticesFailed = (retry: Retry) => (
  <div className="banner" role="alert">
    <p>A notice can't be shown.</p>
    <button type="button" onClick={() => retry()}>
      Try again
    </button>
  </div>
);

function initials(name: string): string {
  const words = name.split(/[\s.]+/).filter(Boolean);
  return (words.length > 1 ? words[0][0] + words[1][0] : name.slice(0, 2)).toUpperCase();
}

/// Something is new; where it can be counted, a count stands instead.
const NewsDot = () => <span className="dot" aria-hidden="true" />;

function ServerRail({ screen, onAdd }: { screen: Screen; onAdd: () => void }) {
  const waiting = screen.home?.conversations.reduce((n, c) => n + (c.unread && !c.muted ? c.count : 0), 0) ?? 0;
  return (
    <nav className="rail" aria-label="Servers">
      <button
        className={screen.atHome ? "server home active" : "server home"}
        aria-label={`Home${waiting ? `, ${plural(waiting, "unread message")}` : ""}${screen.home?.requests.length ? ", news" : ""}`}
        aria-current={screen.atHome ? "page" : undefined}
        title="Home: friends and conversations"
        onClick={() => orSay(client.request({ op: "home" }))}
      >
        <HomeIcon size={20} />
        {waiting > 0 ? <Count n={waiting} /> : !screen.atHome && !!screen.home?.requests.length && <NewsDot />}
      </button>
      <ul>
        {screen.servers.map((s: ServerTab) => {
          const name = s.name ?? serverName(s.host);
          const label = `${name}${s.mentions ? `, ${plural(s.mentions, "mention")}` : ""}${s.unread ? ", new messages" : ""}${s.connection === "offline" ? ", offline" : ""}`;
          return (
            <li key={s.host}>
              <button
                className={s.host === screen.host && !screen.atHome ? "server active" : "server"}
                {...(s.member ? placeRow({ kind: "community", where: s.host, name }) : {})}
                aria-current={s.host === screen.host && !screen.atHome ? "page" : undefined}
                title={`${name} (${serverName(s.host)})`}
                onClick={() => orSay(client.request({ op: "switch", host: s.host }))}
              >
                {/* The initials stand in for the server's picture, so they
                    are named as one, by the server's name. */}
                <span role="img" aria-label={label}>
                  {initials(name)}
                </span>
                {s.mentions > 0 ? <Count n={s.mentions} /> : s.unread && <NewsDot />}
              </button>
            </li>
          );
        })}
      </ul>
      <button className="server add" onClick={onAdd} aria-label="Add a server" title="Add a server">
        <PlusIcon size={20} />
      </button>
      {/* Where the sidebar, with its foot, gives way to a conversation. */}
      {screen.home ? (
        <RailFoot name={screen.home.displayName} address={screen.home.address} />
      ) : (
        <button className="server own" onClick={() => openSettings()} aria-label="Settings" title="Settings">
          <SettingsIcon size={20} />
        </button>
      )}
    </nav>
  );
}

/// Joining a server from an invite link someone sent.
function AddServer({ waits, onClose }: { waits: string | null; onClose: () => void }) {
  const [link, setLink] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [invite, setInvite] = useState<{ host: string; code: string } | null>(null);
  /// A server's bare address, which joins nothing.
  const [bare, setBare] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  if (invite) return <JoinDialog host={invite.host} code={invite.code} waits={waits} onClose={onClose} />;
  async function next(event: FormEvent) {
    event.preventDefault();
    if (asking) return;
    setError(null);
    setBare(null);
    const own = parseServerLink(typedUrl(link));
    if (own) {
      // A private server's link: for one the account is on that shut it out.
      const { leads, known, refused } = await client.request<{ leads: boolean; known: boolean; refused: boolean }>({ op: "door", ...own, wait: true });
      if (leads && known) onClose();
      else
        setError(
          leads
            ? `That link opens ${serverName(own.host)}. To join a community there, you need an invite link. You can now add friends there by their address.`
            : refused
              ? `${serverName(own.host)} didn't let this device in with that link. Ask its owner for the newest one.`
              : `${serverName(own.host)} can't be reached right now. Check your connection, then try again.`,
        );
      return;
    }
    const parsed = parseInvite(typedUrl(link));
    if (parsed?.door) await client.request({ op: "door", host: parsed.host, door: parsed.door });
    if (!parsed) {
      const server = parseServer(link) ?? domainOf(link);
      if (server) {
        setAsking(true);
        const found = await isServer(server);
        setAsking(false);
        if (found === "yes") return setBare(server);
        if (found === "away") return setError(`${server} can't be reached right now. Check your connection, then try again.`);
        setError(
          `No Moose server answers at ${server}. To join a community, paste the invite link you were sent, like ${location.protocol}//chat.example/invite#…, also for a private server.${link.includes("@") ? " An e-mail address doesn't lead to one." : ""}`,
        );
        return;
      }
      setError(`That isn't an invite link. They look like ${location.protocol}//chat.example/invite#…`);
      return;
    }
    setInvite(parsed);
  }
  return (
    <Dialog title="Add a server" onClose={onClose}>
      <form onSubmit={(e) => void next(e).catch((e: unknown) => setError(wordsOf(e)))} className="stack">
        <label>
          <span>Invite link</span>
          <input value={link} onChange={(e) => setLink(e.target.value)} placeholder="Paste the link you were sent" autoFocus data-autofocus />
        </label>
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        {bare && (
          <Notice kind="info">
            {bare} is a server's address. To join a community there with the account you have, you need an invite link from
            someone in it, like {originOf(bare)}/invite#…{" "}
            {appServers ? (
              <>
                If you have another account there,{" "}
                <button type="button" className="link" onClick={() => appServers!.show(bare)}>
                  sign in to it
                </button>
                .
              </>
            ) : (
              <>
                If you have another account there, sign in to it at{" "}
                <a href={originOf(bare)} target="_blank" rel="noreferrer">
                  {bare}
                </a>
                .
              </>
            )}
          </Notice>
        )}
        <FormEnd action="Continue" busy={asking && "Looking for it…"} disabled={!link.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// An invite's community, and joining it with this account. `waits` says why
/// the join isn't through yet, while it is tried again.
function JoinDialog({
  host,
  code,
  waits,
  onJoin,
  onClose,
}: {
  host: string;
  code: string;
  waits: string | null;
  onJoin?: () => void;
  onClose: () => void;
}) {
  const [preview, setPreview] = useState<{ name: string; member_count: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const [again, setAgain] = useState(false);
  const [looking, setLooking] = useState(false);
  const [toWait, setToWait] = useState<Error | null>(null);
  function look() {
    setLooking(true);
    client
      .request<{ name: string; member_count: number }>({ op: "preview", inviteCode: code, host })
      .then(
        (p) => {
          setError(null);
          setToWait(null);
          setPreview(p);
        },
        (e: Error) => {
          setAgain(!isRefusedInvite(e));
          setToWait(isToWait(e) ? e : null);
          setError(e.message);
        },
      )
      .finally(() => setLooking(false));
  }
  useEffect(look, [host, code]);
  useEffect(() => {
    if (!toWait) return;
    const timer = setTimeout(look, INVITE_AGAIN_MS);
    return () => clearTimeout(timer);
  }, [toWait]);
  async function join() {
    onJoin?.();
    setWorking(true);
    setError(null);
    try {
      await client.request({ op: "join", host, inviteCode: code });
      onClose();
    } catch (e) {
      setWorking(false);
      setAgain((e as WorkerError).code === "JOIN_WAITED");
      setError((e as Error).message);
    }
  }
  function cancel() {
    if (working) quietly(client.request({ op: "cancelJoin", host, inviteCode: code }));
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
          <Notice kind="error">{error}</Notice>
        )}
        {working && waits && <Notice kind="info">{waits}</Notice>}
        <FormEnd
          action={error && again ? "Try again" : preview ? `Join ${preview.name}` : "Join"}
          busy={working ? "Joining…" : looking && again && "Trying…"}
          disabled={!preview && !again}
          onAction={() => (preview ? void join() : look())}
          onCancel={cancel}
          stops
        />
      </div>
    </Dialog>
  );
}

/// The direct conversation with a friend, and their state, as known there.
const tabOf = (home: HomeScreen, f: HomeScreen["friends"][number]) => home.conversations.find((c) => c.key === f.conversation);
function presenceOf(home: HomeScreen, f: HomeScreen["friends"][number]) {
  const other = tabOf(home, f)?.other;
  return other && stateOf(other);
}

/// Whose picture stands for a conversation: the friend's it is with, or
/// its own, by its key.
function addressOf(home: HomeScreen, c: ConversationTab): string {
  const friend = c.kind === "direct" ? home.friends.find((f) => f.conversation === c.key) : undefined;
  return friend?.address ?? c.key;
}

/// A friend's name and address, with their status line where they have
/// one, and what is still waited for; `children` (a verified mark, say)
/// follow the name.
function FriendName({
  friend,
  waiting,
  children,
}: {
  friend: { hex: string; name: string; address: string; status?: MemberStatus };
  waiting?: string;
  children?: React.ReactNode;
}) {
  const line = useLine({ id: friend.hex, address: friend.address, status: friend.status });
  return (
    <span className="who">
      <strong>
        {friend.name}
        {children}
      </strong>
      <small className="muted address" title={friend.address}>
        {friend.address}
      </small>
      <StatusLine line={line} />
      {waiting && <small className="muted">{waiting}</small>}
    </span>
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
            disabled={busy}
            onClick={async () => {
              const yes = await ask({
                title: "Remove this conversation from your list?",
                about: "The messages your devices kept of it are deleted.",
                act: "Remove",
              });
              if (yes) act({ op: "removeConversation", key: conversation });
            }}
          >
            Remove from list
          </button>
          {!replaced && !out && (
            <button disabled={busy} onClick={() => act({ op: "restartGroup", key: conversation })}>
              Start a new group
            </button>
          )}
        </div>
      )}
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
    </div>
  );
}

const signInThere = async (host: string, closed: () => void, again: boolean) => {
  const { link, needsDoor } = await client.request<{ link: string; needsDoor: boolean }>({ op: "linkTo", host, path: "/" });
  // In the apps the person goes there from the first page, where the link of
  // a private server can be pasted too.
  if (needsDoor && !(appServers && again)) closed();
  else if (appServers) appServers.show(needsDoor ? "" : link);
  else location.assign(link);
};

/// Asks, then does what `request` says, which takes the account from this
/// device.
async function eraseHere(request: Extract<Parameters<typeof client.request>[0], { op: "followMove" | "followKeys" }>) {
  const yes = await ask({
    title: "Delete your account from this device?",
    about: "This device is signed out, and everything it kept is deleted.",
    act: "Delete",
  });
  if (yes) await client.request(request);
}

/// Has the home the account left take word of the move, which it does only
/// from someone with a way into the account.
function TellHome({ home, moved, onClose }: { home: HomeScreen; moved: NonNullable<HomeScreen["moved"]>; onClose: () => void }) {
  const here = serverName(location.host);
  const way = useWayIn(home.noPassword === true);
  const { busy, error, run } = useRun();
  const tell = (event: FormEvent) => {
    event.preventDefault();
    void run(async () => {
      if (!(await client.request<boolean>({ op: "moveAllow", host: moved.host, way: await way.show() }))) {
        throw new Error(`${here} doesn't answer. Try again later.`);
      }
      onClose();
    });
  };
  return (
    <Dialog title={`Tell ${here} that you moved`} onClose={onClose}>
      <form className="stack" onSubmit={tell}>
        <p>It then sends people to {moved.address}, and your other devices follow. It asks for your sign-in there to know that it's you.</p>
        {way.fields(busy)}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Tell it" busy={busy && "Telling it…"} disabled={!way.ready} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// What this device knows of a change to the account that its person may
/// not have made, and the way back, which stays open once there is nothing
/// left to say. Whoever didn't move it can take it back.
function MoveNotices({ home }: { home: HomeScreen | null }) {
  const [refusing, setRefusing] = useState(false);
  /// The private server moved to, whose link this device lacks.
  const [closed, setClosed] = useState<string | null>(null);
  const [notMyKeys, setNotMyKeys] = useState(false);
  const refuse = () => setRefusing(true);
  const { moved, heardMove: heard } = home ?? {};
  const here = serverName(location.host);
  useNotice(
    moved && {
      id: "moved",
      level: "act",
      name: "Your account moved",
      text: (
        <>
          Your account moved to {moved.address}. Sign in there to go on with it: here it only shows what this device has,
          and sends nothing to {here}.
          {moved.untold && " That server doesn't know yet, and still gives people your old address."}
          {closed === moved.host && (
            <>
              {" "}
              {serverName(moved.host)} is private, and this device doesn't have its link. A device signed in there shows it
              in Settings. {appServers ? "Copy that link, press the button again, and paste it on the next page." : "Open that link here."}
            </>
          )}
        </>
      ),
      actions: [
        { label: "Sign in there", run: () => signInThere(moved.host, () => setClosed(moved.host), closed === moved.host) },
        ...(moved.untold ? [{ label: "Tell it…", dialog: (close: () => void) => <TellHome home={home!} moved={moved} onClose={close} /> }] : []),
        { label: "I didn't move it", run: refuse },
      ],
    },
  );
  // No signed-in device told this device's home of such a move, so whoever
  // holds a copy of the account's key could have made it up.
  const to = heard && !heard.removed ? heard.address : null;
  useNotice(
    !!to && {
      id: "keys-heard:move",
      level: "act",
      name: "Did you move your account?",
      text: (
        <>
          <strong>Did you move your account to {to}?</strong> Your server knows nothing of it.{" "}
          Nothing has changed on this device. If it wasn't you, someone else has your account's keys.
        </>
      ),
      actions: [
        { label: "I moved it", run: () => client.request({ op: "followMove", address: to, removed: false }) },
        { label: "I didn't move it", run: refuse },
      ],
    },
  );
  useNotice(
    heard?.removed && {
      id: "keys-heard:removal",
      level: "act",
      name: "Did you remove this device?",
      text: (
        <>
          <strong>Did you remove this device from your account{heard.address && ` and move the account to ${heard.address}`}?</strong>{" "}
          Your server knows nothing of it. Nothing was deleted here. If it wasn't you, someone else has your account's
          keys.
        </>
      ),
      actions: [
        { label: "I removed it", run: () => eraseHere({ op: "followMove", address: heard.address, removed: true }) },
        { label: "I didn't remove it", run: refuse },
      ],
    },
  );
  // New keys that a log holds, signed with the recovery key, and that no home
  // has from a signed-in device.
  useNotice(
    home?.heardKeys && {
      id: "keys-heard",
      level: "act",
      name: "Did you change your keys?",
      text: (
        <>
          {notMyKeys ? (
            "Then someone else has your recovery key. Keep this device as it is: make a new recovery key, then change your keys."
          ) : (
            <>
              Something signed with your recovery key says your account's keys were changed, but your server, {here}, knows
              nothing of it. Nothing was deleted here. <strong>Did you change them?</strong>
            </>
          )}
        </>
      ),
      actions: [
        ...(notMyKeys ? [] : [{ label: "I didn't change them", run: () => setNotMyKeys(true) }]),
        { label: "I changed them: delete everything on this device…", run: () => eraseHere({ op: "followKeys" }) },
      ],
    },
  );
  return refusing && <RefuseMove onClose={() => setRefusing(false)} />;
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
      <Dialog key="kept" title="Your account stays" onClose={onClose}>
        <div className="stack">
          <p role="status">
            Your old address is yours again. Now change your keys: until you do, whoever has a copy of them can do this again
            and act as you. A device that isn't signed in keeps its messages, and asks.
          </p>
          <FormEnd action="Change keys…" onAction={() => setStage("keys")} cancel="Later" onCancel={onClose} />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog key="ask" title="Keep your account here" onClose={onClose}>
      <div className="stack">
        <p>
          Your account keeps the address and the devices it had. If you did make the change yourself, close this
          instead.
        </p>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action="Keep it here"
          busy={stage === "working" && "Keeping it…"}
          onAction={() => void keep()}
          onCancel={onClose}
        />
      </div>
    </Dialog>
  );
}

/// Where the account's name was taken, after a move or as it was made: the
/// name it has instead, which the person types to sign in.
function useRenamed(renamed: Screen["renamed"]) {
  useNotice(
    renamed && {
      id: "renamed",
      level: "ask",
      name: renamed.moved ? "Your new name" : "The name you sign in with",
      text: renamed.moved ? (
        <>
          Your address is now <strong>{renamed.address}</strong>. Someone here already has the name “{renamed.from}”: perhaps
          you, with an account from before. Sign in with the new name from now on.
        </>
      ) : (
        <>
          You sign in here as <strong>{renamed.address.split("@")[0]}</strong>, because someone already has the name “
          {renamed.from}”.
        </>
      ),
      actions: [{ label: "Got it", run: () => client.request({ op: "renamedRead" }) }],
    },
  );
}

/// The account's standing problem, which the app hears of once it was on
/// screen. On a device that keeps an account its home
/// doesn't know it is signed in to, or doesn't have any more, with the way
/// out.
function AccountWarning({ screen }: { screen: Screen }) {
  const [open, setOpen] = useState<"again" | "anew" | "renamed" | "fresh" | null>(null);
  const close = () => setOpen(null);
  const address = screen.home?.address;
  const signIn = address ? screen.signIn : null;
  const { warning, repairable } = screen;
  const lacking = screen.home?.lacking;
  useNotice(
    !!warning && {
      id: screen.storageFails ? "storage" : signIn ? "signed-out" : "warning",
      level: "act",
      name: signIn ? "You're signed out" : "Warning",
      text: warning,
      short: screen.storageFails ? `${screen.storageFails === "full" ? "Device full" : "Can't save"}: nothing is sent.` : undefined,
      actions: [
        ...(screen.warningEnds ? [{ label: "OK", run: () => client.request({ op: "warningDone" }) }] : []),
        ...(screen.warningEnds && lacking ? [{ label: "Use what this device has…", run: () => useListsHere(lacking) }] : []),
        ...(repairable ? [{ label: "Repair…", dialog: (close: () => void) => <RepairMessages of={repairable} onClose={close} /> }] : []),
        ...(signIn ? [{ label: signIn === "anew" ? "Make it again…" : "Sign in again…", run: () => setOpen(signIn) }] : []),
        ...(signIn && screen.startedOver ? [{ label: "Start fresh…", run: () => setOpen("fresh") }] : []),
      ],
      onShown: () => quietly(client.request({ op: "warningSeen", warning })),
    },
  );
  return (
    <>
      {open === "fresh" && (
        <Dialog title="Start fresh?" onClose={close}>
          <StartFresh screen={screen} next={null} onKeep={close} keep="Cancel" />
        </Dialog>
      )}
      {open === "again" && address && (
        <Dialog title="Sign in again" onClose={close}>
          <SignIn own={address.slice(0, address.lastIndexOf("@"))} onDone={close} />
        </Dialog>
      )}
      {open === "anew" && address && (
        <SignUpAgain address={address} onClose={close} onRenamed={() => setOpen("renamed")} />
      )}
      {open === "renamed" && (
        <Dialog title="Sign in again" onClose={close}>
          <p>
            Your account is on your server again, under another name, since its old one was taken. The device where you
            made it again shows the new name.
          </p>
          <SignIn own="" onDone={close} />
        </Dialog>
      )}
    </>
  );
}

function SignUpAgain({ address, onClose, onRenamed }: { address: string; onClose: () => void; onRenamed: () => void }) {
  const [password, setPassword] = useState("");
  // The address before and after, where the name was taken.
  const [renamed, setRenamed] = useState<{ from: string; to: string } | null>(null);
  const { busy, error, run } = useRun();
  const name = (of: string) => of.slice(0, of.lastIndexOf("@"));
  if (renamed) {
    return (
      <Dialog title="Your account has a new name" onClose={onClose}>
        <p>
          The name {name(renamed.from)} is taken on your server now, so your address is <strong>{renamed.to}</strong>.
          Sign in with the name {name(renamed.to)} from now on, also on your other devices.
        </p>
        <FormEnd action="Done" onAction={onClose} />
      </Dialog>
    );
  }
  const make = () =>
    client.request<string | null>({ op: "signUpAgain", password }).then(
      (to) => (to ? setRenamed({ from: address, to }) : onClose()),
      (err: Error) => {
        if (!(err instanceof WorkerError) || err.code !== "RENAMED") throw err;
        onRenamed();
      },
    );
  return (
    <Dialog title="Make your account again" onClose={onClose}>
      <form
        className="stack"
        onSubmit={(event) => {
          event.preventDefault();
          if (password) void run(make);
        }}
      >
        <p>
          It's the same account, with the friends, servers and conversations this device has. If you use other devices,
          open the app there afterwards and sign in again with the password you choose here.
        </p>
        <NewPassword label="Choose a password" hint="again-password-hint" value={password} onChange={setPassword} names={[name(address)]} disabled={busy} autoFocus />
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Make account" busy={busy && "Making it…"} disabled={!password} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// Friends, friend requests and conversations with friends.
function Home({ home, screen }: { home: HomeScreen; screen: Screen }) {
  const [grouping, setGrouping] = useState(false);
  const [conversations, holds] = useHeldOrder(home.conversations);
  const open = home.conversation;
  useTitle(open?.name ?? "Home", unreadCount(screen));
  const [pane, setPane] = useState<Pane>(open || openedLink.text ? "main" : "list");
  const paneApp = usePaneFocus(pane);
  // A conversation opened from elsewhere (joining a call that rings) shows.
  const openKey = open?.key;
  useEffect(() => {
    if (openKey) setPane("main");
  }, [openKey]);
  usePlace({ conversation: openKey ?? null });
  useBack(useOnePane() && pane === "main", () => setPane("list"));
  const show = (conversation: string) => {
    setPane("main");
    orSay(client.request({ op: "home", conversation }));
  };
  const banners = (
    <>
      {/* Without its messages yet, its page says so itself. */}
      {open?.view?.community && !screen.storageFails && <ConnectionBanner key={open.key} connection={open.connection} />}
      {open && (open.gone || outOf(open)) && (
        <GoneBanner conversation={open.key} kind={open.kind} gone={open.gone} replaced={open.replaced} out={outOf(open)} />
      )}
      {open && !open.gone && <WentOn key={`went on ${open.key}`} where={open.key} view={open.view} />}
      {open?.blocked && <BlockedBanner key={open.key} conversation={open.key} person={{ identity: open.blocked, name: open.name }} />}
      {open?.reading && !open.gone && (
        <div className="banner" role="status">
          {open.reading} can't be reached, so this is the history{" "}
          {open.readFrom ? `${open.readFrom} keeps` : "your home server keeps"}. Nothing can be sent until{" "}
          {open.reading} is back.
        </div>
      )}
      {open && <ConversationServer key={open.key} conversation={open} waits={screen.moveWaits} over />}
    </>
  );
  return (
    <div className="app home-view" data-pane={pane} ref={paneApp}>
      <aside className="sidebar">
        <Part what="the sidebar">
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
                    <UsersIcon size={20} />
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
            <ul {...holds}>
              {conversations.map((c) => (
                <li key={c.key} className="channel-row">
                  <Row what="a conversation's row" reset={c}>
                    <button
                      className={`channel${open?.key === c.key ? " active" : ""}${c.unread && !c.muted ? " unread" : ""}${c.muted ? " quiet" : ""}`}
                      aria-current={open?.key === c.key ? "page" : undefined}
                      onClick={() => show(c.key)}
                      {...placeRow({ kind: c.kind, where: c.key, name: c.name })}
                    >
                      <Avatar name={c.name} of={addressOf(home, c)} size="small" mark={c.other && stateOf(c.other)} />
                      {/* Named by its content, not an aria-label, so the name
                          is the one shown plus its state, without the avatar's
                          letter. */}
                      <span className="channel-name" aria-hidden="true">
                        {c.name}
                      </span>
                      {c.other?.status?.ownText && c.other.status.emoji && (
                        <span className="row-emoji" aria-hidden="true" title={c.other.status.text || undefined}>
                          {c.other.status.emoji}
                        </span>
                      )}
                      {c.replaced && (
                        <span className="fine" aria-hidden="true">
                          replaced
                        </span>
                      )}
                      <span className="visually-hidden">
                        {`${c.name}${c.other ? `, ${STATE_NAMES[stateOf(c.other)]}` : ""}${c.replaced ? ", replaced" : ""}${c.call && !c.call.mine ? ", call in progress" : ""}${c.unread ? `, ${plural(c.count, "unread message")}` : ""}${c.muted ? ", muted" : ""}`}
                      </span>
                      {c.call && (
                        <span className="in-call" aria-hidden="true" title="Call in progress">
                          <SpeakerIcon size={16} />
                        </span>
                      )}
                      {c.unread && <Count n={c.count} />}
                      {c.muted && <MutedMark />}
                    </button>
                  </Row>
                </li>
              ))}
            </ul>
          </nav>
          <ErrorBoundary what="the setup card" fallback={() => null}>
            <SetupCard screen={screen} />
          </ErrorBoundary>
          <Part what="the call's bar">
            <CallBar />
          </Part>
          <Foot name={home.displayName} address={home.address} />
        </Part>
      </aside>
      <main className="conversation">
        <Part what="the call">
          <CallSide where={open?.key ?? null} />
        </Part>
        <Part what="a conversation" reset={open?.key} beside={<BackButton label="Conversations" onClick={() => setPane("list")} />}>
          {open ? (
            <ConversationPane
              conversation={open}
              call={home.conversations.find((c) => c.key === open.key)?.call ?? null}
              unread={home.conversations.find((c) => c.key === open.key)?.count ?? 0}
              onBack={() => setPane("list")}
              contacts={screen.contacts}
              friends={home.friends}
              banners={banners}
              moveWaits={screen.moveWaits}
            />
          ) : (
            <Friends home={home} banners={banners} onBack={() => setPane("list")} contacts={screen.contacts} />
          )}
        </Part>
      </main>
      {grouping && <StartGroup home={home} onClose={() => setGrouping(false)} />}
    </div>
  );
}

function Friends({
  home,
  banners,
  onBack,
  contacts,
}: {
  home: HomeScreen;
  banners: React.ReactNode;
  onBack: () => void;
  contacts: Contacts;
}) {
  const [verifying, setVerifying] = useState<{ identity: string; name: string } | null>(null);
  const [helping, setHelping] = useState<Friend | null>(null);
  const [address, setAddress] = useState(openedLink.text ?? "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const { befriend, asking } = useBefriend();
  // The request being accepted goes as its friend comes, not once the server
  // has forgotten it too: what stands below would move under a press.
  const [accepting, setAccepting] = useState<number | null>(null);
  const requests = home.requests.filter((r) => r.id !== accepting || !home.friends.some((f) => f.hex === r.hex));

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
        <h1>Friends</h1>
      </header>
      {banners}
      <div className="friends-body">
        <form
          className="add-friend"
          onSubmit={(e: FormEvent) => {
            e.preventDefault();
            void run(async () => {
              if (!(await befriend({ op: "addFriend", address }))) return;
              openedLink.text = null;
              setAddress("");
            });
          }}
        >
          <label>
            Add a friend by their address or friend link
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
          <Notice kind="error">{error ?? home.notice}</Notice>
        )}
        <YourFriendLink />
        {asking}
        {requests.length > 0 && (
          <section aria-label="Friend requests">
            <h3>Friend requests</h3>
            <ul className="people">
              {requests.map((r) => (
                <li key={r.id} className="asks">
                  <Avatar name={r.name} of={r.address} />
                  <span className="who">
                    <strong>{r.name}</strong>
                    <small className="muted">{r.address}</small>
                  </span>
                  <span className="row">
                    <BlockButton person={{ identity: r.hex, name: r.name, address: r.address }} />
                    <button
                      disabled={busy}
                      onClick={() => void run(() => client.request({ op: "answerRequest", id: r.id, identity: r.hex, accept: false }))}
                    >
                      Decline
                    </button>
                    <button
                      disabled={busy}
                      onClick={() => {
                        setAccepting(r.id);
                        void run(() => befriend({ op: "answerRequest", id: r.id, identity: r.hex, accept: true })).then(() => setAccepting(null));
                      }}
                    >
                      Accept
                    </button>
                  </span>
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
                  <Avatar name={a.name} of={a.address} />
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
                  <Avatar name={f.name} of={f.address} mark={presenceOf(home, f)} />
                  <FriendName
                    friend={{ ...f, status: tabOf(home, f)?.other?.status }}
                    waiting={f.conversation ? undefined : f.waiting ? "Waiting to deliver" : "Setting up messages…"}
                  >
                    <VerifiedBadge identity={f.hex} contacts={contacts} />
                  </FriendName>
                  {f.conversation && (
                    <button onClick={() => orSay(client.request({ op: "home", conversation: f.conversation! }))}>
                      Message
                    </button>
                  )}
                  <button
                    className="icon-button small"
                    aria-label={`Verify ${f.name}`}
                    title="Verify"
                    onClick={() => setVerifying({ identity: f.hex, name: f.name })}
                  >
                    <ShieldCheckIcon size={16} />
                  </button>
                  <button
                    className="icon-button small"
                    aria-label={`Help ${f.name} get back in`}
                    title="Help them get back in"
                    onClick={() => setHelping(f)}
                  >
                    <LockIcon size={16} />
                  </button>
                  <BlockButton person={{ identity: f.hex, name: f.name, address: f.address }} />
                  <button
                    className="icon-button small"
                    aria-label={`Remove ${f.name} from friends`}
                    title="Remove friend"
                    onClick={async () => {
                      const yes = await ask({
                        title: `Remove ${f.name} from your friends?`,
                        about: "To be friends again, one of you sends a new request.",
                        act: "Remove",
                      });
                      if (yes) void run(() => client.request({ op: "removeFriend", identity: f.identity }));
                    }}
                  >
                    <TrashIcon size={16} />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>
        {helping && <HelpThem friend={helping} home={home} onClose={() => setHelping(null)} />}
        {verifying && (
          <VerifyDialog
            client={client}
            identity={verifying.identity}
            name={verifying.name}
            contacts={contacts}
            onClose={() => setVerifying(null)}
          />
        )}
      </div>
    </div>
  );
}
