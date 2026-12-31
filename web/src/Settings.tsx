// Your own settings: one frame with a list of sections, opened from your
// name at the sidebar's foot and, on a phone, from your picture in the top
// bar.

import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { setAppearance, useAppearance, type TextSize, type Theme } from "./appearance";
import { CopyIcon } from "./icons/index";
import { ShortcutsList } from "./Keyboard";
import { desktop } from "./desktop";
import { originOf, serverName, splitDoor } from "./shared/links";
import { Setting } from "./ui/Setting";
import { CustomEmojiSettings } from "./MessageParts";
import { APP } from "./shared/name";
import { NotificationSettings, unsubscribe } from "./notify";
import { useWayIn } from "./WayIn";
import { phoneMove } from "./phoneMove";
import { PrivacySettings } from "./Privacy";
import { ProfileSettings } from "./profiles";
import type { HomeScreen, Screen, ServerTab } from "./shared/protocol";
import { client, profiles } from "./session";
import { inApp, inPhoneApp } from "./system";
import { StatusRow } from "./Status";
import { play, setSoundSettings, useSoundSettings } from "./sounds";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, wordsOf } from "./ui/Notice";
import { DeleteAccount, SignOut } from "./SignIn";
import { CopyButton, useCopy } from "./ui/Copy";
import { SettingsSurface, type Section } from "./ui/SettingsSurface";
import { Choice, VoiceSettingsSection } from "./VoiceSettings";
import { YourServer } from "./YourServer";
import { PARTS, useRun, useSettingsOpen, type Part, type Place } from "./settingsState";

const partOf = (place: Place | null) => (place !== null && place in PARTS ? (place as Part) : null);

/// Shown while `openSettings` has them open; once, beside the app's pages,
/// so they stay when a pane is hidden.
export function OwnSettings({ screen }: { screen: Screen }) {
  const [at, close] = useSettingsOpen();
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
    { id: "privacy", name: "Privacy and security", body: <PrivacySettings screen={screen} at={partOf(at)} /> },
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
    { id: "emoji", name: "Emoji", body: <CustomEmojiSettings /> },
    ...(home?.hostState ? [{ id: "server", name: "Your server", body: <YourServer state={home.hostState} /> }] : []),
    // Not where there are no keys to press.
    ...(matchMedia("(any-pointer: fine)").matches ? [{ id: "shortcuts", name: "Shortcuts", body: <ShortcutsList /> }] : []),
  ];
  return <SettingsSurface title="Settings" sections={sections} start={partOf(at) ? "privacy" : at} onClose={close} />;
}

// -- Account --------------------------------------------------------------------

function AccountSettings({ home, screen }: { home: HomeScreen; screen: Screen }) {
  const [open, setOpen] = useState<"move" | "out" | "delete" | null>(null);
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
          changing your keys, in Settings › Privacy and security, takes that back.
          {loses && ` What this device doesn't have of your saved lists (${loses}) is then gone for good.`}
        </p>
        {let_ === null ? (
          <>
            {way.fields(busy)}
            <p className="fine">Have none of them? Set a new password first, under Privacy and security. That takes three days.</p>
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
      <HandOver host={chosen.host} home={home} loses={loses ?? null} canTell={canTell} onGo={() => void handOver(chosen).catch((e: unknown) => setError(wordsOf(e)))} onClose={() => setChosen(null)} />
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
                  <button type="button" disabled={(canTell && !mayMove) || loses === undefined} onClick={() => void moveTo(s.host).catch((e: unknown) => setError(wordsOf(e)))}>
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
