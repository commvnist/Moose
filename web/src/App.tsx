import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type FormEvent,
} from "react";
import { flushSync } from "react-dom";
import { KeyTaken, ListsFrom, NewSignIns, NoPassword, PasskeysChanged, PasswordChanged, PasswordWaiting, useLockLeft } from "./AccountNotices";
import { appServers } from "./appServers";
import { BlockButton, BlockSetting, BlockedBanner, useBlocked } from "./Blocking";
import { CallBar } from "./calls/CallBar";
import { CallSide } from "./calls/CallStage";
import { CallBack, CallButton, placeOf, VoiceChannel } from "./calls/CallStart";
import { calls, useCallSounds, useInCall } from "./calls/live";
import { Ringing } from "./calls/Ringing";
import { useMuteKey, useTalkKey } from "./callHotkeys";
import { seedSteps, useOnePane, usePlace } from "./steps";
import { CommunityNotices, letBe, stillThereOf } from "./TakenOver";
import { WentOn } from "./WentOn";
import { slowmodeText } from "./slowmode";
import { stepAtStart, useBack } from "./ui/back";
import { headingIn } from "./ui/focus";
import { goToMessage, Keyboard, lastChannel, useChannelKeys, useWantedChannel } from "./Keyboard";
import { Leaving, onceLeft, useLeaving, useOnceLeft, useStays } from "./Leaving";
import { useTitle } from "./title";
import { APP } from "./shared/name";
import { checkedAs, doubtOf, isDoubted, isLoading, isUnread, lacksNames } from "./shared/names";
import { GroupNameUnread, NamedAnew, NameHere, NamesUnread } from "./NamesAnew";
import { CallAround, OpenedNotice, type Around } from "./Opened";
import { awayLately, OwnerAwayNotice } from "./OwnerAway";
import { passwordProblem } from "./password";
import { NewPassword } from "./NewPassword";
import { watchUse } from "./activity";
import { showUnreadOnIcon, unreadCount } from "./appBadge";
import { cameAnew, WorkerError } from "./client";
import { PRESSED, STAYS } from "./shared/storageNames";
import { client, profiles } from "./session";
import { takeBack } from "./Deleting";
import { ErrorBoundary, Part, Row, type Retry } from "./ErrorBoundary";
import { Avatar } from "./ui/Avatar";
import { ask, withdraw } from "./ui/ask";
import { Centered, Logo } from "./ui/Card";
import { CopyButton, useCopy } from "./ui/Copy";
import { Dialog, DialogPart } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { useHeldOrder } from "./ui/heldOrder";
import { useToday } from "./ui/today";
import { useSeen } from "./ui/useSeen";
import { useListsHere } from "./ui/listsHere";
import { MoveTo, useMove } from "./ui/MoveTo";
import { Notice, Told, orSay, quietly, say, wordsOf } from "./ui/Notice";
import { NeedsOwner } from "./NeedsOwner";
import { NoticeBar, NoticeDialogs, NoticeWhileWriting } from "./NoticeBar";
import { useNoPasskeys } from "./noPasskeys";
import { RecoveryNotices } from "./RecoveryNotices";
import { AskFriends, HelperNotices, HelpSetting, HelpThem } from "./HelpFromFriends";
import { StrictLock, useStrict } from "./Stricter";
import { useNotice } from "./notices";
import {
  Cancelled,
  NoPrf,
  lockPasskeyPrf,
  makePasskey,
  passkeysLikely,
  usePasskey,
} from "./passkey";
import { EditsWithout, MachineNotices, useChangeLost } from "./MachineNotices";
import {
  CategorySettings,
  ChannelSettings,
  CommunitySettings,
  CreateCategory,
  CreateChannel,
  MemberCard,
  RoleTag,
  takeOver,
} from "./Manage";
import { act, can, type Community } from "./community";
import { Setting } from "./ui/Setting";
import {
  ChevronLeftIcon,
  FlagIcon,
  FolderPlusIcon,
  ForumIcon,
  HashIcon,
  EllipsisIcon,
  HomeIcon,
  LockIcon,
  PinIcon,
  PlusIcon,
  SearchIcon,
  SettingsIcon,
  ShieldCheckIcon,
  SpeakerIcon,
  ThreadIcon,
  TrashIcon,
  UsersIcon,
} from "./icons/index";
import { play } from "./sounds";
import { ProfileDetails, useProfile } from "./profiles";
import { Foot, isDndNow, ownState, PeerStatus, RailFoot, StatusLine, StatusWords, useLine, useOwnStatus, useStateOf } from "./Status";
import { stateOf, STATE_NAMES, type MemberStatus } from "./shared/status";
import { channelPlace } from "./shared/levels";
import { MutedMark, PlaceBell, PlaceMenu, isQuiet, placeRow, type Target } from "./PlaceMenu";
import { FriendSetting } from "./Befriend";
import { useRestartable } from "./restart";
import { RepairMessages } from "./RepairMessages";
import { OwnSettings } from "./Settings";
import { ChangeKeys } from "./changeKeys";
import { CopyToo, useDamagedCopy } from "./deviceLock";
import { LinkDevice } from "./devices";
import { LOCK_CHANGED, openSettings, useRun } from "./settingsState";
import { dayOf } from "./shared/dates";
import { InviteDialog } from "./Invites";
import { LastSight, SetupCard } from "./Setup";
import { keyHere } from "./recovery";
import { useWayIn } from "./WayIn";
import { ForgotPassword, ListsMissing, SignInRecovery } from "./SignIn";
import { RemoveDialog, deleting, listed } from "./Moderate";
import { ConversationTimer, DISAPPEARED, TimerDialog, TimerLine } from "./Disappearing";
import { ReportDialog, ReportsDialog } from "./Reports";
import { WaitingDialog, waitingIn } from "./Waiting";
import { FriendLinkHere, KeyDoubtNotices, YourFriendLink, openedLink, useBefriend } from "./KeyDoubts";
import { KeyChangeNotice, VerifiedBadge, VerifyDialog } from "./Verify";
import { P } from "./shared/permissions";
import type { MoveTry } from "./shared/moveTries";
import { numberOf, type Shown } from "./shared/rich";
import { byId } from "./shared/sorted";
import { library, named } from "./emoji";
import { ANSWERS_ANOTHER, answered, backTo, draftKey, keepDraft, keptDraft, store as storeDrafts } from "./drafts";
import { Composer, type ComposerHandle, type Written } from "./log/Composer";
import { deliver, forget, ownOf, useOwn, useOwnFiles, type Adding, type Own } from "./log/own";
import { failureOf, type RowActions } from "./log/MessageRow";
import { Posts } from "./log/Posts";
import { LoneMessage, Messages, ownWords, webhookName, type Common, type Entry, type Fetching, type MessagesHandle, type ThreadNotes } from "./log/Messages";
import type { FileRef } from "./log/opened";
import { Listing } from "./log/listing";
import { pendingShown, rowKey } from "./log/rows";
import { Viewer } from "./log/Viewer";
import { MentionOptions } from "./log/writing";
import { AddFirst, PasteLink } from "./HomeScreen";
import { askToKeep, forgetHadAccount, forgetsUnvisited, hadAccount, noteAccount, noteDamaged, notingFirst, wasDamaged } from "./keep";
import { arrivedWith, forgetDoor, openedAt } from "./arrive";
import { Grouped, useNamed } from "./memberGroups";
import { stirred } from "./quiet";
import { AT_FIRST, Run, useTogether } from "./ui/LongList";
import { INVITE_AGAIN_MS, isRefusedInvite, isToWait } from "./shared/refusal";
import { behindDoor, domainOf, invitedTo, isServer, joinLink, originOf, parseFriendLink, parseHost, parseInvite, parseServer, parseServerLink, serverName, typedUrl } from "./shared/links";
import { JoinInApp, OfferApp, doorTo } from "./InApp";
import { SearchDialog } from "./SearchDialog";
import { mentionOptions } from "./mentions";
import { KEEPER, KEYRING_AWAY, likelyStore, upper } from "./shared/keyStore";
import { damagedCopy, deleteCopy, openAnyway, useKeyStoreSlow } from "./system";
import { forgetOldNames, useTypedName } from "./typedName";
import { NoFinger } from "./fingerError";
import { platform } from "./platform";
import { NotificationOffer, clearBrowser, noPushes, useNotifications, useOpenedFor } from "./notify";
import { conversationChannel, GROUP_SIZE, MAX_PINS } from "./shared/protocol";
import { holesIn, NEWEST } from "./shared/ranges";
import { pinned, refOf, repliesSaid } from "./shared/threads";
import { nameExactly, nameInList, NameInList, nameOf } from "./unnamed";
import type {
  Admission,
  Badge,
  Channel,
  ChatMessage,
  Contacts,
  ConversationCall,
  ConversationTab,
  CustomEmoji,
  Draft,
  Friend,
  HomeScreen,
  InitReply,
  Opened,
  OpenedByAccount,
  KeyChange,
  LinkPreview,
  LockState,
  Former,
  Member,
  PendingMessage,
  Role,
  Screen,
  ServerTab,
  TakenBack,
  ThreadRef,
  Verification,
  Webhook,
  View,
} from "./shared/protocol";

const { inApp, inPhoneApp } = platform;
const finger = platform.finger;

showUnreadOnIcon(client);
watchUse(client, () => calls.snapshot().call !== null);

const INPUTS = ["pointerdown", "keydown", "wheel", "touchstart"];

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

type Route =
  | { page: "claim"; token: string }
  | { page: "invite"; code: string }
  | { page: "join"; host: string; code: string }
  | { page: "link"; link: string }
  | { page: "move" }
  /// A friend link of somebody at home here.
  | { page: "friend"; link: string; address: string }
  | { page: "home" };

function route(): Route {
  const { pathname, hash, searchParams, href } = openedAt;
  const fragment = hash.slice(1);
  if (pathname === "/claim" && fragment) return { page: "claim", token: fragment };
  if (pathname === "/invite" && fragment) return { page: "invite", code: fragment };
  const host = parseHost(searchParams.get("server") ?? "");
  if (pathname === "/join" && fragment && host) return { page: "join", host, code: fragment };
  if (pathname === "/link" && fragment) return { page: "link", link: href };
  if (pathname === "/move") return { page: "move" };
  const friend = pathname === "/friend" ? parseFriendLink(href) : null;
  if (friend) {
    const link = arrivedWith ? behindDoor(href, arrivedWith) : href;
    openedLink.text = link;
    return { page: "friend", link, address: `${friend.name}@${serverName(friend.host)}` };
  }
  return { page: "home" };
}

/// Leaves a link's secret out of the address bar and history once it has
/// done its job.
function forgetLink() {
  history.replaceState(history.state, "", "/");
}

/// A page shown while nobody is signed in here: in the apps with the way back
/// to their first page, as a server typed or opened by mistake has no other.
/// `saysLeaving`: the page itself says what isn't deleted yet.
function SignedOut({ children, saysLeaving }: { children: React.ReactNode; saysLeaving?: boolean }) {
  return (
    <Centered>
      {children}
      {!saysLeaving && <Leaving />}
      {appServers && (
        <button type="button" className="link" onClick={() => appServers!.show("")}>
          Use another server
        </button>
      )}
    </Centered>
  );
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

/// Whether this page was loaded as the person pressed "Reload" on one that
/// said something was wrong: then the same again is no answer.
const triedAgain = (() => {
  try {
    const was = sessionStorage.getItem(PRESSED) !== null;
    sessionStorage.removeItem(PRESSED);
    return was;
  } catch {
    return false;
  }
})();
function noteReload() {
  try {
    sessionStorage.setItem(PRESSED, "1");
  } catch {
    // It only says less.
  }
}

/// Whether the person said just before this start that they didn't sign out.
function saidStays(): boolean {
  try {
    const said = sessionStorage.getItem(STAYS) !== null;
    sessionStorage.removeItem(STAYS);
    return said;
  } catch {
    return false;
  }
}
function sayStays() {
  try {
    sessionStorage.setItem(STAYS, "1");
  } catch {
    // The next start asks again.
  }
}

/// In place of the first page, where the account stored here can't be read:
/// `why`, and what helps. Nothing is deleted but at the person's word.
function Unread({ why, onErased }: { why: string; onErased: (r: Opened) => void }) {
  const [asked, setAsked] = useState(false);
  const { busy: runs, error, run } = useRun();
  const [waits, waitForIt] = useOnceLeft(() => location.reload());
  const busy = runs || waits;
  const asks = useInView(asked);
  const erase = async () => {
    // Whatever ends this, the next start says what became of it, and where the
    // app's copy is.
    noteAccount();
    noteDamaged();
    const opened = await client.request<Opened>({ op: "eraseDamaged" }).catch(onceLeft(waitForIt));
    if (opened) onErased(opened);
  };
  return (
    <SignedOut>
      <Logo />
      <h1>Your account can't be opened on this device</h1>
      <p className="muted">{why}</p>
      {triedAgain && (
        <p className="error" role="alert">
          It still can't be read.
        </p>
      )}
      <button
        type="button"
        className="primary"
        disabled={busy}
        onClick={() => {
          noteReload();
          location.reload();
        }}
      >
        Try again
      </button>
      {asked ? (
        <>
          <p className="muted" ref={asks} tabIndex={-1}>
            Delete what {APP} stored here, and sign in again? Your account, communities and friends come back once you sign in with your password,
            passkey or recovery key. Messages that are only on this device don't.
          </p>
          <button type="button" className="danger" disabled={busy} onClick={() => void run(erase)}>
            {busy ? "Deleting…" : "Delete it and sign in again"}
          </button>
          <button type="button" className="link" disabled={busy} onClick={() => setAsked(false)}>
            Keep it
          </button>
        </>
      ) : (
        <button type="button" className="link" onClick={() => setAsked(true)}>
          Sign in again instead…
        </button>
      )}
      {error && <Notice kind="error">{error}</Notice>}
    </SignedOut>
  );
}

/// For a question that comes below what fits on a small screen: once `asked`,
/// it has the focus, and is in view with its buttons.
function useInView(asked: boolean) {
  const asks = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (!asked) return;
    asks.current?.focus({ preventScroll: true });
    [...(asks.current?.parentElement?.children ?? [])].findLast((e) => !e.matches(".visually-hidden"))?.scrollIntoView({ block: "nearest" });
  }, [asked]);
  return asks;
}

/// Where the disk is full: an older copy the app made after a damage takes room
/// that they can have back.
function CopyInTheWay() {
  const [step, setStep] = useState<"asked" | "busy" | "done" | "failed" | null>(null);
  const [made, setMade] = useState<number | null>(null);
  useEffect(() => void damagedCopy().then((copy) => setMade(copy !== "unknown" ? (copy?.made ?? null) : null)), []);
  const asks = useInView(step === "asked");
  if (made === null) return null;
  if (step === "done") return <p role="status">The copy is deleted. Reload to try again.</p>;
  return (
    <>
      <p className="muted">
        {APP} keeps a copy here of what was stored on this device before, made after a damage or a full disk on {dayOf(made / 1000)}. Deleting it
        frees some space.
      </p>
      {step === null && (
        <button type="button" className="link" onClick={() => setStep("asked")}>
          Delete that copy
        </button>
      )}
      {(step === "asked" || step === "busy") && (
        <>
          <p className="muted" ref={asks} tabIndex={-1}>
            Delete the copy? Messages that were only on this device may be in it. Nobody can bring them back then.
          </p>
          <button
            type="button"
            className="danger"
            disabled={step === "busy"}
            onClick={() => {
              setStep("busy");
              void deleteCopy().then((gone) => setStep(gone ? "done" : "failed"));
            }}
          >
            Delete the copy
          </button>
          <button type="button" className="link" disabled={step === "busy"} onClick={() => setStep(null)}>
            Keep it
          </button>
        </>
      )}
      {step === "failed" && (
        <p className="error" role="alert">
          The copy couldn't be deleted yet. {APP} tries again each time it starts.
        </p>
      )}
    </>
  );
}

