// What someone did to the account, told on every other device still signed
// in until that device answers: whoever learned the password could have
// done it.

import { useEffect, useState } from "react";
import { APP } from "./shared/name";
import { full, sentence, when } from "./shared/dates";
import { useNotice } from "./notices";
import type { HomeScreen, NotMine, Screen } from "./shared/protocol";
import { client } from "./session";
import { ShowAccountCode } from "./AccountCode";
import { Renew } from "./renew";
import { openSettings, useRun } from "./settingsState";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";

const seen = (ids: number[]) =>
  client.request({ op: "noticesSeen", ids }).catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));

/// Over the whole app, so a phone shows it whichever page is open.
export function PasswordChanged({ home }: { home: HomeScreen }) {
  const change = home.passwordChanged;
  const done = change?.device ? "" : change?.device === null ? " by a device that isn't on your list" : " by a device with no name";
  const often = change && change.ids.length > 1 ? ` ${change.ids.length} times, the last` : "";
  useNotice(
    change && {
      id: "password-changed",
      level: "act",
      name: "Your password was changed",
      text: (
        <span title={full(change.at)}>
          <strong>{sentence(`Your password was changed${often} ${when(change.at)}${done}`)}</strong>{" "}
          {change.device && (
            <>
              The device that did it calls itself "<bdi>{change.device}</bdi>".{" "}
            </>
          )}
          Your account code changed with it. Not you? Set a new password, and tick every device you don't know: that locks them out. If your password doesn't
          work, use your recovery key for it.
        </span>
      ),
      actions: [
        { label: "It was me", run: () => seen(change.ids) },
        { label: "Set a new password…", dialog: (close) => <Renew why="stranger" home={home} onClose={close} /> },
      ],
    },
  );
  return null;
}

/// The account is to get new keys: a device left it by itself, or its server
/// was put back to a backup.
export function RenewalDue({ home }: { home: HomeScreen }) {
  const due = home.renewalDue;
  useNotice(
    due && {
      id: `renewal:${due}`,
      level: "act",
      name: due === "left" ? "A device signed out" : "Your server was put back",
      text:
        due === "left" ? (
          <>
            <strong>A device signed out.</strong> Type your password to make new keys.
          </>
        ) : (
          <>
            <strong>Your server was put back to a backup.</strong> Type your password to make new keys: until then, what you change in your lists isn't saved
            there.
          </>
        ),
      actions: [{ label: "Make new keys…", dialog: (close) => <Renew why={due} home={home} onClose={close} /> }],
      later: () => DAY_MS,
    },
  );
  return null;
}

/// The account code that a renewal made here, in place of the one that was
/// written down.
export function NewCode({ home }: { home: HomeScreen }) {
  useNotice(
    home.newCode && {
      id: "new-code",
      level: "ask",
      name: "Your new account code",
      text: "Your account has a new account code. The one you wrote down before doesn't work any more.",
      actions: [
        {
          label: "Show it…",
          dialog: (close) => (
            <Dialog title="Your new account code" onClose={close}>
              <div className="stack">
                <p>Write it down. You need it with your password to sign in where none of your devices lets you in.</p>
                <ShowAccountCode />
                <FormEnd action="I wrote it down" onAction={() => void client.request({ op: "newCodeSeen" }).then(close, (e: Error) => say(e.message))} cancel="Later" onCancel={close} />
              </div>
            </Dialog>
          ),
        },
      ],
      later: () => DAY_MS,
    },
  );
  return null;
}

const DAY_MS = 24 * 3600 * 1000;
const inOne = new Intl.ListFormat("en");

/// Somebody else may be using the account's key in a community: only the person
/// can end that.
export function KeyTaken({ places }: { places: Screen["keyTakenIn"] }) {
  useNotice(
    places.length > 0 && {
      id: "key-taken",
      level: "act",
      name: "Somebody else may be using your key",
      text: (
        <>
          <strong>Somebody else may be using your key in {inOne.format(places)}.</strong> They could write there as you, and others may see that it isn't
          certain who you are. To get a new one, leave and join again with a new invite. Your roles have to be given to you again.
        </>
      ),
      actions: [],
      later: () => DAY_MS,
    },
  );
  return null;
}

/// When the lists this device signed in with last changed, for someone to see
/// whether that is all they did.
export function ListsFrom({ at }: { at: number | null }) {
  useNotice(
    !!at && {
      id: "lists-from",
      level: "ask",
      name: "Your saved lists",
      text: (
        <span title={full(at)}>
          <strong>{sentence(`Your saved lists last changed ${when(at)}`)}</strong> If you added friends or servers, or blocked
          someone, after that, your server gave this device an older copy: open {APP} on a device you already use.
        </span>
      ),
      actions: [{ label: "OK", run: () => client.request({ op: "listsFromSeen" }) }],
    },
  );
  return null;
}

/// After a move: the lock is each server's own page's.
export function useLockLeft(left: true | undefined) {
  useNotice(
    left && {
      id: "lock-left",
      level: "ask",
      name: "This device isn't locked",
      text: (
        <>
          <strong>This device isn't locked here yet.</strong> The lock you set before your account moved didn't come along.
          Until you set it again, whoever holds this device can open {APP}.
        </>
      ),
      actions: [
        { label: "Not now", run: () => client.request({ op: "lockLeftSeen" }) },
        { label: "Lock this device…", run: () => openSettings("device") },
      ],
    },
  );
}

/// A sign-in from elsewhere, or a device linked by another one: the question
/// stands until it is answered.
export function NewSignIns({ home }: { home: HomeScreen }) {
  const change = home.newSignIns;
  const often = change && change.ids.length > 1 ? ` ${change.ids.length} times, the last` : "";
  useNotice(
    change && {
      id: "new-sign-in",
      level: "ask",
      name: "New sign-in",
      text: (
        <span title={full(change.at)}>
          <strong>{sentence(`Your account was signed in to on another device${often} ${when(change.at)}`)}</strong>{" "}
          {change.device && (
            <>
              It calls itself "<bdi>{change.device}</bdi>".{" "}
            </>
          )}
          Was this you?
        </span>
      ),
      actions: [
        { label: "Yes", run: () => seen(change.ids) },
        { label: "No", dialog: (close) => <NotMe ids={change.ids} home={home} onClose={close} /> },
      ],
    },
  );
  return null;
}

/// Ends the sign-ins that the notices `ids` tell of, then has the account
/// renewed without the devices they are of.
/// Closed before that, the question stands as before.
function NotMe({ ids, home, onClose }: { ids: number[]; home: HomeScreen; onClose: () => void }) {
  const [out, setOut] = useState<string[] | null>(null);
  const { busy, error, run } = useRun();
  const signOut = () =>
    run(async () => {
      setOut((await client.request<NotMine>({ op: "notMine", ids })).devices);
    });
  useEffect(() => void signOut(), []);
  if (out) return <Renew why="stranger" home={home} off={out} onDone={() => void seen(ids)} onClose={onClose} />;
  return (
    <Dialog title="Signing it out" onClose={onClose}>
      <div className="stack">
        {error ? <Notice kind="error">{error}</Notice> : <p>One moment…</p>}
        <FormEnd action="Try again" busy={busy && "Signing it out…"} onAction={() => void signOut()} />
      </div>
    </Dialog>
  );
}
