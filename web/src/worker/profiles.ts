// Profiles: sealing, reading and keeping them, and the keys that open them.
// What the account's person is called is called.ts's.

import { b64, unb64 } from "../shared/bytes";
import { PROFILE_ABOUT_MAX, PROFILE_PICTURE_MAX, PROFILE_PICTURE_TYPES, PROFILE_STATUS_MAX, type Profile, type Push, type View } from "../shared/protocol";
import { refusalOf } from "../shared/refusal";
import { profileBatches } from "../shared/profileBatches";
import { olderIn, type VaultSync } from "../shared/vault";
import { Problem } from "../problem";
import { vault_key, vault_open, vault_seal } from "../wasm/moose_wasm.js";
import { hub as up } from "./hub";
import { blocked } from "./people";
import { allSpaces, conn, me, saved } from "./state";

/// What reading and storing profiles asks of worker.ts.
interface Doors {
  vault: Pick<VaultSync<string>, "list" | "make">;
  authed: (token: string, method: string, path: string, body?: unknown) => Promise<Response>;
}
let doors: Doors;

/// Sets up the profiles; before this, none is read or stored.
export function startProfiles(from: Doors) {
  doors = from;
}

/// Every profile is sealed padded to this size, so its length tells the
/// server nothing of what it holds.
const PROFILE_PADDED = 48 * 1024;

/// A profile is read again after this long, when it is still wanted.
const PROFILE_FRESH_MS = 10 * 60_000;

/// How long after one reading a new key has a profile read again.
const PROFILE_AGAIN_MS = 60_000;

/// How long the first of several profiles read waits for the others.
const PROFILES_TOGETHER_MS = 100;

/// People whose profile keys are kept at most; past it, the oldest go.
const PROFILE_KEYS_KEPT = 5000;

/// Profiles read and opened (null: none, or it didn't open), by account, hex.
const profiles = new Map<string, { at: number; profile: Profile | null }>();
/// What has been read, for who only looks.
export const profilesRead: ReadonlyMap<string, { at: number; profile: Profile | null }> = profiles;

/// Members whose profile is to be asked for, and with what key and when those
/// asked for now were. One whose answer never came is asked for again.
const due = new Set<string>();
const asked = new Map<string, { key: string; at: number }>();
const ASKED_FOR_MS = 60_000;

/// How long those to be asked for are gathered: at least this, and as much
/// again at random. Asked for one by one, the server would see each name by
/// itself, right after the message that brought its key.
const PROFILES_GATHER_MS = 1500;

/// What a profile is sealed for: the account it belongs to, so one
/// account's sealed profile never opens as another's.
function profileLabel(id: string): string {
  return `profile ${id}`;
}

const isOwn = (id: string) => id === me?.hex;

function sealProfile(key: string, id: string, profile: Profile): Uint8Array {
  const body = new TextEncoder().encode(
    JSON.stringify({
      status: profile.status,
      about: profile.about,
      picture: profile.picture ? b64(profile.picture) : null,
      pictureType: profile.picture ? profile.pictureType : null,
    }),
  );
  if (body.length > PROFILE_PADDED) throw new Problem("This profile is too large. Use a smaller picture.");
  const padded = new Uint8Array(PROFILE_PADDED);
  padded.set(body);
  return unb64(vault_seal(key, profileLabel(id), padded));
}

/// A sealed profile opened with `key`, keeping only what the app shows:
/// text within its limits and a picture of an allowed type and size.
function openProfile(key: string, id: string, sealed: Uint8Array): Profile | null {
  let opened: Uint8Array;
  try {
    opened = vault_open(key, profileLabel(id), b64(sealed));
  } catch {
    return null;
  }
  let end = opened.length;
  while (end > 0 && opened[end - 1] === 0) end--;
  let parsed: { status?: unknown; about?: unknown; picture?: unknown; pictureType?: unknown };
  try {
    parsed = JSON.parse(new TextDecoder().decode(opened.subarray(0, end))) as typeof parsed;
  } catch {
    return null;
  }
  const text = (value: unknown, max: number) => (typeof value === "string" ? value.slice(0, max) : "");
  let picture: Uint8Array | null = null;
  let pictureType: string | null = null;
  if (typeof parsed.picture === "string" && PROFILE_PICTURE_TYPES.includes(parsed.pictureType as string)) {
    try {
      const bytes = unb64(parsed.picture);
      if (bytes.length <= PROFILE_PICTURE_MAX) {
        picture = bytes;
        pictureType = parsed.pictureType as string;
      }
    } catch {
      // Not base64: no picture.
    }
  }
  return {
    status: text(parsed.status, PROFILE_STATUS_MAX),
    about: text(parsed.about, PROFILE_ABOUT_MAX),
    picture,
    pictureType,
  };
}

