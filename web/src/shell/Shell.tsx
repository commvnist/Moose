// The signed-in app: the rail of servers and what is beside it.

import { useEffect, useRef, useState } from "react";
import { KeyTaken, ListsFrom, NewSignIns, NoPassword, PasskeysChanged, PasswordChanged, PasswordWaiting, useLockLeft } from "../AccountNotices";
import { calls, useCallSounds, useInCall } from "../calls/live";
import { Ringing } from "../calls/Ringing";
import { useMuteKey, useTalkKey } from "../callHotkeys";
import { Keyboard } from "../Keyboard";
import { lacksNames } from "../shared/names";
import { client } from "../session";
import { ErrorBoundary, Part, type Retry } from "../ErrorBoundary";
import { useToday } from "../ui/today";
import { orSay, quietly } from "../ui/Notice";
import { NeedsOwner } from "../NeedsOwner";
import { NoticeBar, NoticeDialogs } from "../NoticeBar";
import { RecoveryNotices } from "../RecoveryNotices";
import { HelperNotices } from "../HelpFromFriends";
import { StrictLock, useStrict } from "../Stricter";
import { EditsWithout, MachineNotices, useChangeLost } from "../MachineNotices";
import { PlaceMenu } from "../PlaceMenu";
import { useRestartable } from "../restart";
import { OwnSettings } from "../Settings";
import { LinkDevice } from "../devices";
import { LOCK_CHANGED } from "../settingsState";
import { LastSight } from "../Setup";
import { keyHere } from "../recovery";
import { KeyDoubtNotices, openedLink } from "../KeyDoubts";
import { invitedTo } from "../shared/links";
import { platform } from "../platform";
import { NotificationOffer } from "../notify";
import type { LockState, Screen } from "../shared/protocol";
import { forgetLink } from "../entry/route";
import { INPUTS } from "../inputs";
import { Chat } from "../conversation/Chat";
import { useUnreadSound } from "../conversation/arrivals";
import { Home } from "../home/Home";
import { ServerRail } from "./ServerRail";
import { AddServer, JoinDialog } from "./AddServer";
import { MoveNotices } from "./MoveNotices";
import { useRenamed, AccountWarning } from "./AccountWarning";

/// Locks a locked device again after its chosen time without input, by
/// reloading into the unlock screen, and after `AWAY_MINUTES` at most where the
/// person chose that for all devices; never during a call, and the time counts
/// from its end. What is done in the Android app's window for a move, which
/// lies over this page, counts as input here.
const AWAY_MINUTES = 5;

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

/// The server rail beside the shown server's community, and a join the
/// page was opened for.
export function Shell({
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
