// The Privacy and security page of the settings: whether the person is
// protected, or the one thing to do about it, and below that everything about
// it in one place. What each part does is in the file of its own.

import { useEffect, useState } from "react";
import { BlockedPeople } from "./Blocking";
import { HelpersSetting } from "./HelpFromFriends";
import { ChooseHelpers } from "./chooseHelpers";
import { ShieldCheckIcon } from "./icons/index";
import { atRisk, forgetsUnvisited } from "./keep";
import { YourFriendLink } from "./KeyDoubts";
import { Setting } from "./ui/Setting";
import { NoticeAnswers } from "./NoticeBar";
import { useStandingNotices } from "./notices";
import { NotifyWay } from "./notify";
import { AppUpdates } from "./phoneSettings";
import { canPreview, setPreviewSetting, usePreviewSetting } from "./previews";
import { checksOf, headline, type Check, type Fix } from "./protection";
import type { HomeScreen, Screen, SignedIn, SystemState } from "./shared/protocol";
import { Passkeys } from "./Passkeys";
import { CheckRecoveryKey, isUnsaved, RecoverySetting, ReplaceRecoveryKey } from "./recovery";
import { client } from "./session";
import { ChangeKeys } from "./changeKeys";
import { Devices, LinkDevice } from "./devices";
import { DeviceLock, KeptByBrowser } from "./deviceLock";
import { LOCK_CHANGED, useRun, type Part } from "./settingsState";
import { SaveRecoveryKey } from "./Setup";
import { AccountCodeSetting } from "./AccountCode";
import { ChangePassword } from "./SignIn";
import { StricterDialog, StrictToggle, useLockState } from "./Stricter";
import { NewRecoveryKey } from "./profiles";
import { platform } from "./platform";
import { useListsHere } from "./ui/listsHere";
import { Notice, orSay } from "./ui/Notice";

export type { Part };

type Open = "save" | "check" | "recovery" | "keys" | "password" | "passkeys" | "link" | "stricter" | "helpers" | null;

const LOOK_AGAIN_MS = 10_000;

/// What the first line depends on that this page has to ask for.
function useAsked(home: HomeScreen | null) {
  const [signIns, setSignIns] = useState<SignedIn[] | null>(null);
  const [system, setSystem] = useState<SystemState | null | undefined>(platform.inApp ? undefined : null);
  const listed = home?.devices.map((d) => d.device).join();
  useEffect(() => {
    // An answer from before the server went out of reach says nothing now.
    const look = () => void client.request<SignedIn[] | null>({ op: "signIns" }).then(setSignIns, () => setSignIns(null));
    look();
    const timer = setInterval(look, LOOK_AGAIN_MS);
    return () => clearInterval(timer);
  }, [listed]);
  useEffect(() => {
    if (!platform.inApp) return;
    const look = () => void client.request<SystemState | null>({ op: "systemState" }).then(setSystem, () => setSystem(undefined));
    look();
    addEventListener(LOCK_CHANGED, look);
    return () => removeEventListener(LOCK_CHANGED, look);
  }, []);
  return { signIns, system, asks: useLockState()?.asks };
}

const FIXES: Record<Fix, string> = {
  save: "Save it…",
  check: "Check it…",
  link: "Link a device…",
  devices: "Look",
  device: "Show me",
  lists: "Use what this device has…",
};

