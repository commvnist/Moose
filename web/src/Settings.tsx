// Your own settings: one frame with a list of sections, opened from your
// name at the sidebar's foot and, on a phone, from your picture in the top
// bar.

import { useEffect, useState, useSyncExternalStore, type FormEvent, type ReactNode } from "react";
import { WorkerError } from "./client";
import { setAppearance, useAppearance, type TextSize, type Theme } from "./appearance";
import { date, onDay, sentence, time, when } from "./dates";
import { BlockedPeople } from "./Blocking";
import { CopyIcon, ScanQrCodeIcon, TrashIcon } from "./icons";
import { ShortcutsList } from "./Keyboard";
import { askToKeep, atRisk, canAsk, firefox, forgetsUnvisited } from "./keep";
import { freeUp, KEEPER, KEY_STORAGE, KEYRING_AWAY, likelyStore, upper, type KeyStoreKind } from "./keyStore";
import { desktop } from "./desktop";
import { originOf, serverName, splitDoor } from "./links";
import { Setting } from "./Manage";
import { OpenElsewhere } from "./OpenElsewhere";
import { CustomEmojiSettings } from "./MessageParts";
import { APP } from "./name";
import { claimedName } from "./names";
import { NotificationSettings, unsubscribe } from "./notify";
import { Passkeys } from "./Passkeys";
import { useWayIn } from "./WayIn";
import { Cancelled, NoPrf, lockPasskeyPrf, lockSalt, makeLockPasskey, makePasskey, passkeysLikely } from "./passkey";
import { passwordProblem } from "./password";
import { PasswordHint } from "./PasswordHint";
import { SuggestPassword } from "./SuggestPassword";
import { phoneMove } from "./phoneMove";
import { canPreview, setPreviewSetting, usePreviewSetting } from "./previews";
import { NewRecoveryKey, ProfileSettings } from "./profiles";
import type { HomeScreen, KeyStoreState, LockState, Request, Screen, ServerTab, SignedIn, SystemState } from "./protocol";
import { client, profiles } from "./session";
import { inApp, inPhoneApp } from "./system";
import { StatusRow } from "./Status";
import { play, setSoundSettings, useSoundSettings } from "./sounds";
import { ask } from "./ui/ask";
import { useListsHere } from "./ui/listsHere";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";
import { canScan, Scanner } from "./ui/Scanner";
import { CheckRecoveryKey, KEY_HERE, keyHere, RecoverySetting } from "./recovery";
import { RemoveDevice } from "./RemoveDevice";
import { SaveRecoveryKey, showLast } from "./Setup";
import { ChangePassword, DeleteAccount, SignOut } from "./SignIn";
import { CopyButton, useCopy } from "./ui/Copy";
import { SettingsSurface, type Section } from "./ui/SettingsSurface";
import { Choice, VoiceSettingsSection } from "./VoiceSettings";

/// Told when this device's lock settings change, so the idle lock reads
/// them again.
export const LOCK_CHANGED = "moose-lock-changed";

type Name = "profile" | "account" | "devices" | "appearance" | "notifications" | "voice" | "messages" | "blocked" | "emoji" | "shortcuts";

/// Where the settings are open: at a section, at none yet (null), or not.
let openAt: Name | null | undefined;
const listeners = new Set<() => void>();
const put = (next: typeof openAt) => {
  openAt = next;
  for (const listener of listeners) listener();
};

/// Opens your settings, from wherever this is called, at `section` if named.
export function openSettings(section: Name | null = null) {
  put(section);
}

/// Shown while `openSettings` has them open; once, beside the app's pages,
/// so they stay when a pane is hidden.
export function OwnSettings({ screen }: { screen: Screen }) {
  const at = useSyncExternalStore(
    (changed) => {
      listeners.add(changed);
      return () => {
        listeners.delete(changed);
      };
    },
    () => openAt,
  );
  if (at === undefined) return null;
  const { home } = screen;
  const ofHome = (body: (home: HomeScreen) => ReactNode) =>
    home ? body(home) : <p className="muted">This shows once your home server can be reached.</p>;
  const sections: Section[] = [
    {
      id: "profile",
      name: "Profile",
      body: ofHome((h) => (
        <>
          <ProfileSettings client={client} profiles={profiles} address={h.address} displayName={h.displayName} />
          <StatusRow />
        </>
      )),
    },
    { id: "account", name: "Account", body: ofHome((h) => <AccountSettings home={h} screen={screen} />) },
    {
      id: "devices",
      name: "Devices",
      body: (
        <>
          {ofHome((h) => (
            <Devices home={h} screen={screen} />
          ))}
          <DeviceLock />
          <KeptByBrowser />
        </>
      ),
    },
    { id: "appearance", name: "Appearance", body: <Appearance /> },
    {
      id: "notifications",
      name: "Notifications",
      body: (
        <>
          <NotificationSettings client={client} />
          <Sounds />
        </>
      ),
    },
    { id: "voice", name: "Voice and video", body: <VoiceSettingsSection /> },
    ...(home || canPreview ? [{ id: "messages", name: "Messages", body: <Messages home={home} /> }] : []),
    { id: "blocked", name: "Blocked", body: <BlockedPeople screen={screen} /> },
    { id: "emoji", name: "Emoji", body: <CustomEmojiSettings /> },
    // Not where there are no keys to press.
    ...(matchMedia("(any-pointer: fine)").matches ? [{ id: "shortcuts", name: "Shortcuts", body: <ShortcutsList /> }] : []),
  ];
  return <SettingsSurface title="Settings" sections={sections} start={at} onClose={() => put(undefined)} />;
}

/// Runs what a button asks for, one at a time, and keeps what went wrong.
export function useRun() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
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
  return { busy, error, run };
}

// -- Account --------------------------------------------------------------------

