// For an account kept from before this server was set up anew.

import { Leaving, onceLeft, useOnceLeft } from "../Leaving";
import { client } from "../session";
import { Centered, Logo } from "../ui/Card";
import { Notice } from "../ui/Notice";
import { useRun } from "../settingsState";
import { listed } from "../Moderate";
import { notingFirst } from "../keep";
import { serverName } from "../shared/links";
import { clearBrowser } from "../notify";
import type { Screen } from "../shared/protocol";

/// What this device keeps of an account from before its server was set up
/// anew, and how to be rid of it. `next`: the setup or invite link to go on
/// with, if one was opened.
export function StartFresh({ screen, next, onKeep, keep }: { screen: Screen; next: string | null; onKeep: () => void; keep: string }) {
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
export function StartedOver({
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
