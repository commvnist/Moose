// Profiles: the pictures, status lines and descriptions people share with
// whoever reads their messages, and where this account's own profile and
// recovery key are changed.

import { useEffect, useId, useState, useSyncExternalStore, type FormEvent, type ReactNode } from "react";
import type { Client } from "./client";
import type { Screen } from "./protocol";
import { Dialog } from "./ui/Dialog";
import { Avatar } from "./ui/Avatar";
import {
  PROFILE_ABOUT_MAX,
  PROFILE_PICTURE_MAX,
  type Profile,
} from "./protocol";
import { FormEnd } from "./ui/FormEnd";
import { Notice } from "./ui/Notice";
import { SectionEnd } from "./ui/SettingsSurface";

/// A profile as shown: its picture as an object URL.
export interface Shown {
  profile: Profile;
  picture: string | null;
}

function sameBytes(a: Uint8Array | null, b: Uint8Array | null): boolean {
  if (a === null || b === null) return a === b;
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

function same(a: Profile, b: Profile): boolean {
  return (
    a.status === b.status &&
    a.about === b.about &&
    a.pictureType === b.pictureType &&
    sameBytes(a.picture, b.picture)
  );
}

/// The profiles the worker could open, kept for the page, each picture
/// made an object URL once and released when it changes or goes.
export class Profiles {
  private shown: Record<string, Shown> = {};
  private listeners = new Set<() => void>();

  constructor(client: Client) {
    client.onProfiles((next) => this.take(next));
  }

  private take(next: Record<string, Profile>) {
    const shown: Record<string, Shown> = {};
    for (const [address, profile] of Object.entries(next)) {
      const before = this.shown[address];
      if (before && same(before.profile, profile)) {
        shown[address] = before;
        continue;
      }
      const picture =
        profile.picture && profile.pictureType
          ? URL.createObjectURL(new Blob([profile.picture as Uint8Array<ArrayBuffer>], { type: profile.pictureType }))
          : null;
      shown[address] = { profile, picture };
    }
    for (const [address, before] of Object.entries(this.shown)) {
      if (before.picture && shown[address]?.picture !== before.picture) URL.revokeObjectURL(before.picture);
    }
    this.shown = shown;
    for (const listener of this.listeners) listener();
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  snapshot = () => this.shown;
}

export function useProfile(profiles: Profiles, address: string | undefined): Shown | null {
  // Its own alone: a page may show thousands of people, and theirs come one
  // after another.
  return useSyncExternalStore(profiles.subscribe, () => (address && profiles.snapshot()[address]) || null);
}

/// Someone's status line, as `line` shows it, and their profile's description,
/// where they have them.
export function ProfileDetails({ shown, line }: { shown: Shown | null; line: ReactNode }) {
  if (!line && !shown?.profile.about) return null;
  return (
    <div className="profile-details">
      {line}
      {shown?.profile.about && <p className="profile-about">{shown.profile.about}</p>}
    </div>
  );
}

/// The largest side of a profile picture, in pixels.
const PICTURE_SIDE = 128;

/// `file` cropped to a centred square and scaled to a small picture,
/// within the size a profile holds: WebP where the browser makes it, else
/// JPEG, at falling quality until it fits.
async function shrinkPicture(file: File): Promise<{ bytes: Uint8Array; type: string }> {
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    throw new Error("That file isn't a picture this browser can open.");
  }
  const side = Math.min(bitmap.width, bitmap.height);
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = Math.min(PICTURE_SIDE, side);
  const context = canvas.getContext("2d");
  if (!context) throw new Error("This browser can't resize pictures.");
  context.drawImage(
    bitmap,
    (bitmap.width - side) / 2,
    (bitmap.height - side) / 2,
    side,
    side,
    0,
    0,
    canvas.width,
    canvas.height,
  );
  bitmap.close();
  for (const type of ["image/webp", "image/jpeg"]) {
    for (const quality of [0.85, 0.7, 0.5]) {
      const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, type, quality));
      // A browser that can't encode the type gives PNG instead.
      if (!blob || blob.type !== type) break;
      if (blob.size <= PROFILE_PICTURE_MAX) return { bytes: new Uint8Array(await blob.arrayBuffer()), type };
    }
  }
  throw new Error("That picture couldn't be made small enough. Try another.");
}

