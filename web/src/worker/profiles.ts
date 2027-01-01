// Profiles: sealing, reading and keeping them, and the keys that open them.
// Saving this account's own changes its identity document, and is worker.ts's.

import { b64, b64OfHex, unb64 } from "../shared/bytes";
import { domainOf, serverName } from "../shared/links";
import { PROFILE_ABOUT_MAX, PROFILE_PICTURE_MAX, PROFILE_PICTURE_TYPES, PROFILE_STATUS_MAX, type Profile, type Push, type View } from "../shared/protocol";
import { refusalOf } from "../shared/refusal";
import { present } from "../shared/standing";
import { olderIn, type VaultSync } from "../shared/vault";
import { fetch } from "../shared/ways";
import { Problem } from "../problem";
import { vault_key, vault_open, vault_seal } from "../wasm/moose_wasm.js";
import { info, keysOf, homeName, addressOf } from "./document";
import { hub as up } from "./hub";
import { blocked, homeAway, noteHomeAway } from "./people";
import { allConns, allSpaces, findSpace, saved } from "./state";

/// What reading and storing profiles asks of worker.ts.
interface Doors {
  verified: (address: string, identity: string) => Promise<boolean>;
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

/// Profiles read and opened (null: none, or it didn't open), by address.
const profiles = new Map<string, { at: number; profile: Profile | null }>();
/// What has been read, for who only looks.
export const profilesRead: ReadonlyMap<string, { at: number; profile: Profile | null }> = profiles;

const profileReads = new Set<string>();

/// What a profile is sealed for: the address it belongs to, so one
/// account's sealed profile never opens as another's.
function profileLabel(address: string): string {
  return `profile ${address}`;
}

function sealProfile(key: string, address: string, profile: Profile): Uint8Array {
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
  return unb64(vault_seal(key, profileLabel(address), padded));
}

/// A sealed profile opened with `key`, keeping only what the app shows:
/// text within its limits and a picture of an allowed type and size.
function openProfile(key: string, address: string, sealed: Uint8Array): Profile | null {
  let opened: Uint8Array;
  try {
    opened = vault_open(key, profileLabel(address), b64(sealed));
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

/// The key that opens `address`'s profile: this account's own, or one
/// their messages carried.
function profileKeyOf(address: string): string | null {
  if (!saved) return null;
  if (address === addressOf(saved)) return saved.profileKey ?? null;
  return saved.profileKeys?.[address] ?? null;
}

/// Keeps the profile key a message from `identity` (hex), who says to have
/// `address`, carried, once that address's home says so too: anyone may claim
/// another's. Their profile is read again when the key is new, though not
/// for each of many keys in a row.
export async function learnProfileKey(address: string, identity: string, key: string) {
  const news = () => saved && address !== info(keysOf(saved).document).address && saved.profileKeys?.[address] !== key;
  const who = b64OfHex(identity);
  if (!who || !news() || !(await doors.verified(address, who)) || !saved || !news()) return;
  const keys = (saved.profileKeys ??= {});
  delete keys[address];
  keys[address] = key;
  const addresses = Object.keys(keys);
  for (const old of addresses.slice(0, Math.max(0, addresses.length - PROFILE_KEYS_KEPT))) delete keys[old];
  void up.persist();
  const read = profiles.get(address);
  if (read && Date.now() - read.at < PROFILE_AGAIN_MS) {
    // Due once that long has passed.
    profiles.set(address, { at: read.at - PROFILE_FRESH_MS + PROFILE_AGAIN_MS, profile: null });
    return;
  }
  profiles.delete(address);
  void readProfile(address);
}

/// Reads the profiles of the people shown (this account, friends, the
/// members of `view` and of the open conversation) that aren't fresh.
export function wantProfiles(view: View | null, selected: string | null) {
  if (!saved) return;
  const wanted = new Set<string>([info(keysOf(saved).document).address]);
  for (const f of present(saved.friends)) wanted.add(f.address);
  for (const m of view?.community?.members ?? []) wanted.add(m.address);
  const open = selected ? findSpace(selected) : null;
  for (const m of open?.screen.view?.community?.members ?? []) wanted.add(m.address);
  const now = Date.now();
  for (const address of wanted) {
    const known = profiles.get(address);
    if (known && now - known.at < PROFILE_FRESH_MS) continue;
    if (profileKeyOf(address)) void readProfile(address);
  }
}

export async function readProfile(address: string) {
  const key = profileKeyOf(address);
  if (!key || profileReads.has(address)) return;
  const at = address.lastIndexOf("@");
  const domain = domainOf(address);
  if (at <= 0 || !domain) return;
  if (homeAway(domain)) return;
  profileReads.add(address);
  const before = profiles.get(address);
  try {
    const response = await up.published(domain, "profile", address.slice(0, at));
    if (!response || (response.status >= 500 && domain !== serverName(saved!.home))) {
      noteHomeAway(domain);
      return;
    }
    if (response.status !== 200 && response.status !== 404) return;
    const profile =
      response.status === 200 ? openProfile(key, address, new Uint8Array(await response.arrayBuffer())) : null;
    // Saved, or its key replaced, since this was asked: the answer is older.
    if (profiles.get(address) !== before) return;
    profiles.set(address, { at: Date.now(), profile });
    profilesCome();
  } catch {
    // Unreachable for now: asked again when next wanted.
  } finally {
    profileReads.delete(address);
  }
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
  const hidden = new Set(
    blocked().size === 0
      ? []
      : [
          ...present(saved!.blocked).map((e) => e.address),
          ...[...allConns(), ...allSpaces()]
            .flatMap((k) => k.screen.view?.community?.members ?? [])
            .filter((m) => blocked().has(m.id))
            .map((m) => m.address),
        ],
  );
  for (const [address, { profile }] of profiles) if (profile && !hidden.has(address)) shown[address] = profile;
  postMessage({ type: "profiles", profiles: shown } satisfies Push);
}

/// This account's profile key, from this device or the vault; made and
/// saved to the vault when `make` and the account has none yet.
export async function ownProfileKey(make: boolean): Promise<string | null> {
  if (!saved) return null;
  if (saved.profileKey) return saved.profileKey;
  if (!saved.vaultKey || !saved.token) return null;
  const { vaultKey } = saved;
  const read = async () => {
    const listing = await doors.vault.list();
    if (!listing) throw new Problem("Your server didn't give your profile's key. Try again in a moment.");
    const item = listing.counts.has("profile") && listing.items.find((i) => i.item === "profile");
    return { listing, text: item && new TextDecoder().decode(vault_open(vaultKey, "profile", item.ciphertext)) };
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
  for (const c of allConns()) {
    c.session?.set_profile_key(key);
    for (const s of c.spaces.values()) s.session?.set_profile_key(key);
  }
}

/// Stores the profile a move handed over at the new home, once.
export async function moveProfile() {
  const kept = saved?.profileToMove;
  if (!kept || !saved) return;
  try {
    // One the new home already holds (saved on another device since) is
    // newer: the handed-over one goes.
    const held = await fetch(`/.well-known/moose/profile/${encodeURIComponent(homeName(saved))}`, {
      cache: "no-store",
    });
    if (held.status !== 200 && held.status !== 404) throw new Error(`reading the profile answered ${held.status}`);
    if (held.status === 404 && saved?.profileToMove === kept) {
      await storeProfile({ ...kept, picture: kept.picture ? unb64(kept.picture) : null });
    }
  } catch (error) {
    console.warn("moose: the profile didn't move yet:", error);
    return;
  }
  if (saved?.profileToMove === kept) {
    delete saved.profileToMove;
    await up.persist();
  }
}

/// Seals `profile` for this account's address and stores it at its home.
export async function storeProfile(profile: Profile) {
  const key = await ownProfileKey(true);
  if (!key || !saved?.token) throw new Problem("Sign in again on this device to change your profile.");
  const address = info(keysOf(saved).document).address;
  const response = await doors.authed(saved.token, "PUT", "/v1/account/profile", sealProfile(key, address, profile));
  if (!response.ok) throw new Problem(await refusalOf(response, "Your server"));
  profiles.set(address, { at: Date.now(), profile });
  pushProfiles();
}

/// Reads `address`'s profile again now, keeping what was read meanwhile.
export async function readProfileAnew(address: string) {
  const before = profiles.get(address);
  profiles.set(address, { at: 0, profile: before?.profile ?? null });
  await readProfile(address);
}
