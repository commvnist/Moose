// What someone did to the account, told on every other device still signed
// in until that device answers: whoever learned the password could have
// done it.

import { useState } from "react";
import { clock, full, sameDay, time } from "./dates";
import type { HomeScreen } from "./protocol";
import { client } from "./session";
import { ChangeKeys } from "./Settings";
import { say } from "./ui/Notice";

/// A time may end in a stop of its own ("7:02 a.m.").
const sentence = (text: string) => (text.endsWith(".") ? text : `${text}.`);

/// Over the whole app, so a phone shows it whichever page is open.
export function PasswordChanged({ change }: { change: NonNullable<HomeScreen["passwordChanged"]> }) {
  const [changing, setChanging] = useState(false);
  const done = change.device ? "" : change.device === null ? " by a device that isn't on your list" : " by a device with no name";
  const when = sameDay(change.at, Date.now() / 1000) ? `today at ${clock(change.at)}` : `on ${time(change.at)}`;
  const often = change.ids.length > 1 ? ` ${change.ids.length} times, the last` : "";
  const answer = () =>
    client
      .request({ op: "passwordChangeSeen", ids: change.ids })
      .catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));
  return (
    <div className="banner" role="region" aria-label="Your password was changed">
      <p role="status" title={full(change.at)}>
        <strong>
          {sentence(`Your password was changed${often} ${when}${done}`)}
        </strong>{" "}
        {change.device && (
          <>
            The device that did it calls itself "<bdi>{change.device}</bdi>".{" "}
          </>
        )}
        Not you? Change your keys: that signs out every other device and ends that password. You need your recovery key.
        Without it, remove every device you don't know under Settings › Devices.
      </p>
      <div className="row">
        <button type="button" onClick={() => void answer()}>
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