/// For who was shut out while a copy of damaged storage couldn't be deleted.
function CopyLeft() {
  return (
    <p className="muted">
      A copy {APP} made of what was stored here may still be on this device. To be sure, quit {APP} and delete the folder “Mended” where it keeps its data.
    </p>
  );
}

/// In place of the first page, where this device had an account and what the
/// app stored is gone: what happened, and the ways back in. `copy`: where the
/// app kept it a second time, as it was damaged. `erased`: the person had it
/// deleted just now.
function Lost({ copy, erased, onDone, onWithout }: { copy?: Opened["copy"]; erased: boolean; onDone: () => void; onWithout: () => void }) {
  const [deleting, setDeleting] = useState<"asked" | "busy" | "done" | "failed" | null>(null);
  const asks = useInView(deleting === "asked");
  const [damaged] = useState(wasDamaged);
  if (copy) {
    return (
      <SignedOut>
        <Logo />
        <h1>What {APP} stored on this device was damaged</h1>
        <p className="muted">
          You weren't signed out: what was stored here couldn't be opened any more. Sign in, or use your recovery key, to use your account here
          again.{" "}
          {deleting === "done"
            ? "The copy of it is deleted."
            : `Messages that were only on this device may still be in the copy ${APP} kept in ${copy.at}. ${APP} can't open that copy, but somebody with the skill may. ${
                copy.until ? `It is deleted after ${dayOf(copy.until / 1000)}` : "It is deleted once an account has been open here for 30 days"
              }, and sooner if you sign out here or your account's keys are changed.`}
        </p>
        <SignIn onDone={onDone} />
        <button type="button" className="link" onClick={onWithout}>
          Go on without that account
        </button>
        {deleting === null && (
          <button type="button" className="link" onClick={() => setDeleting("asked")}>
            Delete that copy
          </button>
        )}
        {(deleting === "asked" || deleting === "busy") && (
          <>
            <p className="muted" ref={asks} tabIndex={-1}>
              Delete the copy? Messages that were only on this device then can't be brought back by anybody. Without it, nobody who uses this
              computer can get at them either.
            </p>
            <button
              type="button"
              className="danger"
              disabled={deleting === "busy"}
              onClick={() => {
                setDeleting("busy");
                void deleteCopy().then((gone) => setDeleting(gone ? "done" : "failed"));
              }}
            >
              Delete the copy
            </button>
            <button type="button" className="link" disabled={deleting === "busy"} onClick={() => setDeleting(null)}>
              Keep it
            </button>
          </>
        )}
        {deleting === "failed" && (
          <p className="error" role="alert">
            The copy couldn't be deleted yet. {APP} tries again each time it starts.
          </p>
        )}
      </SignedOut>
    );
  }
  return (
    <SignedOut>
      <Logo />
      <h1>
        What {APP} stored on this device {erased ? "is deleted" : damaged ? "was damaged" : "was deleted"}
      </h1>
      {erased ? (
        <p className="muted">Sign in, or use your recovery key, to use your account here again.</p>
      ) : damaged ? (
        <p className="muted">
          You weren't signed out. The damage couldn't be mended, and your account is gone from this device. Sign in to use it here again. Messages
          that were only on this device can't be brought back.
        </p>
      ) : (
        <p className="muted">
          You weren't signed out. {inApp ? "The system" : "Your browser"} may have deleted it, as it{" "}
          {forgetsUnvisited ? "does after 7 days without a visit, or when the disk is nearly full" : "can when the disk is nearly full"}
          , or a program that cleans up. Sign in to use your account here again. Messages that were only on this device can't be brought back.
        </p>
      )}
      <SignIn onDone={onDone} />
      <button type="button" className="link" onClick={onWithout}>
        Go on without that account
      </button>
    </SignedOut>
  );
}

/// What this device keeps of tries to move an account here that got no clear
/// answer (moveTries.ts), the last one first, or null until that is read, and
/// what reads it again. Not `wanted`: none.
/// `has`: the server just said that the account is here, asked for that name.
function useMoveTries(wanted: boolean): [MoveTry[] | null, (has?: string) => Promise<MoveTry[]>] {
  const [tries, setTries] = useState<MoveTry[] | null>(null);
  async function look(has?: string) {
    const now = wanted ? ((await client.request<MoveTry[] | null>({ op: "moveTries", has }).catch(() => null)) ?? []) : [];
    setTries(now);
    return now;
  }
  useEffect(() => void look(), [wanted]);
  return [tries, look];
}

/// Whether the server said that the account is here, and all this device knows.
const isUnknown = (tries: MoveTry[]) => tries.every((t) => t.by === "unknown");

/// How to get in to the account that one of `tries` may have made here. A
/// server that has the account refuses to start on another one. So the last
/// try is the likeliest, and an earlier one made it only if its request was
/// still on its way as the next one started.
function signInAs(tries: MoveTry[]): string {
  // It may be from an earlier move or an earlier home, with a name of its own.
  if (isUnknown(tries)) {
    const { name } = tries[0];
    return `sign in at ${location.hostname}. If you had an account here before, use the name and password it had. If you tried this move before, its name is ${name}, or ${name} with a number after it.`;
  }
  const ways = new Map<string, MoveTry[]>();
  for (const t of tries.filter((t) => t.by !== "unknown")) ways.set(`${t.by} ${t.name}`, [...(ways.get(`${t.by} ${t.name}`) ?? []), t]);
  const [last, ...earlier] = [...ways.values()].map((same) => {
    const by = same[0].by === "passkey" ? "the passkey you made" : same.length > 1 ? "one of the passwords you chose" : "the password you chose";
    return `as ${same[0].name}, with ${by} when no answer came`;
  });
  return `sign in at ${location.hostname} ${last}.${earlier.length > 0 ? ` If that isn't accepted, sign in ${earlier.join(", or ")}.` : ""}`;
}

const SAY_MOVED = "If you're asked whether you moved your account, say that you did.";

const wasReloaded = () => (performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined)?.type === "reload";

/// Signs this browser in to an account whose home is this server, by
/// passkey or by name and password. From an invite page, `inviteCode`
/// joins that invite's community once signed in. `second` when the screen
/// has another main button.
/// `own` is the name of the account this device kept, to sign in to again;
/// empty where the account has another name now, which is asked for.
function SignIn({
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
    if (!name.trim() || !secret) return;
    setError(null);
    setBusy("Signing in…");
    try {
      await client.request({ op: "signInPassword", name: name.trim(), password: secret, inviteCode });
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
      {error && (
        <Notice kind="error">{error}</Notice>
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
function PasskeyFor({ link, onBack }: { link: string; onBack: () => void }) {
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

type LockedInfo = Extract<InitReply, { locked: unknown }>["locked"];

/// From this many wrong tries counted at the home, an unlock offers to
/// set the lock again; at `MAX_TRIES` the home deletes the share.
const WARN_TRIES = 5;
const MAX_TRIES = 10;

/// Erases a device that can't be opened, once its home is seen to have the
/// account: this may be the only device that holds it, after the home was put
/// back to a backup from before it was made.
function EraseDevice({ why, title, onBack }: { why: string; title: string; onBack?: () => void }) {
  const [name, setName] = useState("");
  // The home's account of that name, null for none; undefined: not asked yet.
  const [has, setHas] = useState<string | null | undefined>(undefined);
  /// The home couldn't be asked, as where it is gone for good.
  const [unasked, setUnasked] = useState(false);
  /// They want it gone though the home doesn't have it, or can't say.
  const [forGood, setForGood] = useState(false);
  const asks = useInView(forGood);
  // Where they keep it, the focus goes back to what asked.
  const asked = useRef<HTMLButtonElement>(null);
  const [kept, setKept] = useState(false);
  useEffect(() => {
    if (kept && !forGood) asked.current?.focus();
  }, [kept, forGood]);
  const { busy: runs, error, run } = useRun();
  const gone = () => clearBrowser().then(() => location.reload());
  const [waits, waitForIt] = useOnceLeft(gone);
  const busy = runs || waits;
  const erase = () => notingFirst(() => client.request({ op: "eraseDevice" })).then(gone, onceLeft(waitForIt));
  const back = onBack && (
    <button type="button" onClick={onBack} disabled={busy}>
      Back
    </button>
  );
  const allTheSame = (what: string) =>
    forGood ? (
      <>
        <p className="muted" ref={asks} tabIndex={-1}>
          {what} If no other device has it, it is gone for good: your name, friends, communities and messages can't be brought back by anyone.
        </p>
        <button type="button" className="danger" disabled={busy} onClick={() => void run(erase)}>
          {busy ? "Erasing…" : "Erase it for good"}
        </button>
        <button type="button" className="link" disabled={busy} onClick={() => (setKept(true), setForGood(false))}>
          Keep it
        </button>
      </>
    ) : (
      <button type="button" className="link" ref={asked} disabled={busy} onClick={() => setForGood(true)}>
        Erase it all the same…
      </button>
    );
  return (
    <SignedOut>
      <Logo />
      <h1>{title}</h1>
      <p className="muted">{why}</p>
      {has === undefined ? (
        <form
          className="stack sign-in"
          onSubmit={(e) => {
            e.preventDefault();
            if (!name.trim()) return;
            setForGood(false);
            void run(() =>
              client.request<string | null>({ op: "hasAccount", name }).then(
                (is) => (setUnasked(false), setHas(is)),
                (error: unknown) => {
                  setUnasked(true);
                  throw error;
                },
              ),
            );
          }}
        >
          <p className="muted">
            Don't clear this browser's data yet: your account may be only on this device. First see whether your server
            has it.
          </p>
          <label>
            <span>Your name here</span>
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoComplete="username"
              autoCapitalize="none"
              spellCheck={false}
              disabled={busy}
            />
          </label>
          <div className="row">
            {back}
            <button type="submit" className="primary" disabled={busy || !name.trim()}>
              {busy ? "Looking…" : "Look for my account"}
            </button>
          </div>
          {unasked &&
            allTheSame(
              "Whether your server has your account couldn't be checked. If that server is gone, or you are sure that you don't need this account any more, you can erase it.",
            )}
        </form>
      ) : has ? (
        <>
          <p className="muted">
            Your server has an account named {has}. Before you erase anything, sign in to it in another browser
            or on another device, to be sure it's yours. Then erasing this one loses only messages kept nowhere else and
            a recovery key you haven't saved.
          </p>
          <div className="row">
            {back}
            <button
              type="button"
              className="danger"
              disabled={busy}
              onClick={() => void run(erase)}
            >
              {busy ? "Erasing…" : "Erase and sign in again"}
            </button>
          </div>
        </>
      ) : (
        <>
          <Notice kind="error">
            Your server has no account named {name.trim()}. Don't clear this browser's data: it may hold the only copy of
            your account.
          </Notice>
          <p className="muted">
            If your server was just put back to a backup, ask its owner to take that back. Then this device can be opened
            as before.
          </p>
          <div className="row">
            {back}
            <button type="button" disabled={busy} onClick={() => (setForGood(false), setHas(undefined))}>
              Try another name
            </button>
          </div>
          {allTheSame("If your server was set up anew, or you are sure that you don't need this account any more, you can erase it.")}
        </>
      )}
      {error && <Notice kind="error">{error}</Notice>}
    </SignedOut>
  );
}

/// The account form of the unlock screen: the account's password opens this
/// device too, by what its vault keeps for it.
function OpenByAccount(props: { main: boolean; onOpen: (opened: OpenedByAccount) => void; onGone: (why: string) => void }) {
  const { main, onOpen, onGone } = props;
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const { busy, error, run } = useRun();
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        void run(() =>
          client.request<OpenedByAccount>({ op: "unlockByAccount", name: name.trim(), password }).then(onOpen, (err: unknown) => {
            if (err instanceof WorkerError && err.code === "GONE") onGone(err.message);
            else throw err;
          }),
        );
      }}
    >
      <label>
        <span>Your name here</span>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={`you@${location.hostname}`}
          autoComplete="username"
          autoCapitalize="none"
          spellCheck={false}
          autoFocus={!main}
          disabled={busy}
        />
      </label>
      <label>
        <span>Account password</span>
        <input
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          autoComplete="current-password"
          disabled={busy}
        />
      </label>
      {error && <Notice kind="error">{error}</Notice>}
      <button className="primary" type="submit" disabled={busy || !name.trim() || !password}>
        {busy ? "Opening…" : "Open"}
      </button>
    </form>
  );
}

/// After the account's password opened a device that asks for a PIN or a
/// password of its own each time: a new one, as that one was forgotten or
/// can't be used any more.
function NewPin({ tries, total, onDone }: { tries: number; total: number; onDone: () => void }) {
  const [pin, setPin] = useState("");
  const [again, setAgain] = useState("");
  const damaged = useDamagedCopy();
  const [goes, setGoes] = useState(false);
  const { busy, error, run } = useRun();
  return (
    <Centered>
      <Logo />
      <h1>Set a new PIN or password?</h1>
      <p className="muted">
        This device asks for one each time the app opens. A PIN needs at least 6 digits, a password at least 12
        characters. It isn't your account password, and your server never sees it.
      </p>
      {(tries > 0 || total >= WARN_TRIES) && <Notice kind="error">{wrongTries(tries, total, "set a new one")}</Notice>}
      <form
        className="stack sign-in"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => {
            if (pin !== again) throw new Error("The two don't match.");
            await client.request({ op: "systemSet", current: { byAccount: true }, pin: { pin }, asks: true });
            if (goes) await damaged.remove();
            onDone();
          });
        }}
      >
        <label>
          <span>New PIN or password</span>
          <input type="password" value={pin} onChange={(e) => setPin(e.target.value)} autoComplete="new-password" autoFocus disabled={busy} />
        </label>
        <label>
          <span>Again</span>
          <input type="password" value={again} onChange={(e) => setAgain(e.target.value)} autoComplete="new-password" disabled={busy} />
        </label>
        {damaged.copy && <CopyToo copy={damaged.copy} goes={goes} busy={busy} onGoes={setGoes} />}
        {error && <Notice kind="error">{error}</Notice>}
        <div className="row">
          <button type="button" disabled={busy} onClick={() => void run(() => client.request({ op: "unlockedAsIs" }).then(onDone))}>
            Not now
          </button>
          <button type="submit" className="primary" disabled={busy || !pin || !again}>
            {busy ? "Saving…" : "Set"}
          </button>
        </div>
      </form>
    </Centered>
  );
}

/// Of `tries` wrong tries since the last opening and `total` in all, as the
/// home counted them: what they may mean, and that to `reset` starts the
/// count again.
function wrongTries(tries: number, total: number, reset: string): string {
  const since =
    tries > 0
      ? `${tries} wrong ${tries === 1 ? "try was" : "tries were"} made on this device's lock since it was last opened. If they weren't yours, someone may have a copy of this device: remove it from your account on another device. `
      : "";
  const near =
    total >= WARN_TRIES
      ? `Your home server has counted ${total} wrong tries in all; at ${MAX_TRIES}, this device's data can't be opened. If they were yours, ${reset} to start the count again.`
      : "";
  return since + near;
}

