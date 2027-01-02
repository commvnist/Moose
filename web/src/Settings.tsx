// Your own settings: one frame with a list of sections, opened from your
// name at the sidebar's foot and, on a phone, from your picture in the top
// bar.

import { useState, type ReactNode } from "react";
import { setAppearance, useAppearance, type TextSize, type Theme } from "./appearance";
import { CopyIcon } from "./icons/index";
import { ShortcutsList } from "./Keyboard";
import { Setting } from "./ui/Setting";
import { CustomEmojiSettings } from "./MessageParts";
import { NotificationSettings } from "./notify";
import { PrivacySettings } from "./Privacy";
import { ProfileSettings } from "./profiles";
import type { HomeScreen, Screen } from "./shared/protocol";
import { client, profiles } from "./session";
import { StatusRow } from "./Status";
import { play, setSoundSettings, useSoundSettings } from "./sounds";
import { DeleteAccount, SignOut } from "./SignIn";
import { CopyButton, useCopy } from "./ui/Copy";
import { SettingsSurface, type Section } from "./ui/SettingsSurface";
import { Choice, VoiceSettingsSection } from "./VoiceSettings";
import { YourServer } from "./YourServer";
import { PARTS, useSettingsOpen, type Part, type Place } from "./settingsState";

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
  const [open, setOpen] = useState<"out" | "delete" | null>(null);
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
