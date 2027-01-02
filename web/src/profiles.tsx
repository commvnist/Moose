// Profiles: the pictures, status lines and descriptions people share with
// whoever reads their messages, and where this account's own profile is
// changed.

import { useEffect, useId, useState, type FormEvent, type ReactNode } from "react";
import type { Client } from "./client";
import { Avatar } from "./ui/Avatar";
import { chosenPicture, smallUrl } from "./paint";
import { NAME_MAX } from "./shared/ownName";
import { PROFILE_ABOUT_MAX, PROFILE_PICTURE_MAX } from "./shared/protocol";
import { Notice } from "./ui/Notice";
import { SectionEnd } from "./ui/SettingsSurface";
import { Profiles, useProfile, type Shown } from "./profileStore";

export { Profiles, useProfile };
export type { Shown };

function sameBytes(a: Uint8Array | null, b: Uint8Array | null): boolean {
  if (a === null || b === null) return a === b;
  return a.length === b.length && a.every((x, i) => x === b[i]);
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
  const bitmap = await chosenPicture(file);
  if (!bitmap) throw new Error("That file isn't a picture this browser can open.");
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

/// What this account's person is called, their picture and description: a
/// section of the settings.
export function ProfileSettings({
  client,
  profiles,
  id,
  called,
}: {
  client: Client;
  profiles: Profiles;
  /// This account, hex.
  id: string;
  called: string;
}) {
  const shown = useProfile(profiles, id);
  const kept = {
    name: called,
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
    const url = smallUrl(mine.bytes as Uint8Array<ArrayBuffer>);
    setPreview(url);
    return () => {
      if (url) URL.revokeObjectURL(url);
    };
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
        name,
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
        <Avatar name={name} of={id} size="large" picture={mine === undefined ? shown?.picture : mine && preview} />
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
        <span>Your name</span>
        <input value={name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} maxLength={NAME_MAX} disabled={busy} />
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
        These are end-to-end encrypted: members of your community and your friends see them, and no server does. A
        community may not let members change their name there, and a moderator can change it.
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