/// Shown while the start puts back the messages of a repair that was cut
/// short, which takes minutes for many on a slow device.
function PuttingBack() {
  const { subscribe, part } = client.whilePuttingBack;
  const done = useSyncExternalStore(subscribe, part);
  if (done === null) return null;
  if (done === "checking") return <p className="muted">{APP} checks what is stored on this device before it opens it. That can take a while.</p>;
  return <p className="muted">Putting your messages back after the repair: {Math.floor(done * 100)}%. Keep the app open.</p>;
}

/// Shown while the system's key store takes its time. The ways that don't
/// need it are a press away, and it is waited for all the same.
function KeyStoreSlow() {
  const kind = likelyStore();
  return (
    <>
      <p className="muted" role="status">
        Waiting for {kind ? KEEPER[kind] : "this device's key storage"}. If you're asked for a password, enter it there.
      </p>
      <button type="button" className="link" onClick={() => orSay(client.request({ op: "unlockOther" }))}>
        Open another way
      </button>
    </>
  );
}

/// What the person is told where the system's key store gave nothing.
function storeFailure({ kind: told, error }: NonNullable<LockedInfo["store"]>): { title: string; about: string } {
  const kind = told ?? likelyStore();
  const keeper = upper(kind ? KEEPER[kind] : "this device's key storage");
  if (error === "lost") {
    const why =
      kind === "windows"
        ? "This happens after a Windows password reset, or when the app's files were moved from another computer."
        : kind === "android"
          ? "This happens when the phone's own key storage was reset or failed."
          : "This happens when the keyring was reset, or the app's files were moved from another computer. If you switched to another desktop, such as from GNOME to KDE, switching back may open it.";
    return { title: `${keeper} can't open this device's data`, about: `${why} Your messages are still here.` };
  }
  if (error === "none" && kind === "keyring") {
    return {
      title: "Your keyring isn't available",
      about: `${KEYRING_AWAY} Your messages are still here.`,
    };
  }
  const about = error === "none" ? "Quit the app and open it again." : "It may the next time you try.";
  return { title: `${keeper} didn't open this device's data`, about: `${about} Your messages are still here.` };
}

