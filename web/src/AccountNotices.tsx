// What someone did to the account, told on every other device still signed
// in until that device answers: whoever learned the password could have
// done it.

import { useState } from "react";
import { APP } from "./name";
import { full, sentence, when } from "./dates";
import { localSettings } from "./localSettings";
import { useNoPasskeys } from "./noPasskeys";
import type { AccountChange, HomeScreen } from "./protocol";
import { useNotice } from "./notices";
import { client } from "./session";
import { ChangeKeys, openSettings } from "./Settings";
import { ChangePassword } from "./SignIn";
import { say } from "./ui/Notice";

const seen = (ids: number[]) =>
  client.request({ op: "noticesSeen", ids }).catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));

/// Over the whole app, so a phone shows it whichever page is open.
export function PasswordChanged({ change }: { change: AccountChange }) {
  const [changing, setChanging] = useState(false);
  const done = change.device ? "" : change.device === null ? " by a device that isn't on your list" : " by a device with no name";
  const often = change.ids.length > 1 ? ` ${change.ids.length} times, the last` : "";
  return (
    <div className="banner" role="region" aria-label="Your password was changed">
      <p role="status" title={full(change.at)}>
        <strong>
          {sentence(`Your password was changed${often} ${when(change.at)}${done}`)}
        </strong>{" "}
        {change.device && (
          <>
            The device that did it calls itself "<bdi>{change.device}</bdi>".{" "}
          </>
        )}
        Not you? Change your keys: that signs out every other device and ends that password. You need your recovery key.
        Without it, remove every device you don't know under Settings › Privacy and security.
      </p>
      <div className="row">
        <button type="button" onClick={() => void seen(change.ids)}>
          It was me
        </button>
        <button type="button" onClick={() => setChanging(true)}>
          Change keys…
        </button>
      </div>
      {changing && <ChangeKeys onClose={() => setChanging(false)} />}
    </div>
  );
}

/// When the lists this device signed in with last changed, for someone to see
/// whether that is all they did.
export function ListsFrom({ at }: { at: number }) {
  return (
    <div className="banner" role="region" aria-label="Your saved lists">
      <p role="status" title={full(at)}>
        <strong>{sentence(`Your saved lists last changed ${when(at)}`)}</strong> If you added friends or servers, or blocked
        someone, after that, your server gave this device an older copy: open Moose on a device you already use.
      </p>
      <div className="row">
        <button type="button" onClick={() => void client.request({ op: "listsFromSeen" })}>
          OK
        </button>
      </div>
    </div>
  );
}

/// When the person last put off setting a password, on this device (Unix ms).
const putOff = localSettings<{ at: number }>("moose.passwordLater", (saved) => {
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
            Your sign-in here ends after 90 days at most, or after 30 days without opening the app.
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

/// A sign-in from elsewhere, or a device linked by another one.
export function NewSignIns({ change }: { change: AccountChange }) {
  const [changing, setChanging] = useState(false);
  const { ids, at, device } = change;
  const what =
    ids.length > 1
      ? `Your account was signed in to ${ids.length} times on other devices, the last ${when(at)}`
      : `Your account was signed in to on another device ${when(at)}`;
  return (
    <div className="banner" role="region" aria-label="New sign-in">
      <p role="status" title={full(at)}>
        <strong>{sentence(what)}</strong>{" "}
        {device && (
          <>
            It calls itself "<bdi>{device}</bdi>".{" "}
          </>
        )}
        Not you? Change your keys: that signs out every other device and ends the password they used. You need your
        recovery key. Without it, remove every device you don't know under Settings › Privacy and security, then change your password.
      </p>
      <div className="row">
        <button type="button" onClick={() => void seen(ids)}>
          It was me
        </button>
        <button type="button" onClick={() => openSettings("devices")}>
          Devices…
        </button>
        <button type="button" onClick={() => setChanging(true)}>
          Change keys…
        </button>
      </div>
      {changing && <ChangeKeys onClose={() => setChanging(false)} />}
    </div>
  );
}