/// The key that opens the profile of the account `id`: this account's own, or
/// one their messages carried.
function profileKeyOf(id: string): string | null {
  if (!saved) return null;
  if (isOwn(id)) return saved.profileKey ?? null;
  return saved.profileKeys?.[id] ?? null;
}

/// Keeps the profile key that a message from the account `id` (hex) carried.
/// Their profile is read again when the key is new, though not for each of many
/// keys in a row.
export function learnProfileKey(id: string, key: string) {
  if (!saved || isOwn(id) || saved.profileKeys?.[id] === key) return;
  const keys = (saved.profileKeys ??= {});
  delete keys[id];
  keys[id] = key;
  const ids = Object.keys(keys);
  for (const old of ids.slice(0, Math.max(0, ids.length - PROFILE_KEYS_KEPT))) delete keys[old];
  void up.persist();
  const read = profiles.get(id);
  if (read && Date.now() - read.at < PROFILE_AGAIN_MS) {
    // Due once that long has passed.
    profiles.set(id, { at: read.at - PROFILE_FRESH_MS + PROFILE_AGAIN_MS, profile: null });
    return;
  }
  profiles.delete(id);
  askProfile(id);
}

/// Reads this account's profile, and those of the members of the community
/// `view`, that aren't fresh. The server gives no others'.
export function wantProfiles(view: View | null) {
  if (!saved || !me) return;
  const now = Date.now();
  const fresh = (id: string) => now - (profiles.get(id)?.at ?? -PROFILE_FRESH_MS) < PROFILE_FRESH_MS;
  if (!fresh(me.hex)) void readOwnProfile();
  for (const m of view?.community?.members ?? []) if (!isOwn(m.id) && !fresh(m.id)) askProfile(m.id);
}

/// This account's own profile, which its server knows this device to read.
export async function readOwnProfile() {
  const key = saved?.profileKey;
  if (!key || !saved?.token || !me || ownRead) return;
  const id = me.hex;
  ownRead = true;
  const before = profiles.get(id);
  try {
    const response = await doors.authed(saved.token, "GET", "/v1/account/profile");
    if (response.status !== 200 && response.status !== 404) return;
    const profile = response.status === 200 ? openProfile(key, id, new Uint8Array(await response.arrayBuffer())) : null;
    // Saved, or its key replaced, since this was asked: the answer is older.
    if (profiles.get(id) !== before) return;
    profiles.set(id, { at: Date.now(), profile });
    profilesCome();
  } catch {
    // Unreachable for now: asked again when next wanted.
  } finally {
    ownRead = false;
  }
}
let ownRead = false;

let gathering: ReturnType<typeof setTimeout> | null = null;

/// Has the profile of the member `id` asked for with others', where its key
/// is held.
function askProfile(id: string) {
  const key = profileKeyOf(id);
  if (!key || isOwn(id)) return;
  const before = asked.get(id);
  if (before?.key === key && Date.now() - before.at < ASKED_FOR_MS) return;
  due.add(id);
  gathering ??= setTimeout(askGathered, PROFILES_GATHER_MS * (1 + Math.random()));
}

function askGathered() {
  gathering = null;
  const wanted = [...due];
  due.clear();
  const c = conn;
  const members = (c?.screen.view?.community?.members ?? []).map((m) => m.id).filter((id) => !isOwn(id));
  // Without a connection they are asked for once they are wanted again.
  if (!c?.session || !saved) return;
  const at = Date.now();
  try {
    for (const batch of profileBatches(wanted, members)) {
      for (const id of batch) asked.set(id, { key: profileKeyOf(id) ?? "", at });
      c.session.load_profiles(batch, at);
    }
    up.after(c);
  } catch (error) {
    console.warn("moose: profiles couldn't be asked for:", error);
  }
}