function AccountSettings({ home, screen }: { home: HomeScreen; screen: Screen }) {
  const [open, setOpen] = useState<"save" | "check" | "recovery" | "keys" | "move" | "password" | "passkeys" | "out" | "delete" | null>(null);
  const copying = useCopy(home.address, "address");
  const close = () => setOpen(null);
  return (
    <>
      <Setting
        name="Your address"
        about={`Friends add you with ${home.address}. Its server keeps your sign-in and your saved lists.`}
      >
        <CopyButton copying={copying} ariaLabel="Copy your address" icon={<CopyIcon size={16} />} />
      </Setting>
      {copying.failure}
      <Setting
        name="Password"
        about={
          home.noPassword
            ? "You have none: you sign in with a passkey, which works only in a browser."
            : "What you sign in with on a new device."
        }
      >
        <button type="button" aria-label={home.noPassword ? "Set a password…" : "Change password…"} onClick={() => setOpen("password")}>
          {home.noPassword ? "Set…" : "Change…"}
        </button>
      </Setting>
      <Setting name="Passkeys" about="Sign in with your phone, computer or security key, in a browser.">
        <button type="button" aria-label="Your passkeys…" onClick={() => setOpen("passkeys")}>
          Manage…
        </button>
      </Setting>
      <h4 className="dialog-section">Keys</h4>
      <RecoverySetting
        client={client}
        screen={screen}
        onSave={() => setOpen("save")}
        onCheck={() => setOpen("check")}
        onReplace={() => setOpen("recovery")}
      />
      <Setting name="Account keys" about="Change them if someone may have copied a device's files.">
        <button type="button" aria-label="Change keys…" onClick={() => setOpen("keys")}>
          Change…
        </button>
      </Setting>
      <h4 className="dialog-section">Home server</h4>
      <Setting name="Move home" about="Take your account to another server you're a member of.">
        <button type="button" aria-label="Move home…" onClick={() => setOpen("move")}>
          Move…
        </button>
      </Setting>
      <h4 className="dialog-section">This device</h4>
      <Setting name="Sign out" about="Deletes what is kept here. Your account stays.">
        <button type="button" aria-label="Sign out of this device…" onClick={() => setOpen("out")}>
          Sign out…
        </button>
      </Setting>
      <h4 className="dialog-section">Your account</h4>
      <Setting name="Delete account" about="Deletes it from its server and every device, for good.">
        <button type="button" aria-label="Delete account…" onClick={() => setOpen("delete")}>
          Delete…
        </button>
      </Setting>
      {open === "recovery" && <NewRecoveryKey client={client} state={screen.recoveryState} onMade={() => setOpen("save")} onClose={close} />}
      {open === "save" && <SaveRecoveryKey screen={screen} onClose={close} />}
      {open === "check" && <CheckRecoveryKey client={client} onClose={close} />}
      {open === "keys" && <ChangeKeys onClose={close} />}
      {open === "password" && <ChangePassword home={home} onClose={close} />}
      {open === "passkeys" && <Passkeys home={home} onClose={close} />}
      {open === "delete" && <DeleteAccount home={home} keyHere={screen.recoveryState === "plain" || screen.recoveryState === "copy"} onClose={close} />}
      {open === "out" && <SignOut home={home} screen={screen} onClose={close} />}
      {open === "move" && <MoveHome home={home} servers={screen.servers} onClose={close} />}
    </>
  );
}

/// Starts a move to the server at `host` from this page, once the person
/// agreed to what that server gets: opens `link`, its page for it, at once,
/// as a browser blocks a window that opens long after a click,
/// and once that page says it is ready, hands this worker one end of a
/// channel and that page the other, for the identity to cross. Returns
/// false when the browser blocked the window. `ended`: in the Android app,
/// the window is gone again.
async function startMove(host: string, link: string, ended: () => void): Promise<boolean> {
  const origin = originOf(host);
  // The apps read a door only at the end of the address. The desktop app opens
  // a window for a move alone, which it knows by this name (desktop/src/main.js).
  const { url, door } = splitDoor(link);
  const its = door ? `${url}#!${door}` : url;
  const opened = phoneMove
    ? await phoneMove.open(its, ended)
    : desktop
      ? window.open(its, `move:${crypto.randomUUID()}`)
      : window.open(link, "_blank");
  if (!opened) return false;
  const listener = (event: MessageEvent<{ type?: string }>) => {
    if (event.source !== opened || event.origin !== origin || event.data?.type !== "moose-move-ready") return;
    window.removeEventListener("message", listener);
    const channel = new MessageChannel();
    client.request<boolean>({ op: "moveHandover", port: channel.port1 }, [channel.port1]).then(
      (moved) => (moved && phoneMove ? leftBehind(phoneMove) : undefined),
      (e: unknown) => console.error("moose: the account wasn't handed over:", e),
    );
    opened.postMessage({ type: "moose-move" }, origin, [channel.port2]);
  };
  window.addEventListener("message", listener);
  return true;
}

/// In the Android app, this page makes way for the new home's, which then
/// has the phone's notifications: they end here, whether or not the old home
/// answers, and the app waits for the word to it.
async function leftBehind(app: NonNullable<typeof phoneMove>) {
  const told = client.request<boolean>({ op: "moveTold" }).catch(() => false);
  try {
    if (client.screen()?.notify?.on) {
      await unsubscribe();
      await client.request({ op: "notify", on: false });
    }
  } catch (e) {
    console.warn("moose: notifications of the old home not ended:", e);
  }
  app.done(await told);
}

/// Says what the server at `host` gets, and asks for a way into the account:
/// a move is for good, and a device found open isn't enough for it. Where
/// this home can't be reached to be asked, or ended this device's sign-in,
/// the account can leave all the same.
function HandOver({
  host,
  home,
  loses,
  canTell,
  onGo,
  onClose,
}: {
  host: string;
  home: HomeScreen;
  loses: string | null;
  canTell: boolean;
  onGo: () => void;
  onClose: () => void;
}) {
  const there = serverName(host);
  const here = serverName(location.host);
  const way = useWayIn(home.noPassword === true);
  /// Whether the home let it go; false where it couldn't be asked.
  const [let_, setLet] = useState<boolean | null>(canTell ? null : false);
  const { busy, error, run } = useRun();
  const allow = (event: FormEvent) => {
    event.preventDefault();
    // Pressed again once that is known, as a browser opens a window only at
    // once after a click.
    if (let_ !== null) onGo();
    else void run(async () => setLet(await client.request<boolean>({ op: "moveAllow", host, way: await way.show() })));
  };
  return (
    <Dialog title={`Make ${there} your home?`} onClose={onClose}>
      <form className="stack" onSubmit={allow}>
        <p>
          Your account's key goes to {there}. The people who run it could then act as you: write in your name, and read what you can read. Only
          changing your keys, in Settings › Account, takes that back.
          {loses && ` What this device doesn't have of your saved lists (${loses}) is then gone for good.`}
        </p>
        {let_ === null ? (
          <>
            {way.fields(busy)}
            <p className="fine">Have none of them? Set a new password first, under Password. That takes three days.</p>
          </>
        ) : let_ ? (
          <p role="status">That was right. The last step opens a window of {there}.</p>
        ) : (
          <Notice kind="warning">
            {canTell ? `${here} doesn't answer.` : `This device's sign-in at ${here} has ended.`} You can still move, but {here} isn't told: your
            other devices ask you before they follow, and people may still be given your old address.
          </Notice>
        )}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action={let_ === null ? "Next" : "Hand over my account"} busy={busy && "Asking your server…"} disabled={let_ === null && !way.ready} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// Moving this account to another server whose community it belongs to.
function MoveHome({ home, servers, onClose }: { home: HomeScreen; servers: ServerTab[]; onClose: () => void }) {
  const { address } = home;
  const [error, setError] = useState<string | null>(null);
  const [opened, setOpened] = useState<string | null>(null);
  const [from] = useState(address);
  const [canTell, setCanTell] = useState(true);
  const [mayMove, setMayMove] = useState(true);
  /// The saved lists that would be gone; undefined until that is known.
  const [loses, setLoses] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    client.request<boolean>({ op: "mayMove" }).then(setMayMove, () => undefined);
    client.request<boolean>({ op: "canTellHome" }).then(setCanTell, () => undefined);
    client.request<string | null>({ op: "moveLoses" }).then(setLoses, () => setLoses(null));
  }, []);
  // The identity goes only to a server whose community this account is
  // known to be in: that server checks membership only once it holds it.
  const others = servers.filter((s) => s.host !== location.host && s.member);
  const [chosen, setChosen] = useState<{ host: string; link: string } | null>(null);
  async function moveTo(host: string) {
    setError(null);
    const there = serverName(host);
    const { link, needsDoor } = await client.request<{ link: string; needsDoor: boolean }>({ op: "linkTo", host, path: "/move" });
    if (needsDoor) {
      setError(`${there} is private, and this device doesn't have its link. Ask its owner for it, then paste it under "Add a server".`);
      return;
    }
    setChosen({ host, link });
  }
  async function handOver({ host, link }: { host: string; link: string }) {
    setChosen(null);
    if (!(await startMove(host, link, () => setOpened(null)))) {
      setError(
        inApp
          ? "The window for the move couldn't open. Try again."
          : "Your browser blocked the new window. Allow pop-ups for this site, then try again.",
      );
      return;
    }
    setOpened(host);
  }
  if (address !== from) {
    return (
      <Dialog title="Move home" onClose={onClose}>
        <p role="status">Your account moved. It's {address} now.</p>
        <FormEnd action="Done" onAction={onClose} />
      </Dialog>
    );
  }
  if (inPhoneApp && !phoneMove) {
    return (
      <Dialog title="Move home" onClose={onClose}>
        <div className="stack">
          <p>
            This phone's Android System WebView is too old to move your account. Update it in the app store, then open {APP}{" "}
            again. Or sign in to your account in a browser or the desktop app and move it there, under Settings › Account:
            this phone then shows you where to sign in.
          </p>
          <p className="muted">
            If this phone was on your account before that other device, change your keys there first. You need your recovery
            key for that, and this phone is then signed out and deletes what it kept.
          </p>
          <FormEnd action="Done" onAction={onClose} />
        </div>
      </Dialog>
    );
  }
  if (chosen) {
    return (
      <HandOver host={chosen.host} home={home} loses={loses ?? null} canTell={canTell} onGo={() => void handOver(chosen)} onClose={() => setChosen(null)} />
    );
  }
  return (
    <Dialog title="Move home" onClose={onClose}>
      {opened ? (
        <div className="stack">
          <p role="status">Finish in the window that opened: choose how you'll sign in at {serverName(opened)}.</p>
          <FormEnd action="Done" onAction={onClose} />
        </div>
      ) : (
        <div className="stack">
          <p className="muted">
            Your account moves to a server whose community you're a member of. Your friends, servers and conversations
            come along, and your devices follow.
          </p>
          {!canTell && (
            <Notice kind="warning">
              This device's sign-in at {serverName(location.host)} has ended, so that server won't learn where you went and
              goes on giving people your old address. Move from a device that is signed in, if you have one.
            </Notice>
          )}
          {canTell && !mayMove && (
            <Notice kind="warning">
              Another device was on your account before this one, so this one can't move it. Move from the one you've had
              longest. If you no longer have it, change your keys first.
            </Notice>
          )}
          {loses && (
            <Notice kind="warning">
              Your server doesn't have the newest copy of: {loses}. Open Moose on your other devices first: one that has it
              brings it back. If you move without it, it's gone for good.
            </Notice>
          )}
          {others.length === 0 ? (
            <p>Join the community of the server you want as your home first, from its invite link.</p>
          ) : (
            <ul className="people">
              {others.map((s) => (
                <li key={s.host}>
                  <span className="who">
                    <strong>{s.name ?? serverName(s.host)}</strong>
                    <small className="muted">{serverName(s.host)}</small>
                  </span>
                  <button type="button" disabled={(canTell && !mayMove) || loses === undefined} onClick={() => void moveTo(s.host)}>
                    Make this my home
                  </button>
                </li>
              ))}
            </ul>
          )}
          {others.length === 0 && <FormEnd action="Done" onAction={onClose} />}
        </div>
      )}
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
    </Dialog>
  );
}

