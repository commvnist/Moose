// Choosing the friends who can get an account back in, and the small pieces
// the friends-and-recovery screens share for asking the worker about them.

import { useState } from "react";
import { date } from "./shared/dates";
import type { HelpersRequest, HelpersScreen } from "./shared/helpers";
import { majorityOf, sharedHome } from "./shared/majority";
import type { HomeScreen, Screen } from "./shared/protocol";
import { client } from "./session";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";

export const DAY_MS = 24 * 3600 * 1000;
const said = (e: unknown) => (e instanceof Error ? e.message : String(e));
export const tell = <T,>(ask: HelpersRequest) => client.request<T>({ op: "helpers", ask });
export const day = (ms: number) => date(Math.floor(ms / 1000));
export const hostOf = (address: string) => address.slice(address.lastIndexOf("@") + 1);

/// Runs `action`, and shows what went wrong.
export function useTry() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(said(e));
    } finally {
      setBusy(false);
    }
  }
  return { busy, error, run };
}

export function KeyField({ value, onChange, disabled, about }: { value: string; onChange: (typed: string) => void; disabled: boolean; about?: string }) {
  return (
    <label>
      <span>Recovery key</span>
      <input value={value} onChange={(e) => onChange(e.target.value)} autoComplete="off" spellCheck={false} disabled={disabled} />
      {about && <small className="muted">{about}</small>}
    </label>
  );
}

// -- Choosing them --------------------------------------------------------------

const NONE: HelpersScreen = {
  set: null,
  ended: false,
  lapsed: false,
  givesAt: null,
  changed: [],
  asked: [],
  handed: [],
  handedBy: [],
  ownServer: false,
  candidates: [],
  helping: [],
  finishing: false,
};
export const helpersOf = (home: HomeScreen) => home.helpers ?? NONE;

export const able = (set: NonNullable<HelpersScreen["set"]>) => set.friends.filter((f) => f.trouble !== "gone" && f.trouble !== "changed").length;
export const TROUBLE = {
  unverified: "Not verified",
  changed: "Changed their keys: can't help until you verify them and choose again",
  runs: "Runs your server",
  gone: "No longer your friend: can't help",
} as const;

/// `recovery`: as just typed in the change that ended the last ones.
export function ChooseHelpers({ screen, home, recovery: given = "", onClose }: { screen: Screen; home: HomeScreen; recovery?: string; onClose: () => void }) {
  const { candidates, ownServer } = helpersOf(home);
  const [chosen, setChosen] = useState<string[]>([]);
  const [alone, setAlone] = useState(false);
  const [recovery, setRecovery] = useState(given);
  const { busy, error, run } = useTry();
  const host = hostOf(home.address);
  const least = ownServer && alone ? 3 : 4;
  const keyHere = screen.recoveryState === "plain";
  const able = candidates.filter((f) => !f.trouble).length;
  const shared = chosen.length < least ? null : sharedHome(candidates.filter((f) => chosen.includes(f.identity)).map((f) => f.address));
  const toggle = (identity: string, on: boolean) => setChosen(on ? [...chosen, identity] : chosen.filter((c) => c !== identity));
  return (
    <Dialog title="Friends who can get you back in" onClose={onClose} start="dialog">
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => {
            await tell({ do: "choose", friends: chosen, recovery, alone });
            onClose();
            say("Your friends can now get you back in. Tell them, so they know you may call.");
          });
        }}
      >
        <p>If you lose everything, call them. When most of them agree, you get your account back after 7 days.</p>
        <Notice kind="warning" still>
          Most of these friends together can take your account and read what it can read, if you don't stop it in those 7 days.{" "}
          <strong>Don't choose anyone who runs {host}.</strong>
        </Notice>
        <details>
          <summary>More about the risks</summary>
          <ul>
            <li>Together with whoever runs {host}, most of these friends can take your account at once.</li>
            <li>
              If you ask for your account on the website of {host}, whoever runs it can take it with a false page. Ask from the Moose app for
              a computer or Android if you can.
            </li>
            <li>
              Whoever runs a server that most of these friends use can act for them, if they use its website or have a password there that can
              be guessed.
            </li>
            <li>
              A stolen phone that is still signed in can stop your friends from helping. It can also remove them after 7 days, if you're
              signed in nowhere else.
            </li>
          </ul>
        </details>
        {ownServer && (
          <label className="toggle">
            <input type="checkbox" checked={alone} disabled={busy} onChange={(e) => setAlone(e.target.checked)} />
            <span>
              Only I have access to this server
              <small className="muted"> Then 3 friends are enough. Not if a company or a friend can sign in to it.</small>
            </span>
          </label>
        )}
        {able < least && <p>You need {least} friends you verified. Open a friend's profile and choose “Verify…”, together with them.</p>}
        {candidates.length > 0 && (
          <fieldset className="switches">
            <legend>{least === 3 ? "Choose 3 to 5" : "Choose 4 or 5"}</legend>
            {candidates.map((f) => (
              <label key={f.identity} className="toggle">
                <input
                  type="checkbox"
                  checked={chosen.includes(f.identity)}
                  disabled={busy || !!f.trouble || (chosen.length >= 5 && !chosen.includes(f.identity))}
                  onChange={(e) => toggle(f.identity, e.target.checked)}
                />
                <span>
                  {f.name}
                  <small className="muted">
                    {" "}
                    {f.gave && "Said yes when a new device asked for your account. "}
                    {f.trouble === "changed" ? "Changed their keys: verify them again" : f.trouble ? TROUBLE[f.trouble] : hostOf(f.address) === host ? `Also on ${host}` : f.address}
                  </small>
                </span>
              </label>
            ))}
          </fieldset>
        )}
        {chosen.length >= least && (
          <p role="status">
            {majorityOf(chosen.length)} of these {chosen.length} must agree.
          </p>
        )}
        {shared && (
          <Notice kind="warning">
            Most of them use {shared}. Whoever runs it may be able to act for them. Friends on other servers make this safer, if you have any.
          </Notice>
        )}
        {!keyHere && <KeyField value={recovery} onChange={setRecovery} disabled={busy} />}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Choose" busy={busy && "Choosing…"} disabled={chosen.length < least || (!keyHere && !recovery.trim())} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