/// This account's display name, picture and description: a
/// section of the settings.
export function ProfileSettings({
  client,
  profiles,
  address,
  displayName,
}: {
  client: Client;
  profiles: Profiles;
  address: string;
  displayName: string;
}) {
  const shown = useProfile(profiles, address);
  const kept = {
    name: displayName,
    about: shown?.profile.about ?? "",
    picture:
      shown?.profile.picture && shown.profile.pictureType
        ? { bytes: shown.profile.picture, type: shown.profile.pictureType }
        : null,
  };
  // What was changed here and not yet saved; the rest follows the profile,
  // which another device may change meanwhile.
  const [draft, setDraft] = useState<Partial<typeof kept>>({});
  const { name, about, picture } = { ...kept, ...draft };
  const changed =
    name.trim() !== kept.name ||
    about.trim() !== kept.about ||
    !sameBytes(picture?.bytes ?? null, kept.picture?.bytes ?? null);
  const [preview, setPreview] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const form = useId();

  const mine = draft.picture;
  useEffect(() => {
    if (!mine) return;
    const url = URL.createObjectURL(new Blob([mine.bytes as Uint8Array<ArrayBuffer>], { type: mine.type }));
    setPreview(url);
    return () => URL.revokeObjectURL(url);
  }, [mine]);

  async function choose(file: File | undefined) {
    if (!file) return;
    setError(null);
    try {
      const next = await shrinkPicture(file);
      setDraft((d) => ({ ...d, picture: next }));
    } catch (e) {
      setError((e as Error).message);
    }
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!name.trim() || !changed || busy) return;
    setBusy(true);
    setError(null);
    try {
      await client.request({
        op: "saveProfile",
        displayName: name,
        // Written elsewhere (Status.tsx): what an older app put here stays.
        status: shown?.profile.status ?? "",
        about,
        picture: picture?.bytes ?? null,
        pictureType: picture?.type ?? null,
      });
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="stack" id={form} onSubmit={(e) => void save(e)}>
      <div className="profile-picture-row">
        <Avatar name={name} of={address} size="large" picture={mine === undefined ? shown?.picture : mine && preview} />
        <div className="stack">
          <label className="button-like">
            <span>{picture ? "Change picture" : "Add a picture"}</span>
            <input
              type="file"
              accept="image/*"
              className="visually-hidden"
              disabled={busy}
              onChange={(e) => {
                void choose(e.target.files?.[0]);
                // The same file can be chosen again after "Undo changes".
                e.target.value = "";
              }}
            />
          </label>
          {picture && (
            <button type="button" className="link" disabled={busy} onClick={() => setDraft({ ...draft, picture: null })}>
              Remove picture
            </button>
          )}
        </div>
      </div>
      <label>
        <span>Display name</span>
        <input value={name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} maxLength={64} disabled={busy} />
      </label>
      <label>
        <span>About you</span>
        <textarea
          value={about}
          onChange={(e) => setDraft({ ...draft, about: e.target.value })}
          maxLength={PROFILE_ABOUT_MAX}
          rows={4}
          disabled={busy}
        />
      </label>
      <p className="fine">
        Your picture and description are end-to-end encrypted: only people who can read your messages see them.
        Your display name is public, so people can find you by your address.
      </p>
      {error && <Notice kind="error">{error}</Notice>}
      <SectionEnd
        form={form}
        changed={changed}
        busy={busy}
        disabled={!name.trim()}
        onUndo={() => {
          setDraft({});
          setError(null);
        }}
      />
    </form>
  );
}

/// Replaces the account's recovery key with a new one, which then shows
/// for saving. Needs the current key, unless this device still shows the
/// one it made.
export function NewRecoveryKey({
  client,
  state,
  onMade,
  onClose,
}: {
  client: Client;
  state: Screen["recoveryState"];
  onMade: () => void;
  onClose: () => void;
}) {
  const holdsCurrent = state === "plain";
  const [current, setCurrent] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!holdsCurrent && !current.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await client.request({ op: "changeRecovery", recovery: holdsCurrent ? "" : current });
      onMade();
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  }

  return (
    <Dialog title="New recovery key" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <p>
          Make a new recovery key if one of your copies is missing, or if someone else may have seen it. You need the
          current key for this. The new one shows next for you to save.
        </p>
        <p>
          The old key still opens copies made before now. If someone else may have it, change your keys next, under Settings ›
          Privacy and security: what's in those copies can't sign in as you after that. In communities on other servers,
          leave and join again too.
        </p>
        <p className="muted">
          Servers that haven't updated to this version yet won't let this account sign in after the change, until they
          do.
        </p>
        {holdsCurrent ? (
          <p className="muted">This device still has your current recovery key, so you don't need to enter it.</p>
        ) : (
          <label>
            <span>Your current recovery key</span>
            <input
              value={current}
              onChange={(e) => setCurrent(e.target.value)}
              autoComplete="off"
              spellCheck={false}
              disabled={busy}
            />
            <small className="muted">
              {state === "copy" && "“Save…” beside your recovery key shows it. "}
              Without it, no one can change the recovery key, not even you: that keeps a stolen device from locking
              you out.
              {state !== "copy" &&
                " If you lost it, look under Settings › Privacy and security on your other devices: one may still have it. If not, your password or passkey is your only way in, and only a new account has a recovery key again."}
            </small>
          </label>
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <FormEnd
          action="Make a new key"
          busy={busy && "Making it…"}
          disabled={!holdsCurrent && !current.trim()}
          onCancel={onClose}
        />
      </form>
    </Dialog>
  );
}
