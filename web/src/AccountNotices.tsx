// What someone did to the account, told on every other device still signed
// in until that device answers: whoever learned the password could have
// done it.

import { useEffect, useState } from "react";
import { APP } from "./shared/name";
import { dayOf, full, sentence, when } from "./shared/dates";
import { useNotice } from "./notices";
import type { HomeScreen, Request } from "./shared/protocol";
import { client } from "./session";
import { ShowAccountCode } from "./AccountCode";
import { Renew } from "./renew";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { say } from "./ui/Notice";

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

/// A new recovery key that the password alone brought: from when it counts, and
/// which device asked for it. It stands on every device until then. What ends
/// the wait is a renewal without that device, or one with the old key.
export function NewRecoveryKey({ home }: { home: HomeScreen }) {
  const key = home.newKey;
  const name = key?.device ? (
    <>
      the device "<bdi>{key.device}</bdi>"
    </>
  ) : (
    "a device with no name"
  );
  const day = key && dayOf(key.due);
  useNotice(
    key && {
      id: "new-recovery-key",
      level: key.here ? "tip" : "act",
      name: "New recovery key",
      text: key.here ? (
        <>
          <strong>Your new recovery key counts from {day}.</strong> Until then the old one does. If you find that, make another with it: then it counts at once.
        </>
      ) : key.counts ? (
        <>
          <strong>Your account has a new recovery key since {day}.</strong> It was asked for with your password by {name}. Not you? Lock that device out, then
          make a new recovery key.
        </>
      ) : (
        <>
          <strong>A new recovery key will count from {day}.</strong> It was asked for with your password by {name}. Not you? Lock that device out before then,
          and the old key stays.
        </>
      ),
      actions: [
        key.here
          ? { label: "Make another…", dialog: (close) => <Renew why="recovery" home={home} onClose={close} /> }
          : { label: "Lock it out…", dialog: (close) => <LockOut ask={{ op: "goesWith", device: key.by }} home={home} onClose={close} /> },
      ],
      later: () => DAY_MS,
    },
  );
  return null;
}

/// A device left the account by itself, and may still know its keys.
export function RenewalDue({ home }: { home: HomeScreen }) {
  useNotice(
    home.renewalDue && {
      id: "renewal",
      level: "act",
      name: "A device signed out",
      text: (
        <>
          <strong>A device signed out.</strong> Type your password to make new keys.
        </>
      ),
      actions: [{ label: "Make new keys…", dialog: (close) => <Renew why="left" home={home} onClose={close} /> }],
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
          <strong>{sentence(`Your saved lists last changed ${when(at)}`)}</strong> If you added friends, or blocked
          someone, after that, your server gave this device an older copy: open {APP} on a device you already use.
        </span>
      ),
      actions: [{ label: "OK", run: () => client.request({ op: "listsFromSeen" }) }],
    },
  );
  return null;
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
        { label: "No", dialog: (close) => <LockOut ask={{ op: "notMine", ids: change.ids }} home={home} onDone={() => void seen(change.ids)} onClose={close} /> },
      ],
    },
  );
  return null;
}

/// Has the account renewed without the devices that `ask` is answered with,
/// which are ticked as it opens. Closed before that, the notice stands as
/// before.
function LockOut({ ask, home, onDone, onClose }: { ask: Extract<Request, { op: "notMine" | "goesWith" }>; home: HomeScreen; onDone?: () => void; onClose: () => void }) {
  const [out, setOut] = useState<string[] | null>(null);
  useEffect(() => {
    client.request<string[]>(ask).then(setOut, (e: unknown) => {
      say(e instanceof Error ? e.message : String(e));
      onClose();
    });
  }, []);
  return out && <Renew why="stranger" home={home} off={out} onDone={onDone} onClose={onClose} />;
}