/// The screen a locked device opens on: its PIN or password opens it, or its
/// account's password where that can; what is left is erasing it.
function Unlock({
  locked: before,
  onOpen,
  onUnread,
}: {
  locked: LockedInfo;
  onOpen: (account: boolean) => void;
  /// It is unlocked, and the account in it can't be read.
  onUnread: (error: WorkerError) => void;
}) {
  const [locked, setLocked] = useState(before);
  const [pin, setPin] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [trying, setTrying] = useState(false);
  const slow = useKeyStoreSlow();
  const [forgot, setForgot] = useState(false);
  // The home deleted this device's share: nothing here opens again.
  const [gone, setGone] = useState<string | null>(null);
  // Opened after wrong tries the home counted: said before going on,
  // with the proof that opened it to set the lock again.
  const [warned, setWarned] = useState<{
    account: boolean;
    tries: number;
    total: number;
    proof: { pin: string } | { prf: string } | { finger: string };
  } | null>(null);
  const damaged = useDamagedCopy();
  const [goes, setGoes] = useState(false);
  const passkey = locked.passkey;
  // With a passkey, the PIN is the fallback, shown on request.
  const [withPin, setWithPin] = useState(!passkey);
  const digits = locked.pin?.digits ?? false;
  const noun = locked.pin ? (digits ? "PIN" : locked.kept ? "device password" : "password") : "passkey";
  const { store, back } = locked;
  // A PIN opens nothing without the system's key store.
  const pinOpens = !!locked.pin && !(store && digits);
  // The account's password comes first where nothing was to be asked for.
  const [byAccount, setByAccount] = useState(!!locked.account && (!!store || !locked.pin));
  // Opened by the account, on a device that asks for something each time.
  const [askNew, setAskNew] = useState<OpenedByAccount | null>(null);
  const tryStore = () => {
    setBusy(true);
    setTrying(true);
    setError(null);
    client
      .request<InitReply>({ op: "unlockAgain" })
      .then((r) => {
        if ("locked" in r) setLocked(r.locked);
        else {
          if (r.kept) seedSteps(r.kept);
          onOpen(r.account);
        }
      })
      .catch((err: Error) => (err instanceof WorkerError && err.code === "UNREAD" ? onUnread(err) : setError(err.message)))
      .finally(() => {
        setBusy(false);
        setTrying(false);
      });
  };
  // Until the phone says that it never opens again: then it goes from the
  // lock too, with the PIN that opens it.
  const [sealed, setSealed] = useState(finger && locked.finger?.sealed);
  // While Android asks for the finger the PIN can be typed too; whichever comes first opens it.
  const [fingering, setFingering] = useState(false);
  const typed = useRef(false);
  const open = (request: { op: "unlock"; pin: string } | { op: "unlock"; prf: string } | { op: "unlock"; finger: string }) =>
    client
      .request<Opened & { wrongTries: number; totalTries: number }>(request)
      .then(async (r) => {
        if (r.kept) seedSteps(r.kept);
        if (finger && locked.finger && !sealed && "pin" in request) {
          await client.request({ op: "lockFinger", current: request, finger: null }).catch((e: unknown) => console.warn("moose: a finger stays in the lock:", e));
        }
        if (r.wrongTries === 0 && r.totalTries < WARN_TRIES) return onOpen(r.account);
        setBusy(false);
        setWarned({
          account: r.account,
          tries: r.wrongTries,
          total: r.totalTries,
          proof: "pin" in request ? { pin: request.pin } : "finger" in request ? { finger: request.finger } : { prf: request.prf },
        });
      })
      .catch((err: Error) => {
        if (err instanceof WorkerError && err.code === "UNREAD") return onUnread(err);
        if (err instanceof WorkerError && err.code === "GONE") setGone(err.message);
        else setError(err.message);
        typed.current = false;
        setPin("");
        setBusy(false);
      });
  const unlock = (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    typed.current = true;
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
  const unlockWithFinger = () => {
    if (!finger || !sealed) return;
    setFingering(true);
    setError(null);
    finger.open(sealed).then(
      (opened) => {
        setFingering(false);
        if (typed.current) return;
        setBusy(true);
        void open({ op: "unlock", finger: opened });
      },
      (err: Error) => {
        setFingering(false);
        // Dismissed, the PIN below is what is left.
        if (!(err instanceof NoFinger && err.cancelled)) setError(err.message);
        if (err instanceof NoFinger && err.changed) setSealed(null);
      },
    );
  };
  // Asked for by itself, once, as soon as the person sees this.
  const fingerAsked = useRef(false);
  useEffect(() => {
    if (!sealed) return;
    const look = () => {
      if (fingerAsked.current || document.visibilityState !== "visible") return;
      fingerAsked.current = true;
      unlockWithFinger();
    };
    look();
    document.addEventListener("visibilitychange", look);
    return () => document.removeEventListener("visibilitychange", look);
  }, []);
  if (warned) {
    const near = warned.total >= WARN_TRIES;
    const reset = () => {
      setBusy(true);
      setError(null);
      client
        .request(
          locked.kept && !("prf" in warned.proof)
            ? { op: "systemSet", current: warned.proof, pin: "keep", asks: true }
            : {
                op: "lockSet",
                current: warned.proof,
                pin: locked.pin ? "keep" : null,
                passkey: locked.passkey ? "keep" : null,
              },
        )
        .then(() => (goes ? damaged.remove() : undefined))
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
          {wrongTries(warned.tries, warned.total, "set the lock again")}
        </p>
        {near && damaged.copy && <CopyToo copy={damaged.copy} goes={goes} busy={busy} onGoes={setGoes} />}
        {error && (
          <Notice kind="error">{error}</Notice>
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
  if (askNew) return <NewPin tries={askNew.wrongTries} total={askNew.totalTries} onDone={() => onOpen(askNew.account)} />;
  if (forgot || gone) {
    const without = locked.account ? `your account password${pinOpens ? ` or your ${noun}` : ""}` : `your ${noun}`;
    return (
      <EraseDevice
        why={gone ?? `Without ${without}, nothing kept on this device can be opened.`}
        title={gone ? "This device's data can't be opened" : "Erase this device?"}
        onBack={gone ? undefined : () => setForgot(false)}
      />
    );
  }
  return (
    <SignedOut>
      <Logo />
      <h1>{store ? storeFailure(store).title : "This device is locked"}</h1>
      {store && <p className="muted">{storeFailure(store).about}</p>}
      {locked.remote && (
        <p className="muted">Remote wipe is on: unlocking asks your home server, {locked.remote}.</p>
      )}
      {back && (
        <p className="muted">
          What {APP} stored on this device was damaged, so it went back to how it was before that. If you changed how this device unlocks shortly
          before, use what opened it until then, and set it again once this device is open.
        </p>
      )}
      <div className="stack sign-in">
        {sealed && (
          <button type="button" className="primary" onClick={unlockWithFinger} disabled={busy || fingering}>
            Unlock with your finger or face
          </button>
        )}
        {passkey && (
          <button type="button" className="primary" onClick={unlockWithPasskey} disabled={busy}>
            {busy && !withPin ? "Unlocking…" : "Unlock with your passkey"}
          </button>
        )}
        {byAccount && (
          <OpenByAccount
            main={!!store}
            onOpen={(r) => {
              if (r.kept) seedSteps(r.kept);
              if (r.ask) setAskNew(r);
              else onOpen(r.account);
            }}
            onGone={setGone}
          />
        )}
        {store && locked.account && (
          <p className="muted">
            Forgot your account password? Go to {location.host} in a browser and set a new one with your recovery key.
            Then open this device with it.
          </p>
        )}
        {pinOpens && withPin && !byAccount && (
          <form onSubmit={unlock} className="stack">
            <label>
              <span>Your {noun}</span>
              <input
                type="password"
                inputMode={digits ? "numeric" : undefined}
                value={pin}
                onChange={(e) => setPin(e.target.value)}
                autoComplete="off"
                autoFocus={!sealed}
                disabled={busy}
              />
            </label>
            <button className={sealed ? undefined : "primary"} type="submit" disabled={busy || !pin}>
              {busy ? "Unlocking…" : "Unlock"}
            </button>
          </form>
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        {pinOpens && (byAccount || !withPin) && (
          <button
            type="button"
            className="link"
            onClick={() => {
              setByAccount(false);
              setWithPin(true);
            }}
            disabled={busy}
          >
            Use your {noun} instead
          </button>
        )}
        {locked.account && !byAccount && (
          <button type="button" className="link" onClick={() => setByAccount(true)} disabled={busy}>
            Use your account password instead
          </button>
        )}
        {store && (
          <button type="button" className="link" onClick={tryStore} disabled={busy}>
            {busy ? "Trying…" : `Try ${store.kind ? KEEPER[store.kind] : "again"}${store.kind ? " again" : ""}`}
          </button>
        )}
        {trying && slow && <KeyStoreSlow />}
        <PuttingBack />
        {(byAccount || !locked.account) && (
          <button type="button" className="link" onClick={() => setForgot(true)} disabled={busy}>
            {locked.account || store ? "Erase this device…" : locked.pin ? `Forgot your ${noun}?` : "Lost your passkey?"}
          </button>
        )}
      </div>
    </SignedOut>
  );
}

// -- Onboarding ---------------------------------------------------------------

type Stage =
  | { step: "form" }
  | { step: "passkey" }
  | { step: "working" }
  | { step: "password"; reason: string };

/// What this device keeps of an account from before its server was set up
/// anew, and how to be rid of it. `next`: the setup or invite link to go on
/// with, if one was opened.
function StartFresh({ screen, next, onKeep, keep }: { screen: Screen; next: string | null; onKeep: () => void; keep: string }) {
  const { busy, error, run } = useRun();
  const [waits, waitForIt] = useOnceLeft(() => begin());
  const elsewhere = screen.servers.filter((s) => !s.home || s.confirmed).map((s) => s.name ?? serverName(s.host));
  const moved = screen.home?.moved;
  const fresh = async () => {
    await notingFirst(() => client.request({ op: "signOutHere", anyway: true })).then(begin, onceLeft(waitForIt));
  };
  const begin = async () => {
    await clearBrowser();
    // The app may have taken a setup or invite link out of the address bar.
    history.replaceState(null, "", next ?? "/");
    location.reload();
  };
  return (
    <>
      <p className="muted">
        This device still keeps your old account and its messages. Starting fresh deletes them here
        {!next
          ? ". Then you join with a new invite link."
          : new URL(next).pathname === "/claim"
            ? ". Then you set up your new community."
            : ". Then you join with your invite link."}
      </p>
      {moved && (
        <Notice kind="warning" still>
          Your account moved to {moved.address} and stays there. Starting fresh takes it off this device only, so make
          sure you can sign in there.
        </Notice>
      )}
      {!moved && elsewhere.length > 0 && (
        <Notice kind="warning" still>
          You joined {listed(elsewhere)} with the old account too. Starting fresh gives up your place there.
        </Notice>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <Leaving />
      <div className="row">
        <button type="button" disabled={busy || waits} onClick={onKeep}>
          {keep}
        </button>
        <button type="button" className="primary" disabled={busy || waits} onClick={() => void run(fresh)}>
          {busy || waits ? "Starting…" : "Start fresh"}
        </button>
      </div>
    </>
  );
}

/// Shown in place of the app until the person says what becomes of the old
/// account. Nothing is deleted before: it may hold the only copy of its
/// messages.
function StartedOver({
  screen,
  leftHere,
  next,
  onKeep,
}: {
  screen: Screen;
  leftHere: boolean;
  next: string | null;
  onKeep: () => void;
}) {
  return (
    <Centered>
      <Logo />
      <h1>{serverName(location.host)} was started over</h1>
      <p className="muted">
        {leftHere
          ? "Your old account isn't on it any more."
          : "Your old account and community aren't on it any more. Nobody removed you."}
      </p>
      <StartFresh screen={screen} next={next} onKeep={onKeep} keep="Look at the old one" />
    </Centered>
  );
}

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
  /// `refused`: the server turned the invite itself down.
  const [previewError, setPreviewError] = useState<{ says: string; refused: boolean; waits: boolean } | null>(null);
  const [looking, setLooking] = useState(false);
  // Whether the setup link still works; null until the server said.
  const [linkWorks, setLinkWorks] = useState<boolean | null>(founding ? null : true);
  const [displayName, setDisplayName] = useTypedName(`join ${"code" in route ? route.code : "token" in route ? route.token : route.page}`);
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
function MoveHere({ onDone }: { onDone: () => void }) {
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

// -- Servers ------------------------------------------------------------------

/// The chime of a message arriving, unless this device is deafened in a
/// call, which hears nothing, or the account is at Do not disturb.
function chime() {
  if (!isDndNow() && !calls.snapshot().call?.deafened) play("messageIn");
}

/// How recent a message must be to chime: older ones arriving are history
/// being caught up on, not news.
const FRESH_SECONDS = 60;

/// Chimes for a message from someone else that lands in a channel of
/// `messages` other than the one `shown`, or in any while the app is in the
/// background. Only a channel's newest message counts, and only once it
/// replaces the newest seen before, so loading history never chimes.
function useIncomingSound(where: string, messages: Record<number, ChatMessage[]>, view: View | null | undefined, shown: number | null) {
  const me = view?.me;
  const blocked = useBlocked();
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
      if (!before || before.get(channel) === m.id || m.sender === me || m.reaction || m.edit || m.deleted || blocked.has(m.sender) || isQuiet(where, channel)) continue;
      // By the server's clock, as this device's may be wrong.
      if (Date.now() / 1000 + (view?.serverAhead ?? 0) - m.serverTime > FRESH_SECONDS) continue;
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
      quietly(
        client.request({
          op: "viewing",
          place,
          channel,
          visible: document.visibilityState === "visible" && document.hasFocus(),
        }),
      );
    say();
    document.addEventListener("visibilitychange", say);
    window.addEventListener("focus", say);
    window.addEventListener("blur", say);
    return () => {
      document.removeEventListener("visibilitychange", say);
      window.removeEventListener("focus", say);
      window.removeEventListener("blur", say);
      quietly(client.request({ op: "viewing", place: null, channel: null, visible: false }));
    };
  }, [place, channel]);
}

/// Chimes when a server or conversation the person isn't looking at gets
/// new messages: as its unread mark appears.
function useUnreadSound(screen: Screen) {
  const marked =
    screen.servers.filter((s) => s.unread && s.heard).length + (screen.home?.conversations.filter((c) => c.unread && c.heard).length ?? 0);
  const before = useRef(marked);
  useEffect(() => {
    if (marked > before.current) chime();
    before.current = marked;
  }, [marked]);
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

/// A text channel's row. It is given what it shows as plain values, so that a
/// message somewhere draws none of a large community's other rows again.
const TextChannel = memo(function TextChannel({
  id,
  name,
  forum,
  host,
  community,
  active,
  unread,
  says,
  mentions,
  muted,
  onShow,
}: {
  id: number;
  name: string;
  forum: boolean;
  host: string;
  /// The community's name.
  community: string;
  active: boolean;
  unread: boolean;
  /// What is unread in it, in words; "" for nothing.
  says: string;
  mentions: number;
  muted: boolean;
  onShow: (id: number) => void;
}) {
  return (
    <button
      className={`channel${active ? " active" : ""}${unread ? " unread" : ""}${muted ? " quiet" : ""}`}
      onClick={() => onShow(id)}
      {...placeRow({ kind: "channel", where: host, channel: id, name, community })}
      aria-current={active ? "page" : undefined}
    >
      <span className="sigil" aria-hidden="true">
        {forum ? <ForumIcon size={16} /> : <HashIcon size={16} />}
      </span>
      <span className="channel-name">
        <NameHere name={name} />
      </span>
      {forum && <span className="visually-hidden"> (forum)</span>}
      {says && (
        <>
          <span className="visually-hidden">{says}</span>
          <Count n={mentions} />
        </>
      )}
      {muted && (
        <>
          <span className="visually-hidden">, muted</span>
          <MutedMark />
        </>
      )}
    </button>
  );
});

type Open =
  | { dialog: "settings" }
  | { dialog: "invite" }
  | { dialog: "createChannel"; category: number | null }
  | { dialog: "createCategory" }
  | { dialog: "category"; id: number }
  | { dialog: "channel"; id: number; start?: "permissions" }
  | { dialog: "member"; id: string }
  // `card`: from their card, which not going on leads back to.
  | { dialog: "remove"; id: string; name: string; card?: boolean }
  | { dialog: "members" }
  | { dialog: "search" }
  | { dialog: "reports" }
  | { dialog: "waiting" }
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
    waiting:
      "Open Moose on a device where you're in this community, and it opens here too. If you have no such device any more, ask someone there for a new invite link.",
    never: "To join it, ask someone in it for an invite link.",
  };
  const title = tab.out === "waiting" ? `${serverName(screen.host)} is waiting for its key` : tab.out === "never" ? `You're not in ${serverName(screen.host)}'s community` : `You're no longer in ${name ?? `${serverName(screen.host)}'s community`}`;
  return (
    <Centered>
      <Logo />
      <h1>{title}</h1>
      <p className="muted">{about[tab.out!]}</p>
      <Told notice={screen.notice} />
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
      onClick={async () => {
        const yes = await ask({
          title: `Remove ${name} from your servers?`,
          about: "The messages your devices kept of it are deleted.",
          act: "Remove",
        });
        if (yes) orSay(client.request({ op: "forget", host }));
      }}
    >
      Remove from your servers
    </button>
  );
}

/// Asks whether to send a message again that may have arrived.
function sendTwice() {
  return ask({
    title: "Send this message again?",
    about: "Your keys were changed after it went out. If it arrived, it will be there twice, or come back if it was deleted.",
    act: "Send again",
  });
}

/// Asks, then leaves the open community.
async function leaveCommunity(name: string) {
  const yes = await ask({
    title: `Leave ${name}?`,
    about: "You can come back with an invite, but the messages your devices kept of it are deleted.",
    act: "Leave",
  });
  if (yes) orSay(client.request({ op: "leave" }));
}

function Chat({ screen, onJoin }: { screen: Screen; onJoin: () => void }) {
  const [open, setOpen] = useState<Open>(null);
  /// The community, by its root, whose owner's offer to hand it over was
  /// looked at.
  const [offerRead, setOfferRead] = useState<string | null>(null);
  // What was asked of this community isn't answered in the next one.
  useEffect(() => withdraw, []);
  const community = screen.view?.community ?? null;
  const manageChannels = community ? can(community.permissions, P.manageChannels) : false;
  const editChannels = community ? manageChannels || can(community.permissions, P.manageRoles) : false;
  const groups = useMemo(
    () => (community ? sortedChannels(community.channels, community.categories, manageChannels) : []),
    [community?.channels, community?.categories, manageChannels],
  );
  const firstText = groups.flatMap((g) => g.channels).find((c) => c.kind === "text");
  const [selected, setSelected] = useState<number | null>(() => lastChannel.get(screen.host) ?? null);
  // On a screen with room for one pane, which one shows (see `.app[data-pane]`).
  const [pane, setPane] = useState<Pane>("main");
  const paneApp = usePaneFocus(pane);
  const [beside, membersRef] = useMembersBeside();
  const [focus, setFocus] = useState<Focus | null>(null);
  /// The thread open in place of its channel, by its root's id.
  const [thread, setThread] = useState<{ channel: number; root: number } | null>(null);
  const channel =
    community?.channels.find((c) => c.id === selected && c.canView && c.kind === "text") ?? firstText ?? null;
  const people = community?.members;
  const members = useMemo(() => new Map((people ?? []).map((m) => [m.id, m])), [people]);
  const calledNow = useNamed(people ?? NOBODY);
  const toLetIn = useMemo(() => (community ? waitingIn(community.verification, calledNow).length : 0), [community?.verification, calledNow]);
  // With those no longer here, whose messages keep their names.
  const left = JSON.stringify(screen.former);
  const everyone = useMemo(() => {
    const people = Object.entries(JSON.parse(left) as Screen["former"]);
    return people.length ? new Map([...people.map(([id, p]) => [id, former(id, p)] as const), ...members]) : members;
  }, [members, left]);
  useIncomingSound(screen.host, screen.messages, screen.view, channel?.id ?? null);
  useViewing(screen.host, channel?.id ?? null);
  const showChannel = (id: number) => {
    setSelected(id);
    setPane("main");
    setFocus(null);
    setThread(null);
  };
  const onChannel = useCallback(showChannel, []);
  const onSearch = useCallback(() => setOpen({ dialog: "search" }), []);
  const onPerson = useCallback((id: string) => setOpen({ dialog: "member", id }), []);
  useWantedChannel(screen.host, (id, message) => {
    showChannel(id);
    if (message !== undefined) setFocus({ channel: id, id: message });
  });
  usePlace(channel ? { host: screen.host, channel: channel.id } : null);
  useBack(useOnePane() && pane === "main", () => setPane("list"));
  useBack(thread !== null, () => setThread(null));
  // While it shows, the worker brings its first message wherever that is.
  useEffect(() => {
    if (!thread) return;
    return () => quietly(client.request({ op: "closeThread", community: screen.host, ...thread }));
  }, [thread?.channel, thread?.root]);
  useTitle(community ? (channel ? `#${channel.name} · ${community.name}` : community.name) : null, unreadCount(screen));
  useChannelKeys(
    useMemo(() => groups.flatMap((g) => g.channels).filter((c) => c.kind === "text").map((c) => c.id), [groups]),
    channel?.id ?? null,
    (id) => !!screen.badges[id] && !screen.badges[id].muted,
    showChannel,
  );

  if (!community && screen.halted) {
    const home = screen.servers.find((s) => s.host === screen.host)?.home ?? true;
    return (
      <Centered>
        <Logo />
        <h1>This server can't be opened</h1>
        <Notice kind="error">{screen.halted}</Notice>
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
        <Told notice={screen.notice} />
        {screen.joinsAgain && (
          <button type="button" className="primary" onClick={() => orSay(client.request({ op: "joinAgain" }))}>
            Try again
          </button>
        )}
      </Centered>
    );
  }
  const owner = community.members.find((m) => m.id === screen.view?.me)?.owner ?? false;
  const mutedChannel = (id: number) => (screen.places[channelPlace(screen.host, id)]?.muted ?? null) !== null;
  const close = () => setOpen(null);
  openReport = (message, name) => setOpen({ dialog: "report", message, name });
  const approves = community.verification === "approval" && can(community.permissions, P.timeoutMembers);
  const waiting = approves ? toLetIn : 0;
  const offeredBy = community.offeredTo === screen.view?.me ? community.members.find((m) => m.owner) : undefined;
  const invites = can(community.permissions, P.createInvite) ? () => setOpen({ dialog: "invite" }) : undefined;
  const banners = (
    <>
      {/* Each server its own: a lost connection is one that server had. */}
      {!screen.storageFails && <ConnectionBanner key={screen.host} connection={screen.connection} shutOut={screen.shutOut} />}
      <WentOn key={`went on ${screen.host}`} where={screen.host} view={screen.view} />
      <CommunityNotices key={`open ${screen.host}`} screen={screen} onInvite={invites} />
    </>
  );
  const remove =
    can(community.permissions, P.kickMembers) || can(community.permissions, P.banMembers)
      ? (id: string) => setOpen({ dialog: "remove", id, name: exactly(everyone.get(id)) })
      : undefined;
  const around: Around = {
    where: screen.host,
    channels: community.channels,
    me: screen.view?.me,
    nameOf: (id) => label(everyone.get(id)),
    access: can(community.permissions, P.manageRoles) ? (id) => setOpen({ dialog: "channel", id, start: "permissions" }) : undefined,
    remove,
  };
  return (
    <div className="app" data-pane={pane} ref={paneApp}>
      <aside className="sidebar">
        <Part what="the sidebar">
          <header className="community">
            <h2>{community.name}</h2>
            <button className="icon-button" onClick={() => setOpen({ dialog: "settings" })} aria-label="Community settings" title="Community settings">
              <SettingsIcon size={16} />
            </button>
          </header>
          {(can(community.permissions, P.createInvite) || approves || community.moderates || offeredBy) && (
            <ul className="sidebar-actions">
              {offeredBy && (
                <li className="channel-row">
                  <button
                    className={offerRead === community.root ? "channel" : "channel unread"}
                    onClick={() => {
                      setOfferRead(community.root);
                      void takeOver(client, community, offeredBy);
                    }}
                  >
                    <span className="sigil" aria-hidden="true">
                      <ShieldCheckIcon size={16} />
                    </span>
                    <span className="channel-name">Become the owner…</span>
                  </button>
                </li>
              )}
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
              {approves && (
                <li className="channel-row">
                  <button className={waiting ? "channel unread" : "channel"} onClick={() => setOpen({ dialog: "waiting" })}>
                    <span className="sigil" aria-hidden="true">
                      <ShieldCheckIcon size={16} />
                    </span>
                    <span className="channel-name">New members</span>
                    {waiting > 0 && (
                      <>
                        <span className="visually-hidden">{` (${waiting} waiting)`}</span>
                        <Count n={waiting} />
                      </>
                    )}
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
          <NamesUnread client={client} screen={screen} community={community} />
          <NamedAnew community={community} former={screen.former} />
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
                    <span>
                      <NameHere name={g.name} />
                    </span>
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
                      <Row what={`channel ${c.id}`} reset={c}>
                        {c.kind === "text" ? (
                          <TextChannel
                            id={c.id}
                            name={c.name}
                            forum={c.forum}
                            host={screen.host}
                            community={community.name}
                            active={c.id === channel?.id}
                            unread={c.id !== channel?.id && !!screen.badges[c.id] && !screen.badges[c.id].muted}
                            says={c.id !== channel?.id && screen.badges[c.id] ? unreadWords(screen.badges[c.id]) : ""}
                            mentions={c.id !== channel?.id ? (screen.badges[c.id]?.mentions ?? 0) : 0}
                            muted={mutedChannel(c.id)}
                            onShow={onChannel}
                          />
                        ) : (
                          <VoiceChannel channel={c} host={screen.host} members={members} />
                        )}
                      </Row>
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
          <ErrorBoundary what="the setup card" fallback={() => null}>
            <SetupCard screen={screen} onInvite={invites} />
          </ErrorBoundary>
          <CallAround value={around}>
            <Part what="the call's bar">
              <CallBar />
            </Part>
          </CallAround>
          <Me screen={screen} members={members} />
        </Part>
      </aside>
      <main className="conversation">
        <CallAround value={around}>
          <Part what="the call">
            <CallSide where={screen.host} />
          </Part>
        </CallAround>
        <Part
          what="a conversation"
          reset={`${channel?.id}:${thread?.root}`}
          beside={<BackButton label="Channels" onClick={() => setPane("list")} />}
        >
          {channel ? (
            <Conversation
              key={`${channel.id}:${thread?.channel === channel.id ? thread.root : ""}`}
              channel={channel}
              screen={screen}
              where={screen.host}
              members={everyone}
              roles={community.roles}
              me={screen.view?.me}
              reportAs={screen.view?.me}
              communityName={community.name}
              verification={screen.view?.community?.verification}
              verifyWait={screen.view?.community?.verifyWait}
              webhooks={screen.view?.community?.webhooks ?? NO_WEBHOOKS}
              onMembers={() => setOpen({ dialog: "members" })}
              onBack={() => setPane("list")}
              backLabel="Channels"
              banners={banners}
              onSearch={onSearch}
              onAccess={can(community.permissions, P.manageRoles) ? () => setOpen({ dialog: "channel", id: channel.id, start: "permissions" }) : undefined}
              onRemove={remove}
              onPerson={onPerson}
              focus={focus?.channel === channel.id ? focus : null}
              // The count is the channel's; a thread shows only some of it.
              unread={thread?.channel === channel.id ? 0 : (screen.badges[channel.id]?.count ?? 0)}
              community={{
                pins: screen.pins[channel.id] ?? null,
                loaded: screen.loaded[channel.id] ?? NO_MESSAGES,
                root: thread?.channel === channel.id ? thread.root : null,
                gone: thread !== null && screen.goneThread === `${thread.channel}:${thread.root}`,
                onThread: (root, message) => {
                  setFocus(root !== null && message !== undefined ? { channel: channel.id, id: message } : null);
                  setThread(root === null ? null : { channel: channel.id, root });
                  if (root !== null) orSay(client.request({ op: "openThread", channel: channel.id, root }));
                },
              }}
            />
          ) : (
            <div className="empty">
              <BackButton label="Channels" onClick={() => setPane("list")} />
              {banners}
              No text channels you can see yet.
              <Told notice={screen.notice} />
            </div>
          )}
        </Part>
      </main>
      <aside ref={membersRef} className="members" aria-label="Members">
        {beside && (
          <Part what="the members" reset={community}>
            <MemberList
              community={community}
              channel={channel}
              contacts={screen.contacts}
              me={screen.view?.me}
              onPick={onPerson}
            />
          </Part>
        )}
      </aside>
      <DialogPart reset={open} onClose={close}>
        {open?.dialog === "members" && (
          <Dialog title="Members" onClose={close}>
            <div className="members-dialog">
              <MemberList
                community={community}
                channel={channel}
                contacts={screen.contacts}
                me={screen.view?.me}
                onPick={onPerson}
              />
            </div>
          </Dialog>
        )}
        {open?.dialog === "search" && (
          <SearchDialog
            scope={community.name}
            onPick={(hit) => {
              close();
              goToMessage(client, screen, hit);
            }}
            onClose={close}
          />
        )}
        {open?.dialog === "settings" && (
          <CommunitySettings
            client={client}
            screen={screen}
            community={community}
            onLeave={owner ? undefined : () => void leaveCommunity(community.name)}
            onClose={close}
          />
        )}
        {open?.dialog === "report" && <ReportDialog message={open.message} name={open.name} onClose={close} />}
        {open?.dialog === "reports" && (
          <ReportsDialog
            screen={screen}
            community={community}
            onMember={(id) => setOpen({ dialog: "member", id })}
            onClose={close}
          />
        )}
        {open?.dialog === "waiting" && (
          <WaitingDialog screen={screen} community={community} onMember={(id) => setOpen({ dialog: "member", id })} onClose={close} />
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
            return c ? <ChannelSettings client={client} screen={screen} community={community} channel={c} start={open.start} onClose={close} /> : null;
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
                onRemove={() => setOpen({ dialog: "remove", id: m.id, name: nameExactly(m), card: true })}
                onClose={close}
                profile={<MemberProfile member={m} me={screen.view?.me} />}
                first={screen.home && <FriendSetting member={m} name={label(m)} home={screen.home} onClose={close} />}
                between={
                  <>
                    {screen.home && <HelpSetting hex={m.identity} home={screen.home} />}
                    <BlockSetting person={{ identity: m.id, name: label(m), address: m.address }} />
                  </>
                }
              />
            ) : null;
          })()}
        {open?.dialog === "remove" && (
          <RemoveDialog
            client={client}
            screen={screen}
            community={community}
            member={open}
            name={open.name}
            onClose={close}
            onCancel={() => setOpen(open.card && members.has(open.id) ? { dialog: "member", id: open.id } : null)}
          />
        )}
      </DialogPart>
    </div>
  );
}

const NOBODY: Member[] = [];

/// Whether styles.css shows the members beside the conversation, and the ref
/// of where. Without room for them, their list isn't made: they may be
/// thousands.
function useMembersBeside(): [boolean, (aside: HTMLElement) => () => void] {
  const [beside, setBeside] = useState(false);
  const ref = useCallback((aside: HTMLElement) => {
    const look = () => setBeside(aside.clientWidth > 0);
    const watching = new ResizeObserver(look);
    watching.observe(aside);
    look();
    return () => watching.disconnect();
  }, []);
  return [beside, ref];
}

/// Whether `m` is online. This account's own as it chose it, like its mark:
/// the server says who is online only a while after a start.
const isHere = (m: Member, me: string | undefined, own: ReturnType<typeof ownState>) => (m.id === me ? own !== "offline" : m.online);

/// Drawn again only when who is listed, or what is said of them, changed.
const MemberList = memo(function MemberList({
  community,
  channel,
  contacts,
  me,
  onPick,
}: {
  community: Community;
  channel: Channel | null;
  me: string | undefined;
  contacts: Contacts;
  onPick: (id: string) => void;
}) {
  const own = ownState(useOwnStatus());
  const { members, roles } = community;
  const viewers = channel?.viewers;
  // Another channel with viewers of its own is another list, begun anew.
  const list = viewers ? channel.id : null;
  const grouped = useMemo(() => new Grouped(), [list]);
  const here = useCallback((m: Member) => isHere(m, me, own), [me, own]);
  const groups = useMemo(() => grouped.of({ members, roles, viewers, here }), [grouped, members, roles, viewers, here]);
  const blocked = useBlocked();
  const all = useRef<HTMLDivElement>(null);
  const held = heldIn(all.current);
  // Whoever goes on to another part of the list, as they come online, is
  // another element there: the focus goes with them.
  useLayoutEffect(() => {
    if (!held || (document.activeElement && document.activeElement !== document.body)) return;
    [...(all.current?.querySelectorAll<HTMLElement>("[data-member]") ?? [])].find((e) => e.dataset.member === held)?.focus({ preventScroll: true });
  });
  const together = useTogether(list);
  const row = useCallback(
    (m: Member, near: boolean) => (
      <ErrorBoundary what="a member" reset={m} fallback={() => <p className="fine">{String(nameInList(m))}</p>}>
        <MemberRow member={m} far={!near} here={here(m)} me={me} contacts={contacts} blocked={blocked.has(m.id)} onPick={onPick} />
      </ErrorBoundary>
    ),
    [here, me, contacts, blocked, onPick],
  );
  let before = 0;
  return (
    <div ref={all}>
      {groups.map((g) => (
        <section key={`${list} ${g.key}`} aria-label={`${g.title}, ${g.count}`}>
          <h2>
            {g.role ? <RoleTag role={g.role} /> : g.title} — {g.count}
          </h2>
          {/* Not a ul: only li may stand in one, and no run of them. */}
          <div role="list">
            {g.runs.map(({ key, from, items }) => {
              const first = before < AT_FIRST;
              before += items.length;
              return <Run key={key} name={`${g.key} ${key}`} held={!!held && items.some((m) => whoseRow(m) === held)} {...{ from, of: g.count, items, first, together, row }} height={2.5} />;
            })}
          </div>
        </section>
      ))}
    </div>
  );
});

/// What the row of `m` is known by, for the focus and for a second press
/// (ui/presses.ts): it stays theirs as they change their keys.
const whoseRow = (m: Member) => m.earlier?.[0] ?? m.id;

/// The member in `list` who has the focus, by `whoseRow`.
function heldIn(list: HTMLElement | null): string | undefined {
  const at = document.activeElement;
  return at instanceof HTMLElement && list?.contains(at) ? at.dataset.member : undefined;
}

/// `far`: from the screen, where its name and what else a screen reader says
/// of them are enough.
const MemberRow = memo(function MemberRow({
  member: m,
  far,
  here,
  me,
  contacts,
  blocked,
  onPick,
}: {
  member: Member;
  far: boolean;
  here: boolean;
  me: string | undefined;
  contacts: Contacts;
  blocked: boolean;
  onPick: (id: string) => void;
}) {
  return (
    <button data-member={whoseRow(m)} className={here ? "member" : "member offline"} title={m.address} onClick={() => onPick(m.id)}>
      {far ? (
        inWords(m, contacts.verified.includes(checkedAs(m)), blocked)
      ) : (
        <>
          <MemberName member={m} me={me} />
          <VerifiedBadge identity={checkedAs(m)} contacts={contacts} />
          {blocked && <span className="badge">blocked</span>}
          {m.owner && (
            <span className="badge" title="Owner">
              owner
            </span>
          )}
        </>
      )}
    </button>
  );
});

/// A member as a screen reader says them.
function inWords(m: Member, verified: boolean, blocked: boolean): string {
  const state = stateOf(m);
  const away = (state === "away" || state === "dnd") && STATE_NAMES[state];
  return [nameInList(m), away, m.alike && m.address, verified && "verified", blocked && "blocked", m.owner && "owner"].filter(Boolean).join(", ");
}

/// A member's picture with their state, and their name, with their status
/// line beneath it where they have one.
function MemberName({ member, me }: { member: Member; me: string | undefined }) {
  const state = useStateOf(member, me);
  const line = useLine(member);
  // Said beside the name in this run of the app, and on their card for good.
  const news = member.keysChanged === "unread" && !member.keysTold;
  useEffect(() => {
    if (news) void client.request({ op: "keysShown", member: member.id }).catch(() => undefined);
  }, [news, member.id]);
  return (
    <>
      <Avatar name={member.nickname || member.name} of={member.address} mark={state} />
      <span className="member-text">
        <span className="member-name">
          <NameInList of={member} beneath />
        </span>
        {(state === "away" || state === "dnd") && <span className="visually-hidden">, {STATE_NAMES[state]}</span>}
        {member.alike && <small className="member-status">{member.address}</small>}
        {/* Whose word it would be isn't certain, and the row has two lines. */}
        {!doubtOf(member) && !isDoubted(member) && <StatusLine line={line} />}
      </span>
    </>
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

/// Where messages wait for a key that this device lacks.
const EARLIER = "Some messages can't be opened here yet. They show once another device that has them is online.";

/// Why a channel waits whose device the members `names` list as theirs too,
/// and what ends that. With none left, apps of 0.10.0 let the device in only
/// once its member has joined again.
function listedToo(names: string[], conversation: boolean): string {
  if (!names.length)
    return `Someone's app is letting this device in. If that takes more than a few minutes, ${conversation ? "leave this conversation and ask to be added again" : "leave this community and join again"}.`;
  const them = names.join(" and ");
  return `This device is also on the device list of ${them}, so the apps of others here may not let it in. That ends once ${conversation ? `${them} is out of this conversation` : `whoever manages this community removes ${them}`}.`;
}

function label(m: Member | undefined): string {
  return m ? nameOf(m) : "Someone";
}

const exactly = (m: Member | undefined) => (m ? nameExactly(m) : "Someone");

/// Someone who was here, by what this device last knew.
function former(id: string, p: Partial<Former> & { name: string }): Member {
  return {
    id,
    identity: p.identity ?? id,
    memberKey: false,
    name: p.name,
    address: p.address ?? "",
    nickname: p.nickname ?? "",
    // Leaving, or getting a new key, doesn't settle who wrote with the old one.
    keysChanged: p.keysChanged ?? null,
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
        ? app.current && headingIn(app.current)
        : (app.current?.querySelector<HTMLElement>('.sidebar [aria-current="page"]') ??
          app.current?.querySelector<HTMLElement>(".sidebar button"));
    if (!target) return;
    if (/^H\d$/.test(target.tagName)) target.tabIndex = -1;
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

function Me({ screen, members }: { screen: Screen; members: Map<string, Member> }) {
  const me = screen.view ? members.get(screen.view.me) : undefined;
  // The address this device goes by: a log can name another, which the
  // person is asked about first.
  return me ? <Foot name={label(me)} address={screen.home?.address ?? me.address} /> : null;
}

/// A member's picture, status line and description, atop their card.
function MemberProfile({ member, me }: { member: Member; me: string | undefined }) {
  const shown = useProfile(profiles, member.address);
  const line = useLine(member);
  return (
    <div className="profile-head">
      <Avatar name={label(member)} of={member.address} size="large" mark={useStateOf(member, me)} />
      <ProfileDetails shown={shown} line={line && <StatusWords line={line} />} />
    </div>
  );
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

/// `MoveConversation` for `conversation`, where there is something to choose:
/// in its details, or, `over` its messages, only while it moves or once that
/// failed.
function ConversationServer({ conversation: open, waits, over = false }: { conversation: NonNullable<HomeScreen["conversation"]>; waits: Record<string, string>; over?: boolean }) {
  const moving = useMove(open.key);
  const named = open.view?.community?.replicaServers ?? [];
  if (open.gone || open.view?.removed || open.joining || (over && !moving)) return null;
  if (open.moveTo.length + open.homes.length + open.network.length + named.length === 0) return null;
  return (
    <MoveConversation
      over={over}
      conversation={open.key}
      name={open.name}
      host={open.host}
      moveTo={open.moveTo}
      copies={open.homes.length > 0 ? (open.view?.community?.replicasOnHomes ?? null) : null}
      keptAtHome={open.keptAtHome}
      network={open.network}
      named={named}
      waits={waits}
    />
  );
}

/// Which server a conversation is on, and moving it to the home of one of
/// its members, where everyone's app follows it; whether its members'
/// homes keep copies of it (`copies`, null where none could; `keptAtHome`
/// once this account's does), and the servers of its server's network
/// (`network`) besides, those named (`named`) keeping them: any member
/// turns either on or off for all. `waits` says why a move waits.
function MoveConversation({
  over,
  conversation,
  name,
  host,
  moveTo,
  copies,
  keptAtHome,
  network,
  named,
  waits,
}: {
  /// Over the messages, not in the details.
  over: boolean;
  conversation: string;
  name: string;
  host: string;
  moveTo: string[];
  copies: boolean | null;
  keptAtHome: boolean;
  network: string[];
  named: string[];
  /// Why moves under way wait, by the server each goes to.
  waits: Record<string, string>;
}) {
  const moving = useMove(conversation);
  const [asked, setOpen] = useState(false);
  const open = asked || moving !== null;
  const [copying, setBusy] = useState(false);
  const busy = copying || (moving !== null && moving.failed === null);
  const [error, setError] = useState<string | null>(null);
  const setCopies = (on: boolean) => {
    setBusy(true);
    setError(null);
    client
      .request({ op: "setReplicas", key: conversation, on })
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const setNetworkCopies = (on: boolean) => {
    setBusy(true);
    setError(null);
    client
      .request({ op: "setNetworkCopies", key: conversation, on })
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const moves = (
    <MoveTo
      place={conversation}
      name={name}
      what="conversation"
      servers={moveTo}
      disabled={copying}
      waits={waits}
      run={(to) => client.request({ op: "moveConversation", key: conversation, to }).then(() => setOpen(false))}
    />
  );
  return (
    <div className={over ? "banner" : "stack apart"} role="region" aria-label="Conversation's server">
      <p>This conversation is on {host}.</p>
      {copies === true && (
        <div className="row">
          <p>
            {keptAtHome ? "Your home server keeps a copy" : "Its members' home servers keep copies"} of its history, so it can be
            read while {host} is down.
          </p>
          <button disabled={busy} onClick={() => setCopies(false)}>
            Stop keeping copies
          </button>
        </div>
      )}
      {copies === false && (
        <div className="row">
          <p>Its history depends on {host} alone: no member's home server keeps a copy.</p>
          <button disabled={busy} onClick={() => setCopies(true)}>
            Keep copies on members' servers
          </button>
        </div>
      )}
      {named.length > 0 && (
        <div className="row">
          <p>Copies are also kept on {named.join(", ")}.</p>
          <button disabled={busy} onClick={() => setNetworkCopies(false)}>
            Stop keeping copies on the network
          </button>
        </div>
      )}
      {named.length === 0 && network.length > 0 && (
        <div className="row">
          <p>
            {host} is in a network with {network.join(", ")}, which can keep copies of its history.
          </p>
          <button disabled={busy} onClick={() => setNetworkCopies(true)}>
            Keep copies on {host}'s network
          </button>
        </div>
      )}
      {!open && moveTo.length > 0 && (
        <div className="row">
          <button onClick={() => setOpen(true)}>Move it…</button>
        </div>
      )}
      {open && !moving && (
        <p>
          Moving it copies its messages to the new server, then everyone's app follows it there. Do this if {host} is slow or
          unreliable.
        </p>
      )}
      {moving && moves}
      {open && !moving && (
        <div className="row">
          <button disabled={busy} onClick={() => setOpen(false)}>
            Cancel
          </button>
          {moves}
        </div>
      )}
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
    </div>
  );
}

/// How long a connection that was up may be lost before that is shown: one
/// made again within it isn't worth a line.
const DROP_SHOWN_MS = 3_000;

/// That the server isn't reached: at once while the app first reaches it,
/// and after `DROP_SHOWN_MS` once a connection it had is lost.
function ConnectionBanner({ connection, shutOut }: { connection: Screen["connection"]; shutOut?: string }) {
  const [last, setLast] = useState(connection);
  const [held, setHeld] = useState(false);
  if (connection !== last) {
    setLast(connection);
    // Each loss gets the whole wait, whatever it goes through meanwhile;
    // being back ends it, so the next loss gets its own.
    if (last === "online") setHeld(true);
    else if (connection === "online") setHeld(false);
  }
  useEffect(() => {
    if (!held) return;
    const shown = setTimeout(() => setHeld(false), DROP_SHOWN_MS);
    return () => clearTimeout(shown);
  }, [held]);
  if (connection === "online" || held) return null;
  return (
    <div className={`link-state ${connection}${shutOut ? " stays" : ""}`} role="status">
      <p>{shutOut ?? (connection === "connecting" ? "Connecting…" : "You're offline. Messages go when you're back.")}</p>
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

/// Shared so a conversation with no webhooks passes the same list each
/// render, and the memoized message list keeps its rows.
const NO_WEBHOOKS: Webhook[] = [];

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
  calls: callsTo,
  title,
  call,
  readOnly = null,
  onBack,
  backLabel,
  banners,
  onSearch,
  onAccess,
  onRemove,
  onDetails,
  onTimer,
  focus = null,
  peer = null,
  community,
  reportAs,
  communityName,
  verification,
  verifyWait: verifyWaitLeft = 0,
  unread = 0,
  onPerson,
}: {
  channel: Channel;
  /// The community's webhooks, whose posts show under their names.
  webhooks?: Webhook[];
  screen: Pick<Screen, "view" | "messages" | "pending" | "uploads" | "ready" | "waiting" | "awaits" | "lacking" | "spans" | "threadSpan" | "notice" | "connection">;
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
  /// Whom its call rings for: the other person, or everyone in the group.
  calls?: "direct" | "group";
  /// Shown in place of the channel's name.
  title?: string;
  /// A conversation's call under way.
  call?: ConversationCall | null;
  /// Its server is gone, or can't be reached (its history is read from a
  /// copy), another conversation replaced it, this account is no longer
  /// or not yet in it, or blocked the other person: nothing can be sent.
  readOnly?: "gone" | "reading" | "replaced" | "removed" | "waiting" | "refused" | "blocked" | null;
  /// Goes back to the list of channels or conversations, named `backLabel`.
  onBack: () => void;
  backLabel: string;
  /// What is wrong now, under the header, which so keeps its place.
  banners?: React.ReactNode;
  /// Opens the search of its messages.
  onSearch?: () => void;
  /// Opens who sees the channel, for those who may set it.
  onAccess?: () => void;
  /// Opens what removes a member, for those who may.
  onRemove?: (member: string) => void;
  /// Opens a group's name and members.
  onDetails?: () => void;
  /// Opens how long messages stay in a direct conversation.
  onTimer?: () => void;
  /// A message of this channel to show and scroll to: a search's match.
  focus?: Focus | null;
  /// In a direct conversation: the other person (hex identity key), whom
  /// it offers to verify, and the notice that their key changed, until
  /// acknowledged.
  /// `known`: whether they are online can be told now.
  peer?: { identity: string; name: string; contacts: Contacts; keyChange: KeyChange | null; member: Member; known: boolean } | null;
  /// A community channel's threads and pins: `root` is the thread shown in
  /// place of the channel, `onThread` opens one (null: back to the channel),
  /// and `gone` says that its first message is known to be deleted.
  community?: {
    /// Null until the channel's pin lists are read, so a pin never
    /// replaces a list not yet known.
    pins: ThreadRef[] | null;
    loaded: ChatMessage[];
    root: number | null;
    gone: boolean;
    onThread: (root: number | null, message?: number) => void;
  };
  /// In a community: its name.
  communityName?: string;
  /// In a community: this member, who may report others' messages.
  reportAs?: string;
  /// In a community: its verification level, which may hold this member back.
  verification?: Verification;
  /// Seconds until the wait level stops holding this member back.
  verifyWait?: number;
  /// Messages from others not yet read when it opened: marked "New".
  unread?: number;
  /// Opens the card of who sent a message.
  onPerson?: (id: string) => void;
}) {
  const pages = screen.messages[channel.id] ?? NO_MESSAGES;
  // Each list is kept while what it is made of is, and each message in it
  // while it shows the same.
  const loaded = community?.loaded ?? NO_MESSAGES;
  const [listing] = useState(() => new Listing<Entry>());
  const { folding } = listing;
  // Reactions and edits fold into the messages they name, wherever those
  // show; they are never rows of their own.
  const online = screen.connection === "online";
  const blocked = useBlocked();
  const shownAll = useMemo(() => listing.shown(pages, loaded, me, online, blocked), [listing, pages, loaded, me, online, blocked]);
  const { all } = listing;
  const rootId = community?.root ?? null;
  const found = useMemo(
    () => (rootId === null ? null : (byId(shownAll, rootId, shownId)?.message ?? null)),
    [shownAll, rootId],
  );
  // Its first message was sent again and has another number.
  const other = rootId === null || found ? undefined : shownAll.find((s) => s.message.was?.id === rootId)?.message.id;
  useEffect(() => {
    if (other !== undefined) community?.onThread(other);
  }, [other]);
  // Gone while its thread is open, for good or until it is fetched again, that
  // stays, with what was being written in it: the channel in its place would
  // take those words.
  const stood = useRef<ChatMessage | null>(null);
  if (found) stood.current = found;
  const root = found ?? (rootId === null ? null : stood.current);
  const threadGone = rootId !== null && !found && community!.gone;
  const forum = channel.forum && !root;
  const threaded = !!community;
  const posts = forum ? (screen.spans[channel.id]?.posts ?? null) : null;
  const { threadSpan } = screen;
  const inSpan = root && threadSpan?.channel === channel.id && threadSpan.root === numberOf(root) ? threadSpan : null;
  const span = root ? inSpan : forum ? null : (screen.spans[channel.id] ?? null);
  const messages = useMemo(() => listing.listed(shownAll, root, threaded, span), [listing, shownAll, root, threaded, span]);

  const bell: Target | null = conversation
    ? readOnly === "removed" || readOnly === "gone" || readOnly === "blocked"
      ? null
      : { kind: onDetails ? "group" : "direct", where, name: title ?? channel.name }
    : root
      ? {
          kind: "thread",
          where,
          channel: channel.id,
          root: numberOf(root),
          follows: root.sender === me || folding.wroteIn(root),
        }
      : community
        ? { kind: "channel", where, channel: channel.id, name: channel.name, community: communityName ?? "the community" }
        : null;

  // -- Messages on their way ------------------------------------------------------

  /// Drawn by this page as Enter is pressed (own.ts).
  const own = useOwn(where);
  const pending = useMemo(() => {
    const here = (p: PendingMessage) => p.channel === channel.id && (p.thread ?? null) === (root ? numberOf(root) : null);
    const taken = screen.pending.filter(here);
    const there = new Set([...taken.map((p) => p.key), ...pages.slice(-200).map((m) => m.sentKey)]);
    const all = [...taken, ...own.filter((p) => !there.has(p.key) && here(p))];
    // One that waits is overtaken by those that don't, so it stands below them,
    // and is dated no earlier than what is above it.
    const last = messages.at(-1)?.message.serverTime ?? 0;
    return [...all.filter((p) => !p.waits), ...all.filter((p) => p.waits).map((p) => (p.at < last ? { ...p, at: last } : p))];
  }, [messages, screen.pending, own, pages, channel.id, root]);
  /// Messages of people blocked that were asked to be shown, by channel.
  const [unhidden, setUnhidden] = useState<ReadonlySet<string>>(NONE_UNHIDDEN);
  const channelKey = `${where}#${channel.id}`;
  const hidden = useCallback(
    (m: ChatMessage) => blocked.has(m.sender) && m.webhook == null && !unhidden.has(`${channelKey}#${m.id}`),
    [blocked, unhidden, channelKey],
  );
  const openBlocked = useCallback(
    (ids: number[]) => setUnhidden((was) => new Set([...was, ...ids.map((id) => `${channelKey}#${id}`)])),
    [channelKey],
  );
  const gap = span?.gap;
  const inThread = !!root && messages[0]?.message.id === root.id;
  /// Where replies may be missing that the server has, by what it gave.
  const lacks = useMemo(() => {
    if (!inThread) return { older: false, breaks: [], more: false, all: false };
    const [first, last] = [messages[1]?.message.id, messages.at(-1)!.message.id];
    const holes = holesIn(inSpan?.given ?? [], root!.id);
    const newest = holes.find((h) => h.to === NEWEST);
    return {
      older: first === undefined ? !newest && holes.length > 0 : holes.some((h) => h.from < first),
      breaks: first === undefined ? [] : holes.filter((h) => h.to >= first && h.to < last).map((h) => h.to + 1),
      more: !!newest || (first !== undefined && holes.some((h) => h.to >= last)),
      /// Nothing is known of any.
      all: !!newest && first !== undefined && newest.from < first,
    };
  }, [inThread, messages, inSpan?.given, root?.id]);
  // Written, and not going out until a notice below is answered.
  const waitsHere = !!channel.opened || !!channel.ownerAway;
  const unanswered = !!channel.awaitsServer;
  const entries = useMemo<Entry[]>(() => {
    const quoted = (id: number | undefined) => (id === undefined ? undefined : byId(shownAll, id, shownId));
    return [
      // A thread's root stands apart from the replies, as what a gap leaves
      // out does from what is below it.
      ...listing.rows(
        messages,
        [waitsHere, online],
        (shown) => ({ shown, ...(shown.message.saving ? { saving: waitsHere ? ("held" as const) : online ? ("sending" as const) : ("waiting" as const) } : {}) }),
        hidden,
        gap ?? null,
        inThread,
        lacks.breaks,
      ),
      ...pending.map((p) => ({
        shown: pendingShown(p, me ?? "", quoted(p.replyTo)),
        ...(p.waits ? { waits: p.waits } : {}),
        state: p.failed ? failureOf(p) : p.waits ? ("queued" as const) : waitsHere ? ("held" as const) : !online ? ("waiting" as const) : unanswered && p.ref ? ("asking" as const) : ("sending" as const),
      })),
    ];
  }, [listing, messages, shownAll, pending, me, online, hidden, inThread, gap, lacks.breaks.join(), waitsHere, unanswered]);

  const hand = (o: Own) => {
    deliver(client, o).catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));
  };

  // -- What may be done here ----------------------------------------------------------

  const slowWait = useCountdown(channel.slowWait);
  /// Whether one of this person's goes first, here or in a thread.
  const ahead = !channel.slowmodeExempt && screen.pending.some((p) => p.channel === channel.id && !p.failed && (!p.waits || !(p.waits.files || p.waits.stuck)));
  const self = reportAs === undefined ? undefined : members.get(reportAs);
  const heldBack = self?.unverified ? verification : undefined;
  const verifyWait = useCountdown(heldBack === "wait" ? verifyWaitLeft : 0);
  const [showPins, setShowPins] = useState(false);
  const pins = community?.pins ?? NO_PINS;
  // One sent again since is still the one pinned.
  const pinnedNow = (p: ThreadRef) => {
    const m = pinned(p, all);
    return m === null || m === "changed" ? p.id : m.id;
  };
  const pinnedIds = useMemo(() => new Set(pins.map(pinnedNow)), [pins, all]);
  const mayPin = threaded && community.pins !== null && channel.canManageMessages && !readOnly;
  const counts = threaded && !root ? folding.counts : undefined;
  const held = peer?.keyChange?.hold === true;
  // A thread whose first message isn't here yet, or can't be named, takes
  // nothing: it would go to the channel.
  const maySend = channel.canSend && !readOnly && !held && (rootId === null || !!found?.hash);
  const mayAttach = maySend && channel.canAttach;
  const ready = screen.ready.includes(channel.id);
  const awaits = screen.awaits[channel.id];
  const settingUp = typeof awaits === "object"
    ? listedToo(awaits.by.map((id) => label(members.get(id))), conversation !== undefined)
    : screen.waiting.includes(channel.id)
    ? "Messages show here once someone else in this chat is online. You can already write."
    : awaits === "ownDevice"
      ? "Open Moose on your other device to see the messages here. You can already write."
      : awaits === "others"
        ? "Someone's app is letting this device in. That can take a minute. You can already write."
        : "Getting this chat ready…";
  /// What an empty channel says: nothing of its start before its name came
  /// or while it has messages that this device can't open yet.
  const nothingHere = (start: string) =>
    !ready
      ? settingUp
      : !title && isLoading(channel.name)
        ? "Loading…"
        : screen.lacking.includes(channel.id)
          ? EARLIER
          : start;
  const [verifying, setVerifying] = useState(false);
  // The bots that read this channel, and the commands they list.
  const everybody = useMemo(() => [...members.values()], [members]);
  const bots = useMemo(() => everybody.filter((m) => m.bot?.reads.includes(channel.id)), [everybody, channel.id]);
  const commands = bots.flatMap((b) =>
    b.bot!.commands.map((c) => ({ name: c.name, description: c.description ?? "", bot: b.id, botName: label(b) })),
  );
  const called = useNamed(everybody);
  const options = useMemo(
    () => mentionOptions(called.filter((m) => !m.former), roles, me, conversation !== undefined || channel.canMentionEveryone),
    [called, roles, me, conversation, channel.canMentionEveryone],
  );
  const roleById = useMemo(() => new Map(roles.map((r) => [r.id, r])), [roles]);
  // Not those that go with a message sent here: the field is for the next one.
  const ownFiles = useOwnFiles();
  const files = screen.uploads.filter((u) => u.channel === channel.id && (u.root ?? null) === rootId && !ownFiles.has(u.id));

  function setPins(next: ThreadRef[]) {
    orSay(client.request({ op: "setPins", channel: channel.id, pins: next }));
  }

  function unpin(id: number) {
    setPins(pins.filter((p) => p.id !== id && pinnedNow(p) !== id));
  }

  function pin(m: ChatMessage) {
    const ref = refOf(m);
    if (!ref) return;
    if (pinnedIds.has(m.id)) unpin(m.id);
    else if (pins.length >= MAX_PINS) say(`A channel holds up to ${MAX_PINS} pinned messages. Unpin one first.`);
    else setPins([ref, ...pins]);
  }
  const callPlace = useMemo(
    () => (conversation && callsTo && readOnly === null ? placeOf(conversation, title ?? channel.name, callsTo, channel, call ?? null) : null),
    [conversation, callsTo, readOnly, title, channel, call],
  );

  // -- Getting about ---------------------------------------------------------------------

  const list = useRef<MessagesHandle>(null);
  const composer = useRef<ComposerHandle>(null);
  const [editing, setEditing] = useState<string | null>(null);
  /// The picture open over the window.
  const [picture, setPicture] = useState<FileRef | null>(null);
  const place = { channel: channel.id, conversation, community: conversation ? undefined : where };
  const thread = rootId ?? undefined;

  // Older and newer messages come a page at a time.
  const asking = useRef(false);
  const ask = (op: "earlier" | "later", around: { from: number; to: number }) => {
    if (asking.current) return;
    asking.current = true;
    quietly(client.request({ op, ...place, thread, around }).finally(() => (asking.current = false)));
  };
  /// What the list of a thread says where its server may have more.
  const notes = ((): ThreadNotes | undefined => {
    if (!inThread) return undefined;
    const asking = inSpan?.asking;
    const is: Fetching = !online || !ready ? "away" : asking === "failed" || asking === "unopened" ? asking : "loading";
    return {
      counted: repliesSaid(folding.repliesTo(root), "Replies"),
      // While all is asked for, the foot says so.
      older: lacks.older && !(lacks.all && is === "loading") ? is : inSpan?.before ? "loading" : null,
      breaks: lacks.breaks,
      between: is,
      more: lacks.more ? is : null,
      onAgain: () => ask("earlier", { from: 0, to: 0 }),
    };
  })();
  const onLatest = useCallback(() => {
    if (span?.gap) quietly(client.request({ op: "latest", channel: channel.id, thread, conversation }));
  }, [span, channel.id, thread, conversation]);

  /// The message gone to, from a search, a pin or a reply: marked, and
  /// brought into view once the list holds it.
  const [focused, setFocused] = useState<number | null>(null);
  const going = useRef<number | null>(null);
  const goTo = (id: number) => {
    going.current = null;
    // What a thread lists as it opens isn't settled yet.
    if ((!root || inSpan) && messages.some((m) => m.message.id === id)) {
      setFocused(id);
      list.current?.reveal(id, "middle");
      return;
    }
    const lost = () => say("This device doesn't have that message. It may have been deleted.");
    const awaited = () => {
      going.current = id;
      setFocused(id);
    };
    if (rootId !== null) {
      client
        .request<boolean>({ op: "showFrom", ...place, thread, id })
        .then((shows) => (shows ? awaited() : lost()))
        .catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));
      return;
    }
    const of = community ? client.request<number | null>({ op: "threadOf", channel: channel.id, id }) : Promise.resolve(null);
    of
      .then(async (thread) => {
        if (thread !== null) community!.onThread(thread, id);
        else if (!forum && (await client.request<boolean>({ op: "showFrom", ...place, id }))) awaited();
        else lost();
      })
      .catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));
  };
  useEffect(() => () => void (going.current = null), []);
  useLayoutEffect(() => {
    const id = going.current;
    if (id !== null && list.current?.reveal(id, "middle")) going.current = null;
  }, [messages, focused]);
  const asked = useRef<Focus | null>(null);
  useEffect(() => {
    if (!focus || asked.current === focus || (messages.length === 0 && !forum)) return;
    asked.current = focus;
    goTo(focus.id);
  }, [focus, messages]);

  // Where the messages not yet read start, marked "New" once known: counted
  // back from the newest over the same messages the unread count counts
  // (worker.ts `badges`: others', replies in threads included, not
  // reactions or edits), then marked on the first of those this list shows.
  const [newFrom, setNewFrom] = useState<number | null>(null);
  // As it was when opened: the worker counts it read once it is shown.
  const [unreadAtOpen] = useState(unread);
  const opened = useRef(false);
  /// The newest message read, where those after it weren't all held.
  const [readTo, setReadTo] = useState<number | null>(null);
  const others = (m: ChatMessage) => m.sender !== me && !m.reaction && !m.edit && !m.deleted && !m.was?.read && !blocked.has(m.sender);
  const markNew = (from: number) => {
    const id = messages.find((s) => s.message.id >= from && others(s.message))?.message.id;
    if (id === undefined) return;
    setNewFrom(id);
    if (!focus) list.current?.reveal(id, "third");
  };
  useLayoutEffect(() => {
    if (opened.current || messages.length === 0) return;
    opened.current = true;
    if (forum) return;
    let left = unreadAtOpen;
    for (let i = pages.length - 1; i >= 0 && left > 0; i--) {
      if (!others(pages[i])) continue;
      left -= 1;
      if (left === 0) markNew(pages[i].id);
    }
    if (left === 0 || root) return;
    // They go further back than what is held.
    quietly(
      client.request<number | null>({ op: "lastRead", ...place }).then(async (id) => {
        if (id !== null && (await client.request<boolean>({ op: "showFrom", ...place, id }))) setReadTo(id);
      }),
    );
  }, [messages.length]);
  /// A forum marks each post written in since.
  const [forumRead, setForumRead] = useState<number | null>(null);
  useEffect(() => {
    if (forum) quietly(client.request<number | null>({ op: "lastRead", ...place }).then(setForumRead));
  }, [forum]);
  useLayoutEffect(() => {
    if (readTo === null || !messages.some((m) => m.message.id > readTo)) return;
    markNew(readTo + 1);
    setReadTo(null);
  }, [messages, readTo]);

  useEffect(() => {
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const escape = event.key === "Escape" && !event.altKey && !event.ctrlKey && !event.metaKey;
      const find = (event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "f";
      // Looked for last: that goes through the page, and not at every letter.
      if ((!escape && !find) || document.querySelector("dialog[open]")) return;
      // Esc, as in other chat apps: done with what's new here.
      if (escape) {
        setNewFrom(null);
        list.current?.toEnd();
      }
      // Most of a conversation isn't on the page for the browser to find;
      // pressed again, in the search, it is the browser's.
      if (find && onSearch) {
        event.preventDefault();
        onSearch();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [onSearch]);

  // -- Writing --------------------------------------------------------------------------------

  function send(w: Written) {
    play("messageOut");
    const key = crypto.randomUUID();
    const ref = w.replyTo?.ref;
    const replyTo = ref ? { id: w.replyTo!.id, ref } : undefined;
    const thread = root ? refOf(root) : null;
    list.current?.toEnd();
    hand({
      where,
      pending: {
        key,
        channel: channel.id,
        ...(root ? { thread: numberOf(root) } : {}),
        ...(w.title ? { title: w.title } : {}),
        text: w.text,
        at: Math.floor(Date.now() / 1000),
        files: w.files.map((f) => ({ name: f.name, type: f.type, size: f.size, ...(f.room ? { room: f.room } : {}) })),
        ...(replyTo ? { replyTo: replyTo.id } : {}),
        emoji: w.emoji,
        previews: w.previews,
        failed: false,
      },
      request: {
        op: "send",
        key,
        ...place,
        draft: w.draft,
        text: w.text,
        files: w.files.map((f) => f.id),
        ...(thread ? { thread } : {}),
        ...(w.title ? { title: w.title } : {}),
        ...(replyTo ? { replyTo } : {}),
        ...(w.emoji.length ? { emoji: w.emoji } : {}),
        ...(w.previews.length ? { previews: w.previews } : {}),
      },
      adding: w.adding,
    });
  }

  /// Puts a message back in the field it was written in, with those of its
  /// files that are here still.
  function backInField(p: PendingMessage, back: TakenBack & { adding?: Adding[] }) {
    const to = all.find((m) => m.id === p.replyTo);
    const words: Draft = {
      text: p.text,
      ...(p.title ? { title: p.title } : {}),
      ...(to ? { replyTo: answered(to) } : {}),
      ...(back.files.length < p.files.length ? { files: p.files.length } : {}),
    };
    if (composer.current) return composer.current.write(words, back);
    // The person went to another channel meanwhile.
    const at = draftKey(where, channel.id, rootId);
    const { draft, lost } = backTo(keptDraft(at), words);
    keepDraft(at, draft);
    if (lost) say(ANSWERS_ANOTHER);
    // The field there begins as its files say.
    if (back.files.length > 0) orSay(client.request({ op: "cleanUploads", ids: back.files, clean: true }));
    for (const f of back.adding ?? []) f.clean = true;
  }

  function react(m: Shown, emoji: string, custom: CustomEmoji | undefined, remove: boolean) {
    if (!m.message.ref) return;
    orSay(
      client.request({
        op: "react",
        ...place,
        target: m.message.id,
        targetRef: m.message.ref,
        emoji,
        ...(custom ? { custom } : {}),
        remove,
        ...(m.message.thread ? { thread: m.message.thread } : {}),
      }),
    );
  }

  /// Its editor stays open, with the words, until the edit is taken.
  async function saveEdit(m: Shown, text: string, previews: LinkPreview[]) {
    const ref = m.message.ref;
    if (ref && text !== m.text) {
      // Emoji the message already carried stay usable in its new text.
      const custom = library();
      const usable = [...m.emoji.filter((e) => !custom.some((c) => c.name === e.name)), ...custom];
      await client.request({
        op: "edit",
        ...place,
        target: m.message.id,
        targetRef: ref,
        text,
        emoji: named(text, usable),
        previews,
        ...(m.message.thread ? { thread: m.message.thread } : {}),
      });
    } else if (m.message.unsaved) dropEdit(m.message);
  }

  function dropEdit(m: ChatMessage) {
    orSay(client.request({ op: "dropEdit", ...place, id: m.id }));
  }

  function editLast(): boolean {
    const mine = messages.findLast((m) => m.message.sender === me && ownWords(m.message) && m.text && m.message.ref && !m.message.call);
    if (!mine) return false;
    setEditing(rowKey(mine.message));
    list.current?.reveal(mine.message.id, "least");
    return true;
  }

  // Rows hold functions that call the newest of these, through one object
  // that stays the same.
  const latest = useRef<RowActions>(null!);
  latest.current = {
    react,
    reply: (m) => composer.current?.reply(m),
    openThread: (id) => {
      setShowPins(false);
      community?.onThread(id);
    },
    edit: setEditing,
    stopEdit: (key, byItself) => {
      // Another message may be the one edited now.
      setEditing((was) => (was === key ? null : was));
      if (!byItself) composer.current?.focus();
    },
    typed: () => {},
    saveEdit,
    dropEdit,
    pin,
    report: (m, name) => openReport?.(m.current, name),
    remove: (m, name, how) =>
      orSay(how === "moderate" ? deleteMessage(m.message, name) : takeBack(client, m.message, where, how === "here")),
    keep: (id) => letBe(where, id),
    person: (id) => onPerson?.(id),
    jump: goTo,
    openPicture: setPicture,
    retry: async (key) => {
      const mine = ownOf(key);
      const row = pending.find((p) => p.key === key);
      if (row?.unsure && !(await sendTwice())) return;
      const lost = row?.filesGone && row;
      if (lost) {
        const to = all.find((m) => m.id === lost.replyTo);
        composer.current?.write({
          text: lost.text,
          ...(lost.title ? { title: lost.title } : {}),
          ...(to ? { replyTo: answered(to) } : {}),
        });
        actions.discard(key);
      } else if (mine) hand(mine);
      else orSay(client.request({ op: "sendAgain", key, conversation }));
    },
    takeBack: (key) => {
      const row = pending.find((p) => p.key === key);
      if (!row) return;
      const mine = ownOf(key);
      if (mine?.pending.waits) {
        forget(key);
        backInField(row, { files: mine.request.files ?? [], adding: mine.adding });
      } else orSay(client.request<TakenBack>({ op: "takeBack", key, clean: composer.current?.cleans() ?? true, conversation }).then((back) => backInField(row, back)));
    },
    asIs: (key, files) => orSay(client.request({ op: "sendAsIs", key, files })),
    discard: (key) => {
      forget(key);
      orSay(client.request({ op: "discard", key, conversation }));
    },
    hold: () => {},
    tools: () => {},
  };
  const actions = useMemo(() => {
    const call = (name: keyof RowActions) => (...args: unknown[]) =>
      (latest.current[name] as (...a: unknown[]) => void)(...args);
    return Object.fromEntries(Object.keys(latest.current).map((n) => [n, call(n as keyof RowActions)])) as unknown as RowActions;
  }, []);
  const mayThread = threaded && !root && !readOnly;
  const people = !!onPerson;
  const canDelete = channel.canManageMessages;
  const stillThere = canDelete && !conversation ? screen.view?.stillThere : undefined;
  const common = useMemo<Common>(
    () => ({
      members,
      roles: roleById,
      webhooks,
      where,
      me,
      online,
      maySend,
      canDelete,
      stillThere,
      takesBack: true,
      reportAs,
      threads: mayThread,
      pins: mayPin,
      people,
      pinned: threaded ? pinnedIds : undefined,
      counts,
      blocked,
      actions,
    }),
    [blocked, members, roleById, webhooks, where, me, online, maySend, canDelete, stillThere, reportAs, mayThread, mayPin, people, threaded, pinnedIds, counts, actions],
  );

  // A file dragged anywhere over the window can be dropped here.
  const [dragging, setDragging] = useState(false);
  useEffect(() => {
    if (!mayAttach) return;
    let timer = 0;
    const none = (e: globalThis.DragEvent) => !e.dataTransfer?.types.includes("Files") || !!document.querySelector("dialog[open]");
    const over = (e: globalThis.DragEvent) => {
      if (none(e)) return;
      e.preventDefault();
      setDragging(true);
      // The browser says it every moment it goes on, and not when it ends.
      clearTimeout(timer);
      timer = window.setTimeout(() => setDragging(false), 400);
    };
    const drop = (e: globalThis.DragEvent) => {
      if (none(e)) return;
      e.preventDefault();
      clearTimeout(timer);
      setDragging(false);
      composer.current?.attach([...e.dataTransfer!.files]);
    };
    addEventListener("dragover", over);
    addEventListener("drop", drop);
    return () => {
      clearTimeout(timer);
      removeEventListener("dragover", over);
      removeEventListener("drop", drop);
    };
  }, [mayAttach]);

  const here = title ?? (isUnread(channel.name) ? "this channel" : `#${channel.name}`);
  const pinCommon = { ...common, maySend: false, canDelete: false, stillThere: undefined, takesBack: false, threads: threaded && !readOnly, people: false, pins: false, pinned: undefined, blocked: undefined };

  const lock = (
    <span className="lock" title="End-to-end encrypted">
      <LockIcon size={16} />
      <span className="header-word">Encrypted</span>
    </span>
  );

  return (
    <>
      <header className="channel-header">
        <div className="channel-lead">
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
                <h1>
                  <span className="sigil" aria-hidden="true">
                    <ThreadIcon size={20} />
                  </span>
                  <span className="channel-name">
                    {blocked.has(root.sender) && root.webhook == null ? "Blocked post" : messages[0]?.held && !channel.canManageMessages ? "Hidden post" : root.title || "Thread"}
                  </span>
                </h1>
                <p className="muted">in #{channel.name}</p>
                {lock}
              </div>
            </>
          ) : (
            <>
              <BackButton label={backLabel} onClick={onBack} />
              <div className="channel-title">
                <h1>
                  {!title && (
                    <span className="sigil" aria-hidden="true">
                      {channel.forum ? <ForumIcon size={20} /> : <HashIcon size={20} />}
                    </span>
                  )}
                  <span className="channel-name">
                    <NameHere name={title ?? channel.name} />
                  </span>
                  {peer && <VerifiedBadge identity={peer.identity} contacts={peer.contacts} />}
                </h1>
                {peer && <PeerStatus member={peer.member} known={peer.known} />}
                {channel.topic && <p className="muted">{channel.topic}</p>}
                {bots.length > 0 && (
                  <span className="channel-bots" title="Bots that can read this channel">
                    <span className="badge">Bot</span>
                    {bots.map((b) => label(b)).join(", ")}
                  </span>
                )}
                {lock}
              </div>
            </>
          )}
        </div>
        <div className="channel-tools">
          {community && !root && (
            <button
              type="button"
              className="icon-button"
              onClick={() => setShowPins(true)}
              title="Pinned messages"
            >
              <PinIcon size={20} />
              <span className="visually-hidden">Pinned messages </span>
              {pins.length > 0 && <span className="count">{pins.length}</span>}
            </button>
          )}
          {onSearch && (
            <button className="icon-button" onClick={onSearch} aria-label="Search messages" title="Search messages">
              <SearchIcon size={20} />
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
              <ShieldCheckIcon size={20} />
            </button>
          )}
          {onDetails && (
            <button className="icon-button" onClick={onDetails} aria-label="Group details" title="Group details">
              <UsersIcon size={20} />
            </button>
          )}
          {onTimer && (
            <button className="icon-button" onClick={onTimer} aria-label="Conversation details" title="Conversation details">
              <EllipsisIcon size={20} />
            </button>
          )}
          {bell && <PlaceBell target={bell} />}
          {conversation && readOnly !== "removed" && readOnly !== "waiting" && readOnly !== "refused" && readOnly !== "blocked" && <CallButton place={callPlace} where={conversation} channel={channel.id} call={call ?? null} />}
          {onMembers && (
            <button className="icon-button narrow-only" onClick={onMembers} aria-label="Members" title="Members">
              <UsersIcon size={20} />
            </button>
          )}
        </div>
      </header>
      {banners}
      {forum && community ? (
        <Posts
          forum={channelKey}
          name={title ?? channel.name}
          messages={messages}
          changed={pages}
          pending={pending}
          span={posts}
          online={online}
          held={waitsHere}
          unanswered={unanswered}
          actions={actions}
          folding={folding}
          me={me}
          readTo={forumRead}
          nameOf={(m) => label(members.get(m.sender))}
          relayed={(m) => webhookName(m, webhooks)}
          isBlocked={(m) => blocked.has(m.sender) && m.webhook == null}
          reveal={canDelete}
          undone={(m) => !!stillThereOf(stillThere, m)}
          ready={ready}
          empty={nothingHere(`No posts in ${channel.name} yet. Start one below.`)}
          onOpen={community.onThread}
          onMore={() => client.request({ op: "earlier", ...place, around: { from: 0, to: 0 } })}
        />
      ) : (
        <CallBack value={callPlace}>
          <MentionOptions value={options}>
            <Messages
              ref={list}
              entries={entries}
              common={common}
              label={`Messages in ${title ?? channel.name}`}
              thread={notes}
              span={span}
              perRow={root ? 1 : Math.max(1, pages.length / Math.max(1, messages.length))}
              newFrom={newFrom}
              focused={focused}
              editing={editing}
              empty={
                <div className="empty">
                  {threadGone ? THREAD_GONE : rootId !== null ? THREAD_OPENS : nothingHere(`This is the start of ${peer ? `your conversation with ${here}` : here}. Say hello!`)}
                </div>
              }
              onAsk={ask}
              onFar={(rank) => client.request<number | null>({ op: "showAt", ...place, thread, rank })}
              onLatest={onLatest}
              onWrite={() => composer.current?.focus()}
              onKeep={(text) => {
                if (text === null) return say("The message you were editing disappears after a time, so your change isn't kept.");
                if (!composer.current) return;
                composer.current.keep(text);
                say("The message you were editing is no longer here. What you wrote is in the message field.");
              }}
              onOpenBlocked={openBlocked}
            />
          </MentionOptions>
        </CallBack>
      )}
      {dragging && (
        <div className="drop-here">
          <p>Drop to add to {here}</p>
        </div>
      )}
      {picture && (
        <Viewer
          at={picture}
          opened={shownAll.find((s) => s.message.id === picture.message)}
          messages={messages.filter((s) => !hidden(s.message))}
          nameOf={(m) => webhookName(m, webhooks) ?? label(members.get(m.sender))}
          where={where}
          onClose={() => setPicture(null)}
        />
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
      <OpenedNotice client={client} channel={channel} me={me} nameOf={(id) => label(members.get(id))} onAccess={onAccess} onRemove={onRemove} />
      {!channel.opened && !readOnly && (
        <OwnerAwayNotice client={client} conversation={conversation} channel={channel} community={screen.view?.community ?? null} />
      )}
      <Told notice={screen.notice} />
      {messages.length + pending.length > 0 && (ready ? screen.lacking.includes(channel.id) : channel.id in screen.awaits) && (
        <p className="timer-line muted" role="status">
          {ready ? EARLIER : settingUp}
        </p>
      )}
      <TimerLine place={screen} />
      <NoticeWhileWriting />
      <MentionOptions value={options}>
        <Part what="the message field">
          <Composer
            ref={composer}
            channel={channel.id}
            where={where}
            conversation={conversation}
            root={rootId}
            forum={forum}
            files={files}
            commands={commands}
            maySend={maySend}
            mayAttach={mayAttach}
            wait={slowWait}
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
                : readOnly === "blocked"
                  ? `You blocked ${title}`
                : readOnly === "gone"
                  ? "Its server is gone"
                  : readOnly === "reading"
                    ? "Its server can't be reached"
                    : held
                      ? "Paused: read the notice above"
                      : threadGone
                        ? "You can't reply here any more"
                        : rootId !== null && !found?.hash
                          ? THREAD_OPENS
                      : channel.canSend
                        ? `Message ${here}`
                        : heldBack === "approval"
                          ? "Waiting for a moderator"
                          : heldBack === "wait" && verifyWait > 0
                            ? `You can send here in ${Math.ceil(verifyWait / 60)} minute${Math.ceil(verifyWait / 60) === 1 ? "" : "s"}.`
                            : "You can't send messages here"
            }
            label={root ? "Reply in thread" : forum ? "New post" : `Message ${here}`}
            nameOf={(m) => webhookName(m, webhooks) ?? label(members.get(m.sender))}
            onSend={send}
            onCommand={(c, args) => {
              list.current?.toEnd();
              play("messageOut");
              return client.request({ op: "command", community: where, channel: channel.id, bot: c.bot, name: c.name, args });
            }}
            onEditLast={editLast}
          />
        </Part>
      </MentionOptions>
      {showPins && community && (
        <Dialog title={`Pinned in #${channel.name}`} onClose={() => setShowPins(false)}>
          {pins.length === 0 ? (
            <p className="muted">Nothing is pinned here yet.</p>
          ) : (
            <ul className="pins" aria-label="Pinned messages">
              {pins.map((p) => {
                const found = pinned(p, all);
                const m = found === null || found === "changed" ? found : (shownAll.find((x) => x.message === found && !x.gone) ?? null);
                if (found !== null && found !== "changed" && found.deleted && !mayPin) return null;
                return (
                  <li key={p.id}>
                    {m === null ? (
                      <p className="muted">
                        {found
                          ? found !== "changed" && found.disappeared
                            ? DISAPPEARED
                            : "Message deleted"
                          : online && ready
                          ? "This message isn't here any more."
                          : "This message isn't on this device. It shows once you're connected."}
                      </p>
                    ) : m === "changed" ? (
                      <Notice kind="warning" still>This pinned message doesn't match the message the server now has under its id.</Notice>
                    ) : m.message.webhook == null && blocked.has(m.message.sender) ? (
                      <p className="muted">A message from someone you blocked.</p>
                    ) : (
                      <Row what={`pinned message ${p.id}`} reset={m}>
                        <LoneMessage shown={m} common={pinCommon} />
                      </Row>
                    )}
                    <div className="actions">
                      {mayPin && (
                        <button type="button" onClick={() => unpin(p.id)}>
                          Unpin
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={m === null}
                        onClick={() => {
                          setShowPins(false);
                          goTo(pinnedNow(p));
                        }}
                      >
                        Show in channel
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </Dialog>
      )}
      {heldBack === "approval" && !channel.canSend && (
        <p className="slowmode muted">You can read now, and write once a moderator approves you. They can see that you're waiting.</p>
      )}
      {maySend && channel.slowmode > 0 && (
        <p className="slowmode muted" role="status">
          {ahead
            ? "Slow mode: your next message goes once those before it have gone."
            : slowWait > 0
            ? `Slow mode: your next message goes in ${slowmodeText(slowWait)}.`
            : `Slow mode is on: one message every ${slowmodeText(channel.slowmode)}.`}
        </p>
      )}
    </>
  );
}

const THREAD_GONE = "This thread's first message isn't here any more.";
const THREAD_OPENS = "Opening the thread…";
const NO_MESSAGES: ChatMessage[] = [];
const shownId = (s: Shown) => s.message.id;
const NONE_UNHIDDEN: ReadonlySet<string> = new Set();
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

async function deleteMessage(m: ChatMessage, sender: string) {
  if (!(await ask(deleting(sender)))) return;
  await act(client, { kind: "deleteMessage", channel: m.channel, id: m.id, ...(m.ref ? { ref: m.ref } : {}) });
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
  banners,
  moveWaits,
}: {
  conversation: NonNullable<HomeScreen["conversation"]>;
  banners: React.ReactNode;
  /// Why moves under way wait, by the server each goes to.
  moveWaits: Record<string, string>;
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
  useIncomingSound(conversation.key, conversation.messages, conversation.view, channel?.id ?? null);
  const [searching, setSearching] = useState(false);
  const onSearch = useCallback(() => setSearching(true), []);
  const [details, setDetails] = useState(false);
  const [focus, setFocus] = useState<Focus | null>(null);
  useViewing(conversation.key, channel?.id ?? null);
  useWantedChannel(conversation.key, (channel, id) => id !== undefined && setFocus({ channel, id }));
  if (!community || !channel) {
    return (
      <>
        {banners}
        <Centered>
          <BackButton label="Conversations" onClick={onBack} />
          {conversation.joining !== "refused" && (
            <p className="muted">
              {conversation.connection === "online" ? "Setting up the conversation…" : "Connecting…"}
            </p>
          )}
          <Told notice={conversation.notice} />
        </Centered>
      </>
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
              : conversation.blocked
                ? "blocked"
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
      calls={conversation.kind}
      call={call}
      onBack={onBack}
      backLabel="Conversations"
      banners={banners}
      onSearch={onSearch}
      onDetails={conversation.kind === "group" ? () => setDetails(true) : undefined}
      onTimer={conversation.kind === "direct" ? () => setDetails(true) : undefined}
      focus={focus}
      unread={unread}
      peer={
        other
          ? { identity: other.id, name: conversation.name, contacts, keyChange: conversation.keyChange, member: other, known: conversation.connection === "online" }
          : null
      }
    />
    <DialogPart
      reset={`${conversation.key}:${searching}:${details}`}
      onClose={() => {
        setSearching(false);
        setDetails(false);
      }}
    >
      {searching && (
        <SearchDialog
          scope={conversation.name}
          conversation={conversation.key}
          onPick={(hit) => {
            setSearching(false);
            goToMessage(client, null, hit);
          }}
          onClose={() => setSearching(false)}
        />
      )}
      {details && conversation.kind === "direct" && (
        <TimerDialog key={conversation.key} client={client} conversation={conversation} onClose={() => setDetails(false)}>
          <ConversationServer conversation={conversation} waits={moveWaits} />
          <Away community={community} />
        </TimerDialog>
      )}
      {details && conversation.kind === "group" && (
        <GroupDetails
          key={conversation.key}
          group={conversation}
          community={community}
          friends={friends}
          waits={moveWaits}
          onClose={() => setDetails(false)}
        />
      )}
    </DialogPart>
    </>
  );
}

/// Whether nobody in charge was seen lately, in the details of a group or chat.
function Away({ community }: { community: Community }) {
  const says = awayLately(community);
  return (
    says && (
      <div className="stack apart">
        <Setting name="Not seen lately" about={says} />
      </div>
    )
  );
}

/// A group's name and the people in it: anyone in it may rename it, add
/// friends and leave; its owner may take people out.
function GroupDetails({
  group,
  community,
  friends,
  waits,
  onClose,
}: {
  group: NonNullable<HomeScreen["conversation"]>;
  community: Community;
  friends: HomeScreen["friends"];
  /// Why moves under way wait, by the server each goes to.
  waits: Record<string, string>;
  onClose: () => void;
}) {
  // What was typed and not yet saved; the field follows the name otherwise.
  const [draft, setDraft] = useState<string | null>(null);
  const name = draft ?? group.name;
  const [adding, setAdding] = useState(false);
  const [added, setAdded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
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
  const remove = (
    id: string,
    name: string,
    question = { title: `Remove ${name} from ${group.name}?`, about: "You can add them again later." },
  ) => (
    <button
      type="button"
      disabled={busy}
      aria-label={`Remove ${name}`}
      onClick={async () => {
        if (await ask({ ...question, act: "Remove" })) run({ op: "removeFromGroup", key: group.key, member: id });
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
    <Dialog title="Group details" onClose={onClose} start="dialog">
      <div className="stack">
        {!fixed && <GroupNameUnread client={client} group={group} community={community} />}
        {can(community.permissions, P.manageServer) && !fixed && (community.nameAnewAt ?? null) === null ? (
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
          <Notice kind="error">{error}</Notice>
        )}
        <section className="stack" aria-labelledby="group-people">
          <h3 className="dialog-section" id="group-people">{plural(community.members.length, "member")}</h3>
          <ul className="group-people">
            {community.members.map((m) => (
              <li key={m.id}>
                <Avatar name={label(m)} of={m.address} />
                <span>
                  <strong>
                    <NameInList of={m} />
                  </strong>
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
                <Avatar name={f.name} of={f.address} />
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
                      {
                        title: `Take back this invite to ${group.name}?`,
                        about: "They can't join then. To add them later, be their friend first.",
                      },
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
            <ConversationTimer client={client} conversation={group} />
          </div>
        )}
        <ConversationServer conversation={group} waits={waits} />
        <Away community={community} />
        {!fixed && (
          <div className="stack apart">
            <Setting name="Leave group" about="It comes off your list, and the messages your devices kept are deleted.">
              <button
                type="button"
                className="danger"
                disabled={busy}
                aria-label="Leave group"
                onClick={async () => {
                  const yes = await ask({
                    title: `Leave ${group.name}?`,
                    about: "The messages your devices kept of it are deleted.",
                    act: "Leave",
                  });
                  if (!yes) return;
                  // A call goes on if leaving is refused.
                  run({ op: "leaveGroup", key: group.key }, () => {
                    if (calls.snapshot().call?.where === group.key) void calls.leave();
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
          <Notice kind="error">{error}</Notice>
        )}
        <FormEnd action="Add to group" disabled={busy || chosen.length === 0} onCancel={onClose} />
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
          <Notice kind="error">{error}</Notice>
        )}
        <FormEnd action="Start group" disabled={busy || chosen.length === 0 || !name.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