/// Locks out every other device, for one that may be in someone else's
/// hands: new keys, a new passkey or password in place of every old one.
export function ChangeKeys({ onChanged, onClose }: { onChanged?: () => void; onClose: () => void }) {
  const [recovery, setRecovery] = useState("");
  const [password, setPassword] = useState("");
  const [needs, setNeeds] = useState<{ password: boolean; passkey: boolean; names: string[]; keyHere: boolean } | null>(null);
  const [stage, setStage] = useState<"form" | "working" | "passkey">("form");
  const [error, setError] = useState<string | null>(null);
  /// The server left out some of the account's lists: asked again, the
  /// change goes on without them.
  const [lost, setLost] = useState(false);
  useEffect(() => {
    Promise.all([client.request<{ password: boolean; names: string[]; keyHere: boolean }>({ op: "keyChangeNeeds" }), passkeysLikely()])
      .then(([account, passkey]) => setNeeds({ password: account.password || !passkey, passkey, names: account.names, keyHere: account.keyHere }))
      .catch((e: Error) => setError(e.message));
  }, []);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!needs) return;
    setError(null);
    const problem = needs.password ? await passwordProblem(password, needs.names) : null;
    if (problem) {
      setError(problem);
      return;
    }
    setStage("working");
    try {
      const options = await client.request<Parameters<typeof makePasskey>[0] | null>({
        op: "changeKeysStart",
        recovery,
        passkey: needs.passkey,
        password: needs.password ? password : null,
        anyway: lost,
      });
      let passkey = null;
      if (needs.passkey && options) {
        setStage("passkey");
        passkey = await makePasskey(options);
        setStage("working");
      }
      const left = await client.request<string | null>({ op: "changeKeysFinish", passkey });
      onChanged?.();
      onClose();
      if (left) showLast({ key: left, after: "Your keys were changed" });
      say("Your keys were changed. Every other device was signed out and deletes what it kept.");
    } catch (e) {
      setStage("form");
      setLost(e instanceof WorkerError && e.code === "LISTS_OLDER");
      if (e instanceof NoPrf) {
        // A password replaces the passkey this browser can't use.
        setNeeds({ ...needs, password: true, passkey: false });
        setError("Your browser's passkeys can't protect an encrypted account here. Choose a password instead.");
      } else if (e instanceof Cancelled) {
        setError("The passkey prompt was closed. Try again.");
      } else {
        setError(e instanceof Error ? e.message : String(e));
      }
    }
  }

  const busy = stage !== "form";
  return (
    <Dialog title="Change keys" onClose={onClose}>
      <form onSubmit={submit} className="stack">
        <p>
          If a device you no longer have may be in someone else's hands, change your keys. Every other device is
          signed out and deletes what it kept, and your old passkeys and password stop working: you make new ones now.
        </p>
        {needs?.passkey && (
          <p className="muted">
            If your passkeys sync through an account someone else could open, such as a keychain on a stolen phone,
            secure that account too: it will hold your new passkey as well.
          </p>
        )}
        <label>
          <span>Recovery key</span>
          <input
            value={recovery}
            onChange={(e) => setRecovery(e.target.value)}
            autoComplete="off"
            spellCheck={false}
            disabled={busy}
            autoFocus data-autofocus
          />
          <small className="muted">
            You need your recovery key to change keys. {needs?.keyHere && `${KEY_HERE} `}Without it, remove the device and change your passkey
            provider's and password's own security.
          </small>
        </label>
        {needs?.password && (
          <>
            <label>
              <span>New password</span>
              <input
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder="At least 12 characters"
                autoComplete="new-password"
                aria-describedby="changed-password-hint"
                disabled={busy}
              />
              <PasswordHint id="changed-password-hint" password={password} names={needs.names} />
            </label>
            <SuggestPassword password={password} names={needs.names} disabled={busy} onSuggest={setPassword} />
          </>
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <FormEnd
          action={lost ? "Go on anyway" : "Change keys"}
          busy={stage === "passkey" ? "Waiting…" : stage === "working" ? "Changing keys…" : busy && "Change keys"}
          disabled={!needs || !recovery.trim()}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}

// -- Devices --------------------------------------------------------------------

function Devices({ home, screen }: { home: HomeScreen; screen: Screen }) {
  const [leaving, setLeaving] = useState(false);
  const [linking, setLinking] = useState(false);
  const [removing, setRemoving] = useState<{ device: string; name: string; erases: boolean } | null>(null);
  /// The earlier device already off the account and to be erased.
  const [earlier, setEarlier] = useState<{ device: string; name: string } | null>(null);
  const { busy, error, run } = useRun();
  const [signIns, setSignIns] = useState<SignedIn[] | null>(null);
  const read = () => client.request<SignedIn[] | null>({ op: "signIns" }).then(setSignIns);
  // Again whenever the account's devices change or a sign-in is told, and
  // while this is open: a device shows its key a moment after it signs in.
  const listed = home.devices.map((d) => d.device).join();
  useEffect(() => {
    // Out of reach, the list below stands without them.
    const again = () => void read().catch((e: unknown) => console.warn("moose: where the account is signed in wasn't read:", e));
    again();
    const timer = setInterval(again, 10_000);
    return () => clearInterval(timer);
  }, [listed, home.newSignIns?.at]);
  /// The last use of a device's sign-ins, for one that has any.
  const lastUsed = (device: string) => {
    const used = (signIns ?? []).filter((s) => s.device === device).map((s) => s.used);
    return used.length > 0 ? ` · Last used ${onDay(Math.max(...used))}` : "";
  };
  const others = (signIns ?? []).filter((s) => s.device === null && !s.current);
  return (
    <>
      <ul className="people" aria-label="Your devices">
        {home.devices.map((d) => (
          <li key={d.device}>
            <span className="who">
              <strong>{claimedName(d.label) || "Unnamed device"}</strong>
              <small className="muted">
                Added {date(d.issuedAt)}
                {d.current ? " · This device" : lastUsed(d.device)}
              </small>
            </span>
            {d.current && (
              <button type="button" aria-label="Sign out of this device…" onClick={() => setLeaving(true)}>
                Sign out…
              </button>
            )}
            {!d.current && (
              <button
                className="icon-button small"
                aria-label={`Remove ${claimedName(d.label) || "Unnamed device"}`}
                title="Remove device"
                disabled={busy}
                onClick={async () => {
                  const name = claimedName(d.label) || "Unnamed device";
                  const erases = await client.request<boolean>({ op: "removalErases", device: d.device }).catch(() => true);
                  setRemoving({ device: d.device, name, erases });
                }}
              >
                <TrashIcon size={16} />
              </button>
            )}
          </li>
        ))}
        {home.signedOut.map((d) => (
          <li key={d.device}>
            <span className="who">
              <strong>{d.label || "Unnamed device"}</strong>
              <small className="muted">Signed out. It may still hold messages.</small>
            </span>
            <button
              className="small"
              aria-label={`Erase it: ${d.label || "Unnamed device"}`}
              disabled={busy}
              onClick={async () => {
                const yes = await ask({
                  title: `Erase ${d.label || "Unnamed device"}?`,
                  about:
                    "This device was signed out but not told to delete its messages. If it's yours and you didn't sign it out, someone has your account's keys: keep it, and change your keys.",
                  act: "Erase",
                });
                if (!yes) return;
                const erases = await client.request<boolean>({ op: "removalErases", device: d.device }).catch(() => true);
                if (erases) void run(() => client.request({ op: "eraseOther", device: d.device }));
                else setEarlier({ device: d.device, name: d.label || "Unnamed device" });
              }}
            >
              Erase it
            </button>
          </li>
        ))}
      </ul>
      {others.length > 0 && (
        <>
          <h3>Other sign-ins</h3>
          <p className="muted">
            These haven't shown that they are one of the devices above. An app that wasn't updated yet doesn't. If you
            don't know one, change your keys under Account: ending it here only signs it out.
          </p>
          <ul className="people" aria-label="Other sign-ins">
            {others.map((s) => (
              <li key={s.id}>
                <span className="who">
                  <strong>{s.claims === null ? "Unknown device" : `Says it is ${s.claims || "an unnamed device"}`}</strong>
                  <small className="muted">
                    Signed in {time(s.created)} · Last used {onDay(s.used)}
                  </small>
                </span>
                <button
                  className="small"
                  aria-label={`End the sign-in of ${time(s.created)}`}
                  disabled={busy}
                  onClick={() =>
                    void run(async () => {
                      await client.request({ op: "endSignIn", id: s.id });
                      await read();
                    })
                  }
                >
                  End
                </button>
              </li>
            ))}
          </ul>
        </>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      {home.listsChangedAt !== null && (
        <p className="muted">{sentence(`Your saved lists last changed ${when(home.listsChangedAt / 1000)}`)}</p>
      )}
      {home.lacking && (
        <Setting
          name="Some saved lists aren't complete"
          about={`Your server doesn't have the newest copy of: ${home.lacking.names}. Open Moose on your other devices: one that has it brings it back by itself. If none does, go on with what's here.`}
        >
          <button type="button" disabled={busy} onClick={() => void run(() => useListsHere(home.lacking!))}>
            Use what this device has…
          </button>
        </Setting>
      )}
      <OpenElsewhere />
      <Setting
        name="Link a device"
        about={`On the new device, open ${location.host} in a browser, or type it in the app. Then choose "Use a signed-in device".`}
      >
        <button type="button" aria-label="Link a device…" onClick={() => setLinking(true)}>
          Link…
        </button>
      </Setting>
      {linking && <LinkDevice onClose={() => setLinking(false)} />}
      {removing && <RemoveDevice {...removing} home={home} keyHere={keyHere(screen)} onClose={() => setRemoving(null)} />}
      {earlier && <RemoveEarlier {...earlier} off onClose={() => setEarlier(null)} />}
      {leaving && <SignOut home={home} screen={screen} onClose={() => setLeaving(false)} />}
    </>
  );
}

/// Takes a device off that was on the account before this one, or erases
/// one already `off`: only the recovery key has it delete what it kept,
/// since whoever learned the password could be on this one.
/// `first`: done before that, as the person chose.
export function RemoveEarlier({ device, name, off, first, onClose }: { device: string; name: string; off: boolean; first?: () => Promise<void>; onClose: () => void }) {
  const [recovery, setRecovery] = useState("");
  const { busy, error, run } = useRun();
  const erases = off || recovery.trim() !== "";
  return (
    <Dialog title={off ? `Erase ${name}?` : `Remove ${name} from your account?`} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(event) => {
          event.preventDefault();
          void run(async () => {
            await first?.();
            await client.request({ op: off ? "eraseOther" : "removeDevice", device, recovery });
            onClose();
          });
        }}
      >
        <p>
          {off
            ? "It was on your account before this device, so erasing it takes your recovery key."
            : "It's signed out everywhere. It was on your account before this device, so it keeps the messages it has, unless you enter your recovery key: then it deletes them the next time it's online."}
        </p>
        <label>
          <span>{off ? "Recovery key" : "Recovery key (only to erase it too)"}</span>
          <input
            value={recovery}
            onChange={(e) => setRecovery(e.target.value)}
            autoComplete="off"
            spellCheck={false}
            disabled={busy}
            autoFocus data-autofocus
          />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action={off ? "Erase" : erases ? "Remove and erase" : "Remove"}
          danger
          busy={busy && (erases ? "Erasing…" : "Removing…")}
          disabled={off && !recovery.trim()}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}

/// Adds a new device to this account from the link it shows under "Use a
/// signed-in device", once the code it shows is typed here.
export function LinkDevice({ link, onClose }: { link?: string; onClose: () => void }) {
  const [text, setText] = useState(link ?? "");
  const [address, setAddress] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const [stage, setStage] = useState<"form" | "working" | "done" | "ended">("form");
  const [error, setError] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);

  async function open(from: string) {
    setError(null);
    setStage("working");
    try {
      const accepted = await client.request<{ address: string }>({ op: "linkAccept", link: from });
      setAddress(accepted.address);
      setStage("form");
    } catch (e) {
      setError((e as Error).message);
      setStage("form");
    }
  }
  useEffect(() => {
    // Opened on the next turn, so a mount that is undone at once (as React's
    // development checks do) opens nothing.
    const opening = link ? setTimeout(() => void open(link), 0) : undefined;
    return () => {
      clearTimeout(opening);
      void client.request({ op: "linkCancel" });
    };
    // Opens the link it was given once; the dialog's own form does the rest.
  }, []);

  async function confirmCode(event: FormEvent) {
    event.preventDefault();
    setError(null);
    setStage("working");
    try {
      await client.request({ op: "linkConfirm", code });
      setStage("done");
    } catch (e) {
      setError((e as Error).message);
      setCode("");
      setStage(e instanceof WorkerError && e.code === "LINK_ENDED" ? "ended" : "form");
    }
  }

  const busy = stage === "working";
  return (
    <Dialog title="Link a device" onClose={onClose}>
      {stage === "done" ? (
        <>
          <p role="status">Now press Sign in on the new device.</p>
          <FormEnd action="Done" onAction={onClose} />
        </>
      ) : stage === "ended" ? (
        <>
          <Notice kind="error">{error}</Notice>
          <FormEnd action="Done" onAction={onClose} />
        </>
      ) : address === null ? (
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            void open(text);
          }}
        >
          <p className="muted">
            On the new device, open {location.host} in a browser, or type it in the app. Choose "Use a signed-in device" there,
            then {inPhoneApp && canScan() ? "scan the code it shows, or paste its link here." : "paste the link it shows here."} If
            your server is private, the new device needs its link first: see "Open on another device".
          </p>
          {inPhoneApp && canScan() && (
            <button type="button" disabled={busy} onClick={() => setScanning(!scanning)}>
              {!scanning && <ScanQrCodeIcon size={16} />}
              {scanning ? "Stop scanning" : "Scan the code"}
            </button>
          )}
          {scanning && (
            <Scanner
              label="Camera, looking for the new device's code"
              instead="paste the link"
              onCode={(found) => {
                setScanning(false);
                setText(found);
                void open(found);
              }}
              onError={(message) => {
                setScanning(false);
                setError(message);
              }}
            />
          )}
          <label>
            <span>Link from the new device</span>
            <input value={text} onChange={(e) => setText(e.target.value)} disabled={busy} autoFocus data-autofocus />
          </label>
          {error && (
            <Notice kind="error">{error}</Notice>
          )}
          <FormEnd action="Continue" busy={busy && "Opening…"} disabled={!text.trim()} onCancel={onClose} />
        </form>
      ) : (
        <form className="stack" onSubmit={confirmCode}>
          <p className="link-warning" role="note">
            <strong>Only continue if the new device is in front of you.</strong> It will be signed in as {address},
            with your conversations and friends. Never type a code that someone sends or reads to you.
          </p>
          <label>
            <span>Code shown on the new device</span>
            <input
              value={code}
              onChange={(e) => setCode(e.target.value.replace(/\D/g, "").slice(0, 4))}
              inputMode="numeric"
              autoComplete="one-time-code"
              disabled={busy}
              autoFocus data-autofocus
            />
          </label>
          {error && (
            <Notice kind="error">{error}</Notice>
          )}
          <FormEnd action="Link device" busy={busy && "Linking…"} disabled={code.length !== 4} onCancel={onClose} />
        </form>
      )}
    </Dialog>
  );
}

/// The two fields of a new PIN or password.
function NewPinFields(props: { name: string; pin: string; again: string; busy: boolean; onPin: (pin: string) => void; onAgain: (again: string) => void }) {
  const { name, pin, again, busy, onPin, onAgain } = props;
  return (
    <>
      <label>
        <span>{name}</span>
        <input type="password" value={pin} onChange={(e) => onPin(e.target.value)} autoComplete="new-password" disabled={busy} />
      </label>
      <label>
        <span>Again</span>
        <input type="password" value={again} onChange={(e) => onAgain(e.target.value)} autoComplete="new-password" disabled={busy} />
      </label>
    </>
  );
}

/// When a device that asks for something each time asks again.
function LockAgain({ idle, onIdle }: { idle: number | null; onIdle: (idle: number | null) => void }) {
  return (
    <label>
      <span>Lock again after</span>
      <select value={idle === null ? "close" : String(idle)} onChange={(e) => onIdle(e.target.value === "close" ? null : Number(e.target.value))}>
        <option value="5">5 minutes without use</option>
        <option value="15">15 minutes without use</option>
        <option value="60">1 hour without use</option>
        <option value="close">Only when the app closes</option>
      </select>
      <small className="muted">
        While locked, the app connects to nothing: calls don't ring and messages wait until you unlock. Never during a
        call.
      </small>
    </label>
  );
}

const REMOTE_ABOUT = "Once a device you've had as long as this one, or longer, removes it from your account, it can't be unlocked.";
const REMOTE_ON =
  "Your home server then keeps a share this device needs to unlock, so a copy of its files opens nothing once a device you've had as long, or longer, removes this one from your account, and after 10 wrong tries since the lock was set. This device can't unlock while your home server can't be reached.";
const REMOTE_OFF =
  "This device then unlocks without asking your home server. A copy of its files can be guessed at without limit, at the cost of the PIN's slow check.";

/// Saves an idle time and has the idle lock read it.
const saveIdle = (idle: number | null) =>
  client.request({ op: "lockIdle", idle }).then(() => void dispatchEvent(new Event(LOCK_CHANGED)));

// What someone who copies the app's files can do: said only as far as it holds.
const COPY_OPENS_ALL = "a copy of the app's files opens everything.";
const COPY_OPENS_NOTHING = {
  then: "A copy of the app's files can't be opened without it, once traces of the old key are gone from them.",
  now: "A copy of the app's files can't be opened without it. For a while after the change, traces of the old key can stay in the files.",
};

/// What is said while part of what is stored here waits for room.
function Unfinished({ short }: { short: number | null }) {
  return (
    <Notice kind="warning" still>
      Part of what's stored here still opens from a copy of the app's files.{" "}
      {short === null
        ? "Free up some space on this device, then open the app again."
        : short > 0
          ? `${freeUp(short)} on this device, then quit the app and open it again.`
          : "Quit the app and open it again to finish protecting it."}
    </Notice>
  );
}

/// How a device opens whose key the system's key store keeps: with nothing
/// asked, or its own PIN or password each time; and the ways left where the
/// store is lost.
function KeptDevice({ state, kind: told, onChanged }: { state: LockState; kind: KeyStoreKind | null; onChanged: () => Promise<void> }) {
  const [mode, setMode] = useState<"set" | "ask" | "unask" | "remote" | "stop" | null>(null);
  const [current, setCurrent] = useState("");
  const [pin, setPin] = useState("");
  const [again, setAgain] = useState("");
  const { busy, error, run } = useRun();
  const kind = told ?? likelyStore();
  const keeper = kind ? KEEPER[kind] : "your system";
  const storage = kind ? KEY_STORAGE[kind] : "your system's key storage";
  const own = state.digits ? "PIN" : "device password";
  const close = () => {
    setMode(null);
    setCurrent("");
    setPin("");
    setAgain("");
  };
  const send = (request: Request) =>
    run(async () => {
      await client.request(request);
      await onChanged();
      close();
    });
  const news = mode === "set" || mode === "ask";
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const proof = state.asks ? { current: { pin: current } } : {};
    if (mode === "stop") return void send({ op: "systemStop", ...proof });
    if (news && pin !== again) return void run(() => Promise.reject(new Error("The two don't match.")));
    void send({
      op: "systemSet",
      ...proof,
      // A PIN opens nothing where it isn't asked for each time.
      pin: news ? { pin } : mode === "unask" && state.digits ? null : "keep",
      asks: mode === "ask" || (state.asks && mode !== "unask"),
      ...(mode === "remote" ? { remote: !state.remote } : {}),
    });
  };
  const either = mode === "ask" || state.asks;
  const field = either ? "PIN or device password" : "device password";
  const form = mode && (
    <form onSubmit={submit} className="stack">
      <p className="muted">
        {news
          ? `${either ? "Use a PIN of at least 6 digits, or a password of at least 12 characters." : "Use at least 12 characters."} It isn't your account password, and your server never sees it.`
          : mode === "unask"
            ? `${upper(keeper)} then opens this device with nothing asked.${state.digits ? " Your PIN goes." : ""}`
            : mode === "remote"
              ? state.remote
                ? REMOTE_OFF
                : REMOTE_ON
              : state.asks
                ? `Your ${own} is then all that opens this device, on version 0.9.2 too.`
                : `The key then lies beside your data again, so ${COPY_OPENS_ALL}${state.pin ? " Your device password goes." : ""}`}
      </p>
      {state.asks && (
        <label>
          <span>Current {own}</span>
          <input type="password" value={current} onChange={(e) => setCurrent(e.target.value)} autoComplete="off" disabled={busy} autoFocus data-autofocus />
        </label>
      )}
      {news && (
        <NewPinFields name={state.pin ? `New ${field}` : upper(field)} {...{ pin, again, busy }} onPin={setPin} onAgain={setAgain} />
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <FormEnd
        action={
          news
            ? mode === "ask"
              ? "Set"
              : state.pin
                ? "Change"
                : "Set password"
            : mode === "unask"
              ? "Stop asking"
              : mode === "remote"
                ? state.remote
                  ? "Turn off remote wipe"
                  : "Turn on remote wipe"
                : "Stop using it"
        }
        busy={busy && "Saving…"}
        danger={mode === "stop" || (mode === "remote" && state.remote)}
        disabled={(state.asks && !current) || (news && (!pin || !again))}
        onCancel={close}
      />
    </form>
  );
  if (form) return form;
  // A password asked for each time opens what is here without the store.
  const alone = state.asks && !state.digits;
  return (
    <>
      {state.short !== undefined && <Unfinished short={state.short} />}
      <p className="muted">
        {alone
          ? "What's stored here opens only with your device password"
          : state.asks
            ? `What's stored here opens only with your PIN, and only while ${keeper} has its part of the key`
            : `${upper(keeper)} keeps the key to what's stored here`}
        {alone && state.account ? " or your account password" : ""}.{state.short === undefined && ` ${COPY_OPENS_NOTHING.now}`}
      </p>
      <Setting
        name={state.asks ? `If you forget your ${own}` : `If ${keeper} can't open it`}
        about={
          state.account
            ? "Your account password can open this device, while your server is reachable."
            : `Signing in to your account can't open this device.${state.pin ? "" : " Set a device password."}`
        }
      />
      <Setting
        name={state.digits ? "PIN" : "Device password"}
        about={
          state.asks
            ? "Opens the app."
            : `${state.pin ? "Opens" : "Another way in: opens"} this device even if ${keeper} and your server both can't.`
        }
      >
        <button type="button" aria-label={state.pin ? `Change ${state.digits ? "PIN" : "device password"}…` : "Set a device password…"} onClick={() => setMode("set")}>
          {state.pin ? "Change…" : "Set…"}
        </button>
      </Setting>
      <label className="toggle">
        <input
          type="checkbox"
          checked={state.asks}
          disabled={busy}
          onChange={() => {
            if (state.asks) setMode("unask");
            else if (state.pin) void send({ op: "systemSet", pin: "keep", asks: true });
            else setMode("ask");
          }}
        />
        <span>
          <strong>Ask each time the app opens</strong>
          <small className="muted">For a password or a PIN, before anything here can be read.</small>
        </span>
      </label>
      {state.asks && <LockAgain idle={state.idle} onIdle={(idle) => void run(() => saveIdle(idle).then(onChanged))} />}
      {state.asks && (state.remote || state.remoteOffered) && (
        <Setting name="Remote wipe" about={REMOTE_ABOUT}>
          <button type="button" aria-label={state.remote ? "Turn off remote wipe…" : "Turn on remote wipe…"} onClick={() => setMode("remote")}>
            {state.remote ? "Turn off…" : "Turn on…"}
          </button>
        </Setting>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <Setting
        name={`Stop using ${storage}`}
        about={`Needed before going back to version 0.9.2.${state.asks ? "" : ` Then ${COPY_OPENS_ALL}`}`}
      >
        <button type="button" aria-label={`Stop using it… (${storage})`} onClick={() => setMode("stop")}>
          Stop using it…
        </button>
      </Setting>
    </>
  );
}

/// Why the system's key store doesn't keep this device's key yet, and what
/// the person can do about it.
function KeyStoreOffer({ system, locked, onChanged }: { system: SystemState; locked: boolean; onChanged: () => Promise<void> }) {
  const [asking, setAsking] = useState(false);
  const [typed, setTyped] = useState("");
  const { busy, error, run } = useRun();
  const { state } = system;
  const kind = system.kind ?? likelyStore();
  const keeper = kind ? KEEPER[kind] : "your system";
  const storage = kind ? KEY_STORAGE[kind] : "your system's key storage";
  const own = state === "own";
  if (asking) {
    return (
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void run(async () => {
            await client.request(own ? { op: "systemUse", current: { pin: typed } } : { op: "systemUse", password: typed });
            await onChanged();
            setAsking(false);
          });
        }}
      >
        <p className="muted">
          {own ? "Your device password" : "Your account password"} is the way back in if {keeper} can't open this device one day.
        </p>
        <label>
          <span>{own ? "Device password" : "Account password"}</span>
          <input type="password" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete={own ? "off" : "current-password"} disabled={busy} autoFocus data-autofocus />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action={`Use ${storage}`} busy={busy && "Checking…"} disabled={!typed} onCancel={() => setAsking(false)} />
      </form>
    );
  }
  const about: Record<Exclude<KeyStoreState, "used">, string> = {
    waits: `${upper(storage)} starts after you quit the app and open it again.`,
    none:
      kind === "keyring"
        ? `${KEYRING_AWAY}${locked ? "" : ` Until then ${COPY_OPENS_ALL}`}`
        : `This system has no key storage the app can use${locked ? "." : `, so ${COPY_OPENS_ALL} Set a password and have it asked each time.`}`,
    failed: `${upper(storage)} didn't start this time. The app tries again after you quit it and open it again.`,
    moved: "Your account moved to another server. What's stored here is what it left behind.",
    passkey: `Your passkey locks this device, so ${storage} isn't used.`,
    room:
      system.short == null
        ? `${upper(storage)} can't start yet: the app couldn't tell how much room this device has left. Update the app, or quit it and open it again.`
        : `${freeUp(system.short)} on this device to use ${storage}, then quit the app and open it again.`,
    signedOut: "Sign in to finish protecting what's stored here.",
    recovery: "Save your recovery key first. It's the way back in if you lose your password or passkey.",
    password: `Enter your account password once, and ${keeper} keeps the key to what's stored here. ${COPY_OPENS_NOTHING.then}`,
    own: `Enter your device password once, and ${keeper} keeps the key to what's stored here. ${COPY_OPENS_NOTHING.then}`,
    noPassword: `Set a device password to use ${storage}. Your account has no password that could open this device otherwise.`,
  };
  if (state === "used") return null;
  if (state !== "password" && state !== "own") return <p className="muted">{about[state]}</p>;
  return (
    <Setting name={upper(storage)} about={about[state]}>
      <button type="button" aria-label={`Use it… (${storage})`} onClick={() => setAsking(true)}>
        Use it…
      </button>
    </Setting>
  );
}

/// Where the browser didn't say that it keeps what the app stores: what can
/// happen, what helps, and asking it again.
function KeptByBrowser() {
  const [kept, setKept] = useState(true);
  const [refused, setRefused] = useState(false);
  useEffect(() => void atRisk().then((risk) => setKept(!risk)), []);
  if (kept) return null;
  const again = async () => {
    const now = await askToKeep(true);
    setKept(now);
    setRefused(!now);
    if (now) say(`Your browser keeps what ${APP} stores now.`);
  };
  return (
    <>
      <h4 className="dialog-section">This device's data</h4>
      <p className="muted">
        {forgetsUnvisited
          ? `This browser deletes everything ${APP} stored here, your messages too, after 7 days without a visit. To keep it, add ${APP} to your Home Screen or Dock from the Share menu, and sign in there.`
          : `When this device's disk is nearly full, your browser may delete everything ${APP} stored here, your messages too. Keep more than 2 GB free, and link another device or use the desktop app.`}
      </p>
      {canAsk && !forgetsUnvisited && (
        <Setting
          name="Keep it on this device"
          about={
            firefox
              ? "Choose Allow when Firefox asks. If you blocked it, change it in the site's permissions."
              : refused
              ? `Your browser didn't agree. It may once ${APP} is installed as an app or may show notifications.`
              : `Your browser can agree not to delete it, more likely once ${APP} is installed as an app or may show notifications.`
          }
        >
          <button type="button" aria-label="Ask the browser to keep this device's data" onClick={() => void again()}>
            Ask
          </button>
        </Setting>
      )}
    </>
  );
}

/// Whether this device's stored keys are locked, and setting, changing
/// or turning off the lock: a PIN or password, a passkey, or both (the
/// PIN then the fallback). Changing it asks for the current PIN or
/// passkey, so an unlocked device left alone doesn't give its lock away.
function DeviceLock() {
  const [state, setState] = useState<LockState | null>(null);
  const [offered, setOffered] = useState(false);
  const [mode, setMode] = useState<"pin" | "passkey" | "removePasskey" | "remote" | "off" | null>(null);
  const [current, setCurrent] = useState("");
  const [pin, setPin] = useState("");
  const [again, setAgain] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // With both ways set, the passkey can prove the change instead of the PIN.
  const [byPasskey, setByPasskey] = useState(false);
  // In the apps, how the system's key store and this device stand.
  const [system, setSystem] = useState<SystemState | null>(null);
  const read = async () => {
    if (inApp) setSystem(await client.request<SystemState | null>({ op: "systemState" }).catch(() => null));
    await client.request<LockState>({ op: "lockState" }).then(setState, () => setState(null));
  };
  useEffect(() => {
    void read();
    void passkeysLikely().then(setOffered);
  }, []);
  if (!state) return null;
  const heading = <h4 className="dialog-section">{inApp ? "This device's data" : "Lock this device"}</h4>;
  if (system?.state === "used") {
    const changed = async () => {
      await read();
      dispatchEvent(new Event(LOCK_CHANGED));
    };
    return (
      <>
        {heading}
        <KeptDevice state={state} kind={system.kind} onChanged={changed} />
      </>
    );
  }
  const locked = state.pin || !!state.passkey;
  const setIdle = (idle: number | null) => {
    saveIdle(idle)
      .then(() => setState({ ...state, idle }))
      .catch((err: Error) => setError(err.message));
  };
  const close = () => {
    setMode(null);
    setCurrent("");
    setPin("");
    setAgain("");
    setError(null);
    setByPasskey(false);
  };
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (mode === "pin" && pin !== again) {
      setError("The two don't match.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      // The proof first: the PIN when one is set, else the passkey.
      const proof =
        state.pin && !byPasskey
          ? { pin: current }
          : state.passkey
            ? { prf: await lockPasskeyPrf(state.passkey.credentialId, state.passkey.salt) }
            : undefined;
      let passkey: { credentialId: string; salt: string; prf: string } | "keep" | null = state.passkey ? "keep" : null;
      if (mode === "passkey") {
        // A wrong proof is refused before the browser makes a passkey.
        if (proof) await client.request({ op: "lockCheck", current: proof });
        const salt = lockSalt();
        passkey = { ...(await makeLockPasskey(salt)), salt };
      } else if (mode === "removePasskey" || mode === "off") {
        passkey = null;
      }
      const next = mode === "pin" ? { pin } : mode === "off" ? null : state.pin ? ("keep" as const) : null;
      await client.request({
        op: "lockSet",
        current: proof,
        pin: next,
        passkey,
        ...(mode === "remote" ? { remote: !state.remote } : {}),
      });
      await read();
      dispatchEvent(new Event(LOCK_CHANGED));
      close();
    } catch (err) {
      setError(
        err instanceof Cancelled ? "The passkey wasn't used. Nothing changed." : (err as Error).message,
      );
    } finally {
      setBusy(false);
    }
  };
  const form = mode && (
    <form onSubmit={(e) => void submit(e)} className="stack">
      {mode === "pin" && (
        <p className="muted">
          Use a PIN of at least 6 digits, or a password of at least 12 characters. A password is much harder to guess for
          someone who copies this device's files. It isn't your account password, and your server never sees it. If you
          forget it, this device has to be erased and signed in again.
        </p>
      )}
      {mode === "remote" && (
        <p className="muted">
          {state.remote ? REMOTE_OFF : REMOTE_ON}
        </p>
      )}
      {mode === "passkey" && (
        <p className="muted">
          Your browser makes a passkey for this device's lock and asks for it each time the app opens.
          {state.pin ? " Your PIN or password stays as the other way in." : " If you lose it, this device has to be erased and signed in again."}
        </p>
      )}
      {state.pin && !byPasskey ? (
        <label>
          <span>Current PIN or password</span>
          <input
            type="password"
            value={current}
            onChange={(e) => setCurrent(e.target.value)}
            autoComplete="current-password"
            disabled={busy}
          />
        </label>
      ) : (
        state.passkey && <p className="muted">You'll be asked for your passkey first.</p>
      )}
      {state.pin && state.passkey && !byPasskey && (
        <button type="button" className="link" onClick={() => setByPasskey(true)} disabled={busy}>
          Use your passkey instead
        </button>
      )}
      {mode === "pin" && (
        <NewPinFields name={state.pin ? "New PIN or password" : "PIN or password"} {...{ pin, again, busy }} onPin={setPin} onAgain={setAgain} />
      )}
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
      <FormEnd
        action={
          mode === "off"
            ? "Turn off"
            : mode === "remote"
              ? state.remote
                ? "Turn off remote wipe"
                : "Turn on remote wipe"
              : mode === "removePasskey"
                ? "Remove"
                : mode === "passkey"
                  ? locked
                    ? "Add passkey"
                    : "Lock with a passkey"
                  : state.pin
                    ? "Change"
                    : locked
                      ? "Add"
                      : "Lock"
        }
        busy={busy && "Saving…"}
        danger={mode === "off" || mode === "removePasskey" || (mode === "remote" && state.remote)}
        disabled={(state.pin && !byPasskey && !current) || (mode === "pin" && (!pin || !again))}
        onCancel={close}
      />
    </form>
  );
  const ways =
    state.pin && state.passkey
      ? "a passkey, with your PIN or password as the other way in"
      : state.passkey
        ? "a passkey"
        : "a PIN or password";
  return (
    <>
      {heading}
      {system && !mode && <KeyStoreOffer system={system} locked={locked} onChanged={read} />}
      {form ??
        (locked ? (
          <>
            {state.short !== undefined && <Unfinished short={state.short} />}
            <p className="muted">
              This device is locked with {ways}. It's asked for each time the app opens, before anything kept here can
              be read.
            </p>
            {state.remote && (
              <p className="muted">
                Remote wipe is on: your home server keeps a share this device needs to unlock, which goes when a
                device you've had as long as this one, or longer, removes it from your account.
              </p>
            )}
            <LockAgain idle={state.idle} onIdle={setIdle} />
            {error && (
              <Notice kind="error">{error}</Notice>
            )}
            <Setting name="PIN or password" about={state.pin ? "Opens the app." : "Another way in, beside your passkey."}>
              <button type="button" aria-label={state.pin ? "Change PIN or password…" : "Add a PIN or password…"} onClick={() => setMode("pin")}>
                {state.pin ? "Change…" : "Add…"}
              </button>
            </Setting>
            {state.passkey && state.pin && (
              <Setting name="Passkey" about="Opens the app, with your PIN or password as the other way in.">
                <button type="button" aria-label="Remove the passkey…" onClick={() => setMode("removePasskey")}>
                  Remove…
                </button>
              </Setting>
            )}
            {!state.passkey && offered && (
              <Setting name="Passkey" about="Your fingerprint, face or security key, as another way in.">
                <button type="button" aria-label="Add a passkey…" onClick={() => setMode("passkey")}>
                  Add…
                </button>
              </Setting>
            )}
            {(state.remote || state.remoteOffered) && (
              <Setting name="Remote wipe" about={REMOTE_ABOUT}>
                <button type="button" aria-label={state.remote ? "Turn off remote wipe…" : "Turn on remote wipe…"} onClick={() => setMode("remote")}>
                  {state.remote ? "Turn off…" : "Turn on…"}
                </button>
              </Setting>
            )}
            <Setting name="Lock" about="The app opens without asking once it's off.">
              <button type="button" aria-label="Turn off the lock…" onClick={() => setMode("off")}>
                Turn off…
              </button>
            </Setting>
          </>
        ) : (
          <>
            <p className="muted">
              Ask for a PIN, a password or a passkey each time the app opens. A copy of this device's files then can't
              be opened without it, once traces of the old key are gone from them.
            </p>
            {offered && (
              <Setting name="Passkey" about="Your fingerprint, face or security key.">
                <button type="button" aria-label="Lock with a passkey…" onClick={() => setMode("passkey")}>
                  Lock…
                </button>
              </Setting>
            )}
            <Setting name="PIN or password" about="Typed each time the app opens.">
              <button type="button" aria-label="Lock with a PIN or password…" onClick={() => setMode("pin")}>
                Lock…
              </button>
            </Setting>
          </>
        ))}
    </>
  );
}

// -- Appearance -----------------------------------------------------------------

const THEMES: { value: Theme; name: string }[] = [
  { value: "system", name: "System" },
  { value: "light", name: "Light" },
  { value: "dark", name: "Dark" },
];
const SIZES: { value: TextSize; name: string }[] = [
  { value: "small", name: "Small" },
  { value: "normal", name: "Normal" },
  { value: "large", name: "Large" },
  { value: "largest", name: "Largest" },
];

function Appearance() {
  const { theme, text } = useAppearance();
  return (
    <>
      <Choice
        label="Theme"
        about="System follows this device, day and night."
        name="theme"
        value={theme}
        options={THEMES}
        onChange={(next) => setAppearance({ theme: next })}
      />
      <Choice
        label="Text size"
        about="Buttons and spaces grow with it. It adds to the size your browser is set to."
        name="text-size"
        value={text}
        options={SIZES}
        onChange={(next) => setAppearance({ text: next })}
      />
      <p className="fine">Kept on this device.</p>
    </>
  );
}

// -- Sounds, beside the notifications ---------------------------------------------

function Sounds() {
  const sounds = useSoundSettings();
  return (
    <>
      <h4 className="dialog-section">Sounds</h4>
      <label className="toggle">
        <input type="checkbox" checked={sounds.effects} onChange={(e) => setSoundSettings({ effects: e.target.checked })} />
        <span>
          <strong>Sound effects</strong>
          <small className="muted">
            A soft chime for messages that arrive while you're elsewhere, and sounds for calls, mute and deafen.
          </small>
        </span>
      </label>
      <label className="toggle">
        <input type="checkbox" checked={sounds.ring} onChange={(e) => setSoundSettings({ ring: e.target.checked })} />
        <span>
          <strong>Ring for incoming calls</strong>
          <small className="muted">Plays while a friend or a group is calling you.</small>
        </span>
      </label>
      <Setting name="Sample" about="A new message, as it sounds on this device.">
        <button type="button" aria-label="Play a sample" disabled={!sounds.effects} onClick={() => play("messageIn")}>
          Play
        </button>
      </Setting>
      <p className="fine">Kept on this device.</p>
    </>
  );
}

// -- Messages -------------------------------------------------------------------

function Messages({ home }: { home: HomeScreen | null }) {
  const previews = usePreviewSetting();
  const { busy, error, run } = useRun();
  return (
    <>
      {canPreview && (
        <label className="toggle">
          <input type="checkbox" checked={previews} onChange={(e) => setPreviewSetting(e.target.checked)} />
          <span>
            <strong>Link previews</strong>
            <small className="muted">
              Off unless you turn it on. This device then fetches the links you write and sends a preview, encrypted, with your message. The sites see
              this device's address; the people reading never fetch anything. Kept on this device.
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
            onChange={(e) => void run(() => client.request({ op: "settings", dmsAtHome: e.target.checked }))}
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
