// Profiles: the pictures, status lines and descriptions people share with
// whoever reads their messages, and the dialogs that change this account's
// own profile and recovery key.

import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import type { Client } from "./client";
import { Dialog } from "./Manage";
import {
  PROFILE_ABOUT_MAX,
  PROFILE_PICTURE_MAX,
  PROFILE_STATUS_MAX,
  type Profile,
} from "./protocol";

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
  const all = useSyncExternalStore(profiles.subscribe, profiles.snapshot);
  return address ? (all[address] ?? null) : null;
}

/// A profile's status line and description, where it has them.
export function ProfileDetails({ shown }: { shown: Shown | null }) {
  if (!shown || (!shown.profile.status && !shown.profile.about)) return null;
  return (
    <div className="profile-details">
      {shown.profile.status && <p className="profile-status">{shown.profile.status}</p>}
      {shown.profile.about && <p className="profile-about">{shown.profile.about}</p>}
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

/// Changes this account's display name, picture, status line and
/// description.
export function EditProfile({
  client,
  profiles,
  address,
  displayName,
  onClose,
}: {
  client: Client;
  profiles: Profiles;
  address: string;
  displayName: string;
  onClose: () => void;
}) {
  const current = useProfile(profiles, address);
  const [name, setName] = useState(displayName);
  const [status, setStatus] = useState(current?.profile.status ?? "");
  const [about, setAbout] = useState(current?.profile.about ?? "");
  const [picture, setPicture] = useState<{ bytes: Uint8Array; type: string } | null>(
    current?.profile.picture && current.profile.pictureType
      ? { bytes: current.profile.picture, type: current.profile.pictureType }
      : null,
  );
  const [preview, setPreview] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!picture) {
      setPreview(null);
      return;
    }
    const url = URL.createObjectURL(new Blob([picture.bytes as Uint8Array<ArrayBuffer>], { type: picture.type }));
    setPreview(url);
    return () => URL.revokeObjectURL(url);
  }, [picture]);

  async function choose(file: File | undefined) {
    if (!file) return;
    setError(null);
    try {
      setPicture(await shrinkPicture(file));
    } catch (e) {
      setError((e as Error).message);
    }
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!name.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await client.request({
        op: "saveProfile",
        displayName: name,
        status,
        about,
        picture: picture?.bytes ?? null,
        pictureType: picture?.type ?? null,
      });
      onClose();
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  }

  return (
    <Dialog title="Your profile" onClose={onClose}>
      <form className="stack" onSubmit={save}>
        <div className="profile-picture-row">
          {preview ? (
            <img className="avatar large" src={preview} alt="Your picture" />
          ) : (
            <span className="avatar large" aria-hidden="true">
              {[...name.trim()][0]?.toUpperCase() ?? "?"}
            </span>
          )}
          <div className="stack">
            <label className="button-like">
              <span>{picture ? "Change picture" : "Add a picture"}</span>
              <input
                type="file"
                accept="image/*"
                className="visually-hidden"
                disabled={busy}
                onChange={(e) => void choose(e.target.files?.[0])}
              />
            </label>
            {picture && (
              <button type="button" className="link" disabled={busy} onClick={() => setPicture(null)}>
                Remove picture
              </button>
            )}
          </div>
        </div>
        <label>
          <span>Display name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} maxLength={64} disabled={busy} />
        </label>
        <label>
          <span>Status</span>
          <input
            value={status}
            onChange={(e) => setStatus(e.target.value)}
            maxLength={PROFILE_STATUS_MAX}
            placeholder="What are you up to?"
            disabled={busy}
          />
        </label>
        <label>
          <span>About you</span>
          <textarea
            value={about}
            onChange={(e) => setAbout(e.target.value)}
            maxLength={PROFILE_ABOUT_MAX}
            rows={4}
            disabled={busy}
          />
        </label>
        <p className="fine">
          Your picture, status and description are end-to-end encrypted: only people who can read your messages see
          them. Your display name is public, so people can find you by your address.
        </p>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onClose} disabled={busy}>
            Cancel
          </button>
          <button className="primary" type="submit" disabled={busy || !name.trim()}>
            {busy ? "Saving…" : "Save"}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/// Replaces the account's recovery key with a new one, which then shows
/// for saving. Needs the current key, unless this device still shows the
/// one it made.
export function NewRecoveryKey({
  client,
  holdsCurrent,
  onClose,
}: {
  client: Client;
  holdsCurrent: boolean;
  onClose: () => void;
}) {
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
      onClose();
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
          current key for this. The new one shows at the top of the app for you to save.
        </p>
        <p>
          The old key always opens copies made before now. Changing your keys makes what is in them useless for signing
          in as you: do that next, under Friends › Your devices, if someone else may have it. In communities on other
          servers the old key keeps some power even then, until you leave and join again.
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
              Without it, no one can change the recovery key, not even you: that keeps a stolen device from locking
              you out.
            </small>
          </label>
        )}
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onClose} disabled={busy}>
            Cancel
          </button>
          <button className="primary" type="submit" disabled={busy || (!holdsCurrent && !current.trim())}>
            {busy ? "Making a new key…" : "Make a new recovery key"}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