function Standing({ screen, onFix }: { screen: Screen; onFix: (fix: Fix) => void }) {
  const standing = useStandingNotices();
  // Being kept isn't up to the person, so it doesn't change the line, but is said.
  const [mayGo, setMayGo] = useState(false);
  useEffect(() => {
    const look = () => void atRisk().then(setMayGo);
    look();
    const timer = setInterval(look, LOOK_AGAIN_MS);
    return () => clearInterval(timer);
  }, []);
  const line = headline(standing, checksOf({ screen, ...useAsked(screen.home), forgets: forgetsUnvisited }));
  const rest = standing.filter((n) => line.is !== "notice" || n !== line.notice);
  const answer = ({ fix }: Check) =>
    fix && (
      <button type="button" onClick={() => onFix(fix)}>
        {FIXES[fix]}
      </button>
    );
  return (
    <section className={line.is === "protected" ? "standing ok" : "standing"} aria-label="How you're protected">
      {line.is === "protected" ? (
        <>
          <p role="status" className="standing-line">
            <ShieldCheckIcon size={20} />
            <strong>You're protected</strong>
          </p>
          <p className="muted">
            {mayGo ? "But this browser may delete what's kept here. See “This device's data” below." : "There's nothing you need to do."}
          </p>
        </>
      ) : (
        <>
          <p className="standing-line">
            <strong>{line.is === "unknown" ? "Not everything could be checked" : "One thing to do"}</strong>
          </p>
          {line.is === "notice" ? (
            <div className="standing-item">
              <p>{line.notice.text}</p>
              <NoticeAnswers item={line.notice} />
            </div>
          ) : (
            <div className="standing-item">
              <p role="status">{line.check.text}</p>
              {line.check.fix && <div className="row">{answer(line.check)}</div>}
            </div>
          )}
        </>
      )}
      {rest.length > 0 && (
        <>
          <p className="standing-line">
            <strong>After that</strong>
          </p>
          <ul aria-label="Other notices">
            {rest.map((n) => (
              <li key={n.id} className="standing-item">
                <p>{n.text}</p>
                <NoticeAnswers item={n} />
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}

function GettingBackIn({ home, screen, covered, onOpen, onDistrust }: { home: HomeScreen; screen: Screen; covered: boolean; onOpen: (open: Open) => void; onDistrust: () => void }) {
  return (
    <>
      <Setting
        name="Password"
        about={
          home.noPassword
            ? "You have none: you sign in with a passkey, which the desktop app and older Android phones can't use."
            : "What you sign in with on a new device."
        }
      >
        <button type="button" aria-label={home.noPassword ? "Set a password…" : "Change password…"} onClick={() => onOpen("password")}>
          {home.noPassword ? "Set…" : "Change…"}
        </button>
      </Setting>
      {/* Hidden again after a dialog over it, which may change it. */}
      {!home.noPassword && <AccountCodeSetting key={String(covered)} />}
      <Setting name="Passkeys" about="Sign in with your phone, computer or security key.">
        <button type="button" aria-label="Manage your passkeys…" onClick={() => onOpen("passkeys")}>
          Manage…
        </button>
      </Setting>
      <RecoverySetting
        client={client}
        screen={screen}
        onSave={() => onOpen("save")}
        onCheck={() => onOpen("check")}
      />
      <HelpersSetting screen={screen} home={home} onDistrust={onDistrust} />
    </>
  );
}

function WhatOthersLearn({ home }: { home: HomeScreen | null }) {
  const previews = usePreviewSetting();
  const { busy, error, run } = useRun();
  return (
    <>
      <p className="muted">
        Only the people in a chat can read it. The servers it's on see who is in it, when messages come and roughly how large
        they are, and your network address.
      </p>
      <NotifyWay client={client} />
      <StrictToggle choice="hidePush" />
      {canPreview && (
        <label className="toggle">
          <input type="checkbox" checked={previews} onChange={(e) => setPreviewSetting(e.target.checked)} />
          <span>
            <strong>Link previews</strong>
            <small className="muted">
              Shows people a preview of the links you send. The site sees this device's address when you do. Only on this device.
            </small>
          </span>
        </label>
      )}
      {home && (
        <label className="toggle">
          <input
            type="checkbox"
            checked={home.dmsAtHome}
            disabled={busy}
            onChange={(e) => {
              const dmsAtHome = e.target.checked;
              void run(() => client.request({ op: "settings", dmsAtHome }));
            }}
          />
          <span>
            <strong>Keep direct messages on my server</strong>
            <small className="muted">New direct conversations go on your server instead of your friend's.</small>
          </span>
        </label>
      )}
      {error && <Notice kind="error">{error}</Notice>}
    </>
  );
}

const heading = (part: Part, name: string) => (
  <h4 className="dialog-section" id={`privacy-${part}`}>
    {name}
  </h4>
);

/// `at`: the part to begin at.
export function PrivacySettings({ screen, at }: { screen: Screen; at: Part | null }) {
  const [open, setOpen] = useState<Open>(null);
  /// Someone who could get them back in is distrusted: new keys come after
  /// the new recovery key.
  const [thenKeys, setThenKeys] = useState(false);
  const { home } = screen;
  const close = () => {
    setThenKeys(false);
    setOpen(null);
  };
  /// A new recovery key ended what the friends had, while it is at hand.
  const afterKey = () => (thenKeys ? setOpen("keys") : home?.helpers?.ended ? setOpen("helpers") : close());
  const distrust = () => {
    setThenKeys(true);
    setOpen("recovery");
  };
  const show = (part: Part) => document.getElementById(`privacy-${part}`)?.scrollIntoView({ block: "start" });
  useEffect(() => {
    if (at) show(at);
  }, [at]);
  const fix = (what: Fix) => {
    if (what === "devices" || what === "device") show(what);
    else if (what === "lists") orSay(useListsHere(home!.lacking!));
    else setOpen(what);
  };
  const waits = <p className="muted">This shows once your home server can be reached.</p>;
  return (
    <>
      <Standing screen={screen} onFix={fix} />
      {heading("keys", "Getting back in")}
      {home ? <GettingBackIn home={home} screen={screen} covered={open !== null} onOpen={setOpen} onDistrust={distrust} /> : waits}
      <section className="stack" id="privacy-device">
        <DeviceLock />
        <KeptByBrowser />
        <AppUpdates />
      </section>
      {heading("devices", "Where you're signed in")}
      {home ? <Devices home={home} screen={screen} /> : waits}
      {heading("reach", "Who can reach you")}
      <YourFriendLink />
      <StrictToggle choice="noStrangers" />
      <BlockedPeople screen={screen} />
      {heading("others", "What others learn")}
      <WhatOthersLearn home={home} />
      {heading("stricter", "Advanced")}
      <Setting name="Make this stricter" about="For people at higher risk. A list of choices, each with what it costs.">
        <button type="button" aria-label="Make this stricter: choose…" onClick={() => setOpen("stricter")}>
          Choose…
        </button>
      </Setting>
      <Setting name="Account keys" about="Change them if someone may have copied a device's files. Every other device is signed out.">
        <button type="button" aria-label="Change keys…" onClick={() => setOpen("keys")}>
          Change…
        </button>
      </Setting>
      {home && <ReplaceRecoveryKey unsaved={isUnsaved(screen)} onReplace={() => setOpen("recovery")} />}
      {open === "stricter" && <StricterDialog screen={screen} onClose={close} />}
      {open === "recovery" && <NewRecoveryKey client={client} state={screen.recoveryState} onMade={() => setOpen("save")} onClose={close} />}
      {open === "save" && <SaveRecoveryKey screen={screen} onClose={afterKey} />}
      {open === "helpers" && home && <ChooseHelpers screen={screen} home={home} onClose={close} />}
      {open === "check" && <CheckRecoveryKey client={client} onClose={close} />}
      {open === "keys" && <ChangeKeys onClose={close} />}
      {open === "link" && <LinkDevice onClose={close} />}
      {open === "password" && home && <ChangePassword home={home} onClose={close} />}
      {open === "passkeys" && home && <Passkeys home={home} onClose={close} />}
    </>
  );
}