/// The profiles of `asked` came, or none of them did.
export function profilesCame(event: { asked: string[]; came: { id: string; sealed: string }[] | null }) {
  const at = Date.now();
  const came = event.came && new Map(event.came.map((p) => [p.id, p.sealed]));
  for (const id of event.asked) {
    const with_ = asked.get(id)?.key;
    // Where none came, it is left as asked for, and so not at once again.
    if (!came) continue;
    asked.delete(id);
    const key = profileKeyOf(id);
    if (!key) continue;
    const sealed = came.get(id);
    const profile = sealed ? openProfile(key, id, unb64(sealed)) : null;
    // The key came meanwhile, and the profile sealed with it perhaps after.
    if (!profile && with_ && with_ !== key) askProfile(id);
    else profiles.set(id, { at, profile });
  }
  profilesCome();
}

/// Tells the page of the profiles read lately, all in one go: a large
/// community has a thousand, each push holds every one of them with its
/// picture, and the page draws all their places again for each.
let comingProfiles: ReturnType<typeof setTimeout> | null = null;

function profilesCome() {
  comingProfiles ??= setTimeout(() => {
    comingProfiles = null;
    if (saved) pushProfiles();
  }, PROFILES_TOGETHER_MS);
}

export function pushProfiles() {
  const shown: Record<string, Profile> = {};
  const hidden = blocked();
  for (const [id, { profile }] of profiles) if (profile && !hidden.has(id)) shown[id] = profile;
  postMessage({ type: "profiles", profiles: shown } satisfies Push);
}

/// This account's profile key, from this device or the vault; made and
/// saved to the vault when `make` and the account has none yet.
export async function ownProfileKey(make: boolean): Promise<string | null> {
  if (!saved) return null;
  if (saved.profileKey) return saved.profileKey;
  if (!saved.vaultKey || !saved.token) return null;
  const read = async () => {
    const listing = await doors.vault.list();
    if (!listing) throw new Problem("Your server didn't give your profile's key. Try again in a moment.");
    const item = listing.counts.has("profile") && listing.items.find((i) => i.item === "profile");
    return { listing, text: item ? item.text : null };
  };
  let { listing, text } = await read();
  if (!text && make) {
    // A second key would hide the profile from those who hold the first.
    if (olderIn(listing).some((item) => item === "profile" || item === "index")) {
      throw new Problem("Your server didn't give your profile's key, which it should have. Try again in a moment.");
    }
    // Where another device made one first, that is used.
    await doors.vault.make("profile", JSON.stringify({ key: vault_key() }));
    ({ text } = await read());
    if (!text) throw new Problem("Your server didn't keep your profile's key. Try again in a moment.");
  }
  if (text) setProfileKey((JSON.parse(text) as { key: string }).key);
  await up.persist();
  return saved.profileKey ?? null;
}

export function setProfileKey(key: string) {
  if (!saved) return;
  saved.profileKey = key;
  for (const k of conn ? [conn, ...allSpaces()] : []) k.session?.set_profile_key(key);
}

/// Stores again the profile the account had before it was made again here.
export async function storeKeptProfile() {
  const kept = saved?.profileToStore;
  if (!kept || !saved?.token || !me) return;
  try {
    // One the server already holds (saved on another device since) is
    // newer: the kept one goes.
    const held = await doors.authed(saved.token, "GET", "/v1/account/profile");
    if (held.status !== 200 && held.status !== 404) throw new Error(`reading the profile answered ${held.status}`);
    if (held.status === 404 && saved?.profileToStore === kept) {
      await storeProfile({ ...kept, picture: kept.picture ? unb64(kept.picture) : null });
    }
  } catch (error) {
    console.warn("moose: the profile wasn't stored again yet:", error);
    return;
  }
  if (saved?.profileToStore === kept) {
    delete saved.profileToStore;
    await up.persist();
  }
}

/// Seals `profile` for this account and stores it at its home.
export async function storeProfile(profile: Profile) {
  const key = await ownProfileKey(true);
  if (!key || !saved?.token || !me) throw new Problem("Sign in again on this device to change your profile.");
  const id = me.hex;
  const response = await doors.authed(saved.token, "PUT", "/v1/account/profile", sealProfile(key, id, profile));
  if (!response.ok) throw new Problem(await refusalOf(response, "Your server"));
  profiles.set(id, { at: Date.now(), profile });
  pushProfiles();
}

/// Reads this account's profile again now, keeping what was read meanwhile.
export async function readOwnProfileAnew() {
  if (!me) return;
  const before = profiles.get(me.hex);
  profiles.set(me.hex, { at: 0, profile: before?.profile ?? null });
  await readOwnProfile();
}
