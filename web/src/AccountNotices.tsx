// What someone did to the account, told on every other device still signed
// in until that device answers: whoever learned the password could have
// done it.

import { useEffect, useState } from "react";
import { APP } from "./shared/name";
import { full, sentence, when } from "./shared/dates";
import { localSettings } from "./localSettings";
import { useNoPasskeys } from "./noPasskeys";
import { useNotice } from "./notices";
import type { HomeScreen, Screen } from "./shared/protocol";
import { client } from "./session";
import { ChangeKeys } from "./changeKeys";
import { openSettings, useRun } from "./settingsState";
import { ShutOut } from "./ShutOut";
import { ChangePassword } from "./SignIn";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { PASSWORD_LATER } from "./shared/storageNames";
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
          Your account code changed with it. Not you? Change your keys: that signs out every other device and ends that password. You need your recovery key. Without
          it, remove every device you don't know under Settings › Privacy and security.
        </span>
      ),
      actions: [
        { label: "It was me", run: () => seen(change.ids) },
        { label: "Change keys…", dialog: (close) => <ChangeKeys onClose={close} /> },
      ],
    },
  );
  return null;
}

const DAY_MS = 24 * 3600 * 1000;
const inOne = new Intl.ListFormat("en");

/// Somebody else may be using the account's key in a community: only the person
/// can end that. Two notices, as a change of keys doesn't reach every one.
export function KeyTaken({ places }: { places: Screen["keyTakenIn"] }) {
  const inThose = (stays: boolean) => inOne.format(places.filter((p) => p.stays === stays).map((p) => p.name));
  const [changes, stays] = [inThose(false), inThose(true)];
  const what = (where: string) => (
    <>
      <strong>Somebody else may be using your key in {where}.</strong> They could write there as you, and others may see that it isn't certain who you
      are.
    </>
  );
  useNotice(
    !!changes && {
      id: "key-taken",
      level: "act",
      name: "Somebody else may be using your key",
      text: (
        <>
          {what(changes)} Change your keys to end it: you get a new one and keep your roles. You need your recovery key.
        </>
      ),
      actions: [{ label: "Change keys…", dialog: (close) => <ChangeKeys onClose={close} /> }],
      later: () => DAY_MS,
    },
  );
  useNotice(
    !!stays && {
      id: "key-taken:stays",
      level: "act",
      name: "Somebody else may be using your key",
      text: (
        <>
          {what(stays)} Changing your keys doesn't replace this one. To get a new one, leave and join again with a new invite. Your roles have to be given
          to you again.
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

/// When the person last put off setting a password, on this device (Unix ms).
const putOff = localSettings<{ at: number }>(PASSWORD_LATER, (saved) => {
  const at = (saved as { at?: unknown } | null)?.at;
  return { at: typeof at === "number" ? at : 0 };
});
const LATER_MS = 30 * 24 * 3600 * 1000;

/// Told in the apps, where they can't use passkeys, so that the end of a sign-in
/// there leaves only another signed-in device or the recovery key.
export function NoPassword({ home }: { home: HomeScreen }) {
  const { at } = putOff.use();
  const noPasskeys = useNoPasskeys();
  useNotice(
    noPasskeys &&
      home.noPassword === true &&
      Date.now() - at > LATER_MS && {
        id: "no-password",
        level: "ask",
        name: "You have no password",
        text: (
          <>
            <strong>Set a password to stay able to sign in here.</strong> You sign in with a passkey, which this app can't use.
            Your sign-in here ends after 180 days without opening the app, or when another device removes this one.
          </>
        ),
        actions: [
          { label: "Not now", run: () => putOff.set({ at: Date.now() }) },
          { label: "Set a password…", dialog: (close) => <ChangePassword home={home} onClose={close} /> },
        ],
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
export function NewSignIns({ home, keyHere }: { home: HomeScreen; keyHere: boolean }) {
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
        { label: "No", dialog: (close) => <NotMe ids={change.ids} home={home} keyHere={keyHere} onClose={close} /> },
      ],
    },
  );
  return null;
}

/// A new password that somebody asked for without the old one: it waits so
/// that any device can object.
export function PasswordWaiting({ home }: { home: HomeScreen }) {
  const waiting = home.passwordWaiting;
  const due = waiting && full(waiting.due);
  const cancel = () =>
    client.request({ op: "cancelPassword" }).then(
      () => say(waiting?.mine ? "Your password stays as it was." : "The new password was cancelled. Your old one stays."),
      (e: Error) => say(e.message),
    );
  useNotice(
    waiting &&
      (waiting.mine
        ? {
            // Each request by itself: putting off one says nothing of the next.
            id: `password-reset:${waiting.at}`,
            level: "ask",
            name: "Your new password",
            text: (
              <>
                <strong>A new password was asked for on this device.</strong> It counts from {due} on, and your account code changes then. Until then your old password still works,
                and any of your devices can cancel this. Not you? Cancel it.
              </>
            ),
            actions: [{ label: "Cancel it", run: cancel }],
            // Someone who held this device for a moment may have pressed it.
            later: (times) => (times ? 24 : 1) * 3600 * 1000,
          }
        : {
            id: `password-reset:${waiting.at}`,
            level: "act",
            name: "Someone asked for a new password",
            text: (
              <>
                <strong>
                  {waiting.device ? (
                    <>
                      "<bdi>{waiting.device}</bdi>"
                    </>
                  ) : (
                    "A device"
                  )}{" "}
                  asked for a new password for your account.
                </strong>{" "}
                It counts from {due} on, and changes your account code too. If that wasn't you, cancel it and remove that device.
              </>
            ),
            actions: [
              { label: "Cancel it", run: cancel },
              { label: "Remove a device…", run: () => openSettings("devices") },
            ],
            later: () => 12 * 3600 * 1000,
          }),
  );
  return null;
}

/// A passkey another device added or removed.
export function PasskeysChanged({ home }: { home: HomeScreen }) {
  const added = home.passkeyAdded;
  const change = added ?? home.passkeyRemoved;
  useNotice(
    change && {
      id: added ? "passkey-added" : "passkey-removed",
      level: "ask",
      name: added ? "New passkey" : "Passkey removed",
      text: (
        <span title={full(change.at)}>
          <strong>{sentence(`A passkey was ${added ? "added to" : "removed from"} your account ${when(change.at)}`)}</strong>{" "}
          {change.device && (
            <>
              By the device that calls itself "<bdi>{change.device}</bdi>".{" "}
            </>
          )}
          {added && "“No” gives your account new keys. You can also only remove the passkey, in Settings › Privacy and security. "}
          Was this you?
        </span>
      ),
      actions: [
        { label: "Yes", run: () => seen(change.ids) },
        // New keys end every passkey, and sign out every other device.
        { label: "No", dialog: (close) => <ChangeKeys onChanged={() => void seen(change.ids)} onClose={close} /> },
      ],
    },
  );
  return null;
}

/// Signs out what the notices `ids` tell of, then says what is left to do.
/// Closed before that, the question stands as before.
function NotMe({ ids, home, keyHere, onClose }: { ids: number[]; home: HomeScreen; keyHere: boolean; onClose: () => void }) {
  const [out, setOut] = useState<"now" | "before" | null>(null);
  const { busy, error, run } = useRun();
  const signOut = () =>
    run(async () => {
      setOut((await client.request<boolean>({ op: "notMine", ids })) ? "now" : "before");
    });
  useEffect(() => void signOut(), []);
  if (out) return <ShutOut before={out === "before"} home={home} keyHere={keyHere} onDone={() => void seen(ids)} onClose={onClose} />;
  return (
    <Dialog title="Signing it out" onClose={onClose}>
      <div className="stack">
        {error ? <Notice kind="error">{error}</Notice> : <p>One moment…</p>}
        <FormEnd action="Try again" busy={busy && "Signing it out…"} onAction={() => void signOut()} />
      </div>
    </Dialog>
  );
}
