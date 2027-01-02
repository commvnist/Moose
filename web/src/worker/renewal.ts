// Renewing the account: one request by which everything that lets anybody into
// it, or opens its vault, becomes new: the vault key, the account's secret, the
// password's record and its account code, and who is on the list of devices.
// Whoever had all that a device taken off had gets nothing of what comes after.
//
// The home takes it whole or not at all, and seals the new vault key for each
// device on the list. So this device changes nothing of its own before it has
// read the vault back: whether the answer came, was lost, or the app ended in
// between, the next reading tells (`look`), as it does on the other devices.

import { Problem } from "../problem";
import type { NewAccess, WayIn } from "../shared/protocol";
import type { OpenedVault, Piece, Vault, Wraps } from "../shared/pieces";
import { refusalOf } from "../shared/refusal";
import type { Saved } from "../shared/store";
import { highest, listingOf, olderIn, wholeVault, type Listing } from "../shared/vault";
import {
  account_code,
  add_this_device,
  PasswordLogin,
  PasswordRegistration,
  public_key_of,
  recovery_order,
  recovery_public,
  renewal_digest,
  renewed_secrets,
  seal_to_device,
  secrets_go_on,
  secrets_number,
  unwrap_for_recovery,
  vault_key,
  with_device,
  with_recovery,
  without_device,
  wrap_for_recovery,
} from "../wasm/moose_wasm.js";
import { homeName, info, keysOf, movedTo } from "./document";
import { refusal } from "./friends";
import { hub } from "./hub";
import { noteCode, type PasswordMade } from "./password";
import { allConns, saved } from "./state";
import { isOpenedBy, keyOf, openVault, ownWrap, sealItems, vaultOf, type OwnWrap } from "./vault";

/// What a renewal asks of worker.ts.
interface Hands {
  /// Runs `job` after the vault's syncs under way, and holds the next ones.
  alone: <T>(job: () => Promise<T>) => Promise<T>;
  /// What `opened` holds beside what this device saw.
  listing: (opened: OpenedVault) => Promise<Listing>;
  /// This device's lists merged with those `held`, by their items.
  lists: (held: (item: string) => string | null) => Record<string, string>;
  /// What the person is told where `listing` lacks what neither it nor this
  /// device has; null where nothing is missing.
  lost: (listing: Listing) => string | null;
  /// What a device that has nothing of its own is told of `older` items.
  missing: (older: string[]) => string;
  /// The member keys `members`, for the recovery key that `document` names.
  resealed: (members: string, current: string, document: string) => string;
  adopt: (document: string, from?: "own") => Promise<void>;
  homeDocument: (name: string) => Promise<string | null>;
  proveSession: () => Promise<boolean>;
  /// The recovery key's word on whose account this is, for the home to keep.
  said: (wraps: Wraps, recovery: string, document: string, name: string) => Promise<string | undefined>;
  /// Keeps an unsaved recovery key for the password `made`, before the home
  /// has it: the one typed, or the copy that `exportKey` opens.
  keepCopy: (made: PasswordMade, typed: string | null, exportKey: string | null) => Promise<void>;
  /// The next save has the other tabs of this browser start again.
  anew: () => void;
  /// The account has new keys here.
  renewed: () => void;
}
let hands: Hands;

/// Sets up the renewals; before this, nothing is renewed.
export function startRenewals(from: Hands) {
  hands = from;
}

/// The codes of what a renewal ends with that isn't a failure: the person
/// looks at the devices again, or decides on lists the home left out.
export const DEVICES_CHANGED = "DEVICES_CHANGED";
export const LISTS_OLDER = "LISTS_OLDER";

const CHANGED_SAYS = "Your account was changed on another device meanwhile. Look at your devices again.";
const UNKNOWN_SAYS = "Your server can't be reached right now, so this device doesn't know yet whether it took the change. Look again in a moment.";
const NOT_REACHED = "Can't reach your server. Check your connection and try again.";
const NOT_OPENED = "Your server didn't give what opens your account. Try again in a moment.";

// -- What an account has that is renewed ---------------------------------------

/// The vault item `secrets`: the account's secrets, the vault keys it had, by
/// the number of the secret that went with each, and the devices that were
/// off it as it was renewed last.
interface SecretsItem {
  secrets: string;
  keys: Record<string, string>;
  off: string[];
}

export function secretsIn(text: string | null): SecretsItem | null {
  try {
    const { secrets, keys = {}, off = [] } = JSON.parse(text ?? "null") as SecretsItem;
    return typeof secrets === "string" ? { secrets, keys, off } : null;
  } catch {
    return null;
  }
}

/// This device's own of it, over what the vault holds; null where that has
/// what this device doesn't.
export function secretsItem(held: Record<string, unknown> | null): Record<string, unknown> | null {
  const { secrets } = keysOf(saved!);
  const there = held && secretsIn(JSON.stringify(held));
  if (there && !secrets_go_on(there.secrets, secrets)) return null;
  const off = [...new Set([...(there?.off ?? []), ...(saved!.renewedOff ?? [])])];
  return { ...held, secrets, keys: { ...there?.keys, ...saved!.pastKeys }, off };
}

/// When a device was last seen to leave the account, and when the vault was
/// last read: until that, a renewal made elsewhere isn't known here.
let leftAt = 0;
let lookedAt = 0;

/// Notes that the account's document leaves out a device it had.
export function devicesLeft() {
  leftAt = performance.now();
}

/// Why the account is to be renewed: a device left it since the last time, and
/// still has what opened it; or the home was put back to before this device's
/// keys.
export function renewalDue(): "left" | "back" | null {
  if (!saved?.token || movedTo()) return null;
  if (saved.putBack) return "back";
  if (leftAt > lookedAt) return null;
  const off = saved.renewedOff ?? [];
  return info(keysOf(saved).document).revoked.some((device) => !off.includes(device)) ? "left" : null;
}

// -- A renewal another device made, or this one -----------------------------------

let taking: Promise<void> | null = null;

/// Looks whether the account was renewed since this device's keys, by the
/// `vault` its home just gave, and takes the new ones.
export async function look(vault: Vault): Promise<void> {
  if (taking) await taking;
  const s = saved;
  if (!s?.vaultKey) return;
  if (isOpenedBy(vault.wraps, s.vaultKey)) return noteBack(s, false);
  const own = ownWrap(vault.wraps);
  if (own && own.number > secrets_number(keysOf(s).secrets)) {
    taking = take(s, vault, own).finally(() => (taking = null));
    return taking;
  }
  await noteBack(s, keyOf(vault.wraps) !== null);
}

async function noteBack(s: Saved, back: boolean) {
  lookedAt = performance.now();
  if (back === (s.putBack === true)) return hub.push();
  if (back) s.putBack = true;
  else delete s.putBack;
  hub.push();
  await hub.persist();
}

/// Takes the keys that `own`, sealed to this device, opens `vault` with. Only
/// a device on the account's list may have sealed them.
async function take(s: Saved, vault: Vault, own: OwnWrap) {
  const newest = await hands.homeDocument(homeName(s));
  if (newest) await hands.adopt(newest);
  if (saved !== s) return;
  if (!info(keysOf(s).document).devices.some(({ device }) => device === own.by)) {
    console.warn("moose: this account's new keys aren't from one of its devices, and aren't taken");
    return;
  }
  await takeKey(own.vaultKey, vault, own.by === ownDevice(s));
}

const ownDevice = (s: Saved) => public_key_of(keysOf(s).deviceSeed);

/// Takes `vaultKey`, which opens `vault`, with the secrets in it. One from
/// before this device's own is not taken: the home was put back.
export async function takeKey(vaultKey: string, vault: Vault, byThis = false) {
  const s = saved;
  if (!s || s.vaultKey === vaultKey) return;
  const keys = keysOf(s);
  const held = secretsIn(openVault(vaultKey, vault).items.find((i) => i.item === "secrets")?.text ?? null);
  // Left out by the home: the next reading may have it.
  if (!held) return console.warn("moose: the vault's new key came without the account's secrets");
  if (secrets_number(held.secrets) <= secrets_number(keys.secrets)) return noteBack(s, true);
  if (!secrets_go_on(keys.secrets, held.secrets)) console.warn("moose: the account was renewed from before this device's own keys");
  const of = await vaultKeyHash(vaultKey);
  if (saved !== s) return;
  s.identity = JSON.stringify({ ...keysOf(s), secrets: held.secrets });
  s.vaultKey = vaultKey;
  s.pastKeys = held.keys;
  s.renewedOff = held.off;
  noteCode(vault.wraps.password);
  // The counters go on in the new vault.
  if (s.vaultSeen) s.vaultSeen = { ...s.vaultSeen, of };
  delete s.putBack;
  if (byThis) s.newCode = true;
  for (const c of allConns()) {
    c.session?.set_secrets(held.secrets, Date.now());
    for (const space of c.spaces.values()) space.session?.set_secrets(held.secrets, Date.now());
  }
  lookedAt = performance.now();
  hands.anew();
  hub.push();
  await hub.persist();
  hands.renewed();
}

/// What says which vault key counters are of, without saying the key.
export const vaultKeyHash = async (vaultKey: string): Promise<string> => {
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`moose vault ${vaultKey}`));
  return btoa(String.fromCharCode(...new Uint8Array(hash))).replace(/\+/g, "-").replace(/\//g, "_").slice(0, 16);
};

// -- The request ------------------------------------------------------------------

/// A session signed in to the account.
export interface Session {
  token: string;
  name: string;
}

interface Sending {
  session: Session;
  deviceSeed: string;
  secrets: string;
  pastKeys: Record<string, string>;
  /// The vault as it is, and the key that opens it.
  vault: Vault;
  vaultKey: string;
  listing: Listing;
  /// The items that change; all others go along as they are.
  texts: Record<string, string>;
  /// The account's next document, or the one it has.
  document: string;
  password: string;
  prove: (made: PasswordMade) => object;
  said?: string;
  /// Runs before the home can have it.
  before?: (made: PasswordMade) => Promise<void>;
}

type Sent = { is: "taken"; vaultKey: string } | { is: "conflict"; current: string };

const text = (listing: Listing, item: string) => listing.items.find((i) => i.item === item)?.text ?? null;

const DEVICE_KEY = "device-key/";

/// The pieces of the vault under the new key.
function renewedPieces(p: Sending, vaultKey: string, secrets: string): Piece[] {
  const { listing, document } = p;
  const { devices, revoked, version } = info(document);
  const before = String(secrets_number(p.secrets));
  const own: SecretsItem = { secrets, keys: { ...p.pastKeys, [before]: p.vaultKey }, off: [...revoked] };
  const texts: Record<string, string> = { ...p.texts, secrets: JSON.stringify(own) };
  const kept: Record<string, string> = {};
  const carried: Record<string, number> = {};
  for (const { item, text } of listing.items) {
    if (item === "index" || item in texts || text === null || !listing.counts.has(item)) continue;
    if (item.startsWith(DEVICE_KEY)) {
      const { device, gone } = JSON.parse(text) as { device?: string; gone?: true };
      // Nothing opens a device that left any more.
      if (!gone && !devices.some((d) => d.device === device)) {
        texts[item] = JSON.stringify({ v: 1, gone: true });
        continue;
      }
    }
    kept[item] = text;
    const n = listing.counts.get(item);
    if (n) carried[item] = n;
  }
  return sealItems(vaultKey, { ...kept, ...wholeVault(texts, { version }, highest(listing), carried, listing.index ?? {}) });
}

const asked = (token: string, path: string, body: unknown): Promise<Response> => hub.authed(token, "POST", path, body);

/// Sends one renewal, and reads what came of it.
async function send(p: Sending): Promise<Sent> {
  const { token } = p.session;
  const registration = new PasswordRegistration(p.password);
  try {
    const answer = await asked(token, "/v1/account/renew/start", { request: registration.request });
    await refusal(answer);
    const started = (await answer.json()) as { ceremony: string; response: string };
    const vaultKey = vault_key();
    const secrets = renewed_secrets(p.secrets);
    const number = secrets_number(secrets);
    const made = JSON.parse(registration.finish(started.response, vaultKey)) as PasswordMade;
    const pieces = renewedPieces(p, vaultKey, secrets);
    const { devices } = info(p.document);
    const body = {
      proof: p.prove(made),
      ceremony: started.ceremony,
      upload: made.upload,
      document: p.document,
      base: p.vault.version,
      pieces,
      wraps: { password: made.wrapped, recovery: wrap_for_recovery(vaultKey, p.document), said: p.said },
      devices: Object.fromEntries(devices.map(({ device }) => [device, seal_to_device(vaultKey, number, p.deviceSeed, device)])),
    };
    await p.before?.(made);
    const response = await asked(token, "/v1/account/renew", body).catch((error: unknown) => {
      if (error instanceof Problem) return null;
      throw error;
    });
    if (response?.status === 409) return { is: "conflict", current: ((await response.json()) as { current: string }).current };
    // Also where a browser sent it twice, and the second was refused.
    const there = await vaultOf(token).catch(() => null);
    if (there && isOpenedBy(there.wraps, vaultKey)) return { is: "taken", vaultKey };
    if (!response || response.ok || response.status >= 500) throw new Problem(UNKNOWN_SAYS);
    // One that came in between ended the registration this one went by.
    if (response.status === 400 && there && there.version !== p.vault.version) return { is: "conflict", current: p.document };
    throw new Problem(await refusalOf(response, "Your server"));
  } finally {
    registration.free();
  }
}

/// How often a renewal is made anew where another device only saved something
/// to the vault meanwhile.
const ATTEMPTS = 4;

async function untilTaken(once: () => Promise<Sent>, changed: (current: string) => boolean): Promise<string> {
  for (let attempt = 1; ; attempt++) {
    const sent = await once();
    if (sent.is === "taken") return sent.vaultKey;
    if (attempt === ATTEMPTS || changed(sent.current)) throw new Problem(CHANGED_SAYS, DEVICES_CHANGED);
  }
}

/// `document` without the devices `off`.
const without = (identitySeed: string, document: string, off: string[]) =>
  off.reduce((current, device) => (info(current).devices.some((d) => d.device === device) ? without_device(identitySeed, current, device) : current), document);

const recoveryProof = (recovery: string, token: string, document: string) => (made: PasswordMade) => ({
  recovery: recovery_order(recovery, location.hostname, "renew", renewal_digest(document, made.upload, made.wrapped), token),
});

/// Whether `typed` is the recovery key whose public half is `of`.
function isKey(typed: string, of: string): boolean {
  try {
    return recovery_public(typed) === of;
  } catch {
    return false;
  }
}

/// Has the home take the person's word that they have the account's password.
async function passwordProof(password: string, name: string, wraps: Wraps, vaultKey: string) {
  const login = new PasswordLogin(password, account_code(wraps.password!, vaultKey));
  try {
    const started = await hub.api<{ ceremony: string; response: string }>("/v1/account/password/login/start", { name, request: login.request });
    let finished: { finalization: string; exportKey: string };
    try {
      finished = JSON.parse(login.finish(started.response)) as typeof finished;
    } catch {
      throw new Problem("That isn't your account password.", "WRONG");
    }
    return { password: { ceremony: started.ceremony, finalization: finished.finalization }, exportKey: finished.exportKey };
  } finally {
    login.free();
  }
}

/// Renews the account of this device: see the top of this file. `session`:
/// another sign-in than this device's own, which then isn't signed in.
export async function renewAccount(ask: NewAccess, session?: Session): Promise<void> {
  await hands.alone(() => renewOnce(ask, session));
}

async function renewOnce({ way, next, recovery, off, seen, anyway }: NewAccess, other?: Session) {
  const s = saved;
  const session = other ?? (s?.token ? { token: s.token, name: homeName(s) } : null);
  if (!s?.vaultKey || !session || movedTo()) throw new Problem("Sign in again on this device first.");
  const own = ownDevice(s);
  if (off.includes(own)) throw new Problem("This is the device you're using.");
  const password = next ?? ("password" in way ? way.password : undefined);
  if (!password) throw new Problem("Choose a new password.");
  if (!other) await hands.proveSession();
  const started = secrets_number(keysOf(s).secrets);
  const sees = (document: string) => info(document).devices.every(({ device }) => device === own || seen.includes(device));
  const vaultKey = await untilTaken(
    async () => {
      const newest = await hands.homeDocument(session.name);
      if (!newest) throw new Problem(NOT_REACHED);
      await hands.adopt(newest);
      const vault = await vaultOf(session.token);
      if (other) await look(vault);
      if (saved !== s) throw new Problem("This device isn't on your account any more.");
      const { identitySeed, deviceSeed, secrets, document: current } = keysOf(s);
      if (info(newest).version > info(current).version) throw new Problem("First answer the question about your account at the top of the app.");
      // The person looked at the devices before another one renewed it, or came.
      if (secrets_number(secrets) !== started || !sees(current)) throw new Problem(CHANGED_SAYS, DEVICES_CHANGED);
      const opens = keyOf(vault.wraps) ?? openedByRecovery(vault.wraps, way);
      if (!opens) throw new Problem(NOT_OPENED);
      const listing = await hands.listing(openVault(opens, vault));
      const lost = anyway ? null : hands.lost(listing);
      if (lost) throw new Problem(lost, LISTS_OLDER);

      let document = without(identitySeed, current, off);
      if (recovery) {
        if (!isKey(recovery.current, info(current).recovery)) throw new Problem("That isn't your recovery key.", "WRONG");
        document = with_recovery(identitySeed, document, recovery.current, recovery.fresh, Date.now());
      }
      const held = (item: string) => (listing.counts.has(item) ? text(listing, item) : null);
      const texts = hands.lists(held);
      if (recovery && texts.members) texts.members = hands.resealed(texts.members, recovery.current, document);
      texts.identity = JSON.stringify({ ...(JSON.parse(held("identity") ?? "{}") as object), identitySeed, document });

      const typed = recovery?.fresh ?? ("recovery" in way ? way.recovery.trim() : null);
      let prove: Sending["prove"] = recoveryProof(typed ?? "", session.token, document);
      let exportKey: string | null = null;
      if ("password" in way) {
        const proved = await passwordProof(way.password, session.name, vault.wraps, opens);
        exportKey = proved.exportKey;
        prove = () => ({ password: proved.password });
      } else if (!recovery && !isKey(typed!, info(current).recovery) && !isKey(typed!, info(newest).recovery)) {
        throw new Problem("That isn't your recovery key.", "WRONG");
      }
      return send({
        ...{ session, deviceSeed, secrets, pastKeys: s.pastKeys ?? {}, vault, vaultKey: opens, listing, texts, document, password, prove },
        said: typed ? await hands.said(vault.wraps, typed, document, session.name) : undefined,
        before: (made) => (recovery ? Promise.resolve() : hands.keepCopy(made, typed, exportKey)),
      });
    },
    (current) => !sees(current),
  );
  // Read back: with this device's own sign-in that took the keys already.
  if (other) await look(await vaultOf(other.token));
  if (saved === s && s.vaultKey !== vaultKey) throw new Problem(UNKNOWN_SAYS);
}

/// The vault key in `wraps`, by the recovery key that `way` has.
function openedByRecovery(wraps: Wraps, way: WayIn): string | null {
  if (!("recovery" in way) || !wraps.recovery) return null;
  try {
    return unwrap_for_recovery(wraps.recovery, way.recovery.trim());
  } catch {
    return null;
  }
}

// -- A device that comes by the recovery key ----------------------------------------

/// What a sign-in by the recovery key on a new device needs of its account.
export interface Ground {
  identitySeed: string;
  secrets: string;
  pastKeys: Record<string, string>;
  /// The account's newest document.
  document: string;
  vault: Vault;
  vaultKey: string;
  opened: OpenedVault;
}

/// What the recovery key opens of the account that `session` is signed in to.
export async function groundOf(session: Session, recovery: string): Promise<Ground> {
  const vault = await vaultOf(session.token);
  const vaultKey = openedByRecovery(vault.wraps, { recovery });
  if (!vaultKey) throw new Problem("This is your recovery key, but the server didn't store what it opens. Sign in another way.");
  const opened = openVault(vaultKey, vault);
  const held = (item: string) => opened.items.find((i) => i.item === item)?.text ?? null;
  const identity = JSON.parse(held("identity") ?? "null") as { identitySeed: string } | null;
  const secrets = secretsIn(held("secrets"));
  const document = await hands.homeDocument(session.name);
  if (!document) throw new Problem(NOT_REACHED);
  if (!identity || !secrets) throw new Problem(NOT_OPENED);
  return { identitySeed: identity.identitySeed, secrets: secrets.secrets, pastKeys: secrets.keys, document, vault, vaultKey, opened };
}

/// Puts a new device on the account and renews it, in one: every device goes
/// but those in `keep`. Answers the vault key. `certify` keeps the device's
/// certificate before the home can list it.
export async function renewArriving(p: {
  session: Session;
  deviceSeed: string;
  certificate: string | null;
  certify: (certificate: string) => Promise<void>;
  label: string;
  recovery: string;
  password: string;
  keep: string[];
  seen: string[];
  known: boolean;
  anyway?: boolean;
}): Promise<string> {
  const own = public_key_of(p.deviceSeed);
  let { certificate } = p;
  const sees = (document: string) => info(document).devices.every(({ device }) => device === own || p.seen.includes(device));
  return untilTaken(
    async () => {
      const ground = await groundOf(p.session, p.recovery);
      const { identitySeed, secrets, document: current } = ground;
      if (!sees(current)) throw new Problem(CHANGED_SAYS, DEVICES_CHANGED);
      const { version, devices } = info(current);
      const listing = listingOf(ground.opened, { of: "", n: 0, items: {} }, { device: own, version, devices: devices.map((d) => d.device) });
      const older = olderIn(listing);
      if (older.length > 0 && !p.anyway) throw new Problem(hands.missing(older), LISTS_OLDER);
      let document = current;
      if (!devices.some((d) => d.device === own)) {
        if (certificate) document = with_device(identitySeed, current, certificate);
        else {
          const added = JSON.parse(add_this_device(identitySeed, secrets, p.deviceSeed, current, p.label, Date.now(), ground.vaultKey, listing.index?.n ?? 0)) as {
            certificate: string;
            document: string;
          };
          ({ certificate, document } = added);
          await p.certify(certificate);
        }
      }
      const off = devices.map((d) => d.device).filter((device) => device !== own && !p.keep.includes(device));
      document = without(identitySeed, document, off);
      const identity = { ...(JSON.parse(text(listing, "identity")!) as object), document };
      return send({
        ...{ session: p.session, deviceSeed: p.deviceSeed, secrets, pastKeys: ground.pastKeys, vault: ground.vault, vaultKey: ground.vaultKey, listing, document },
        texts: { identity: JSON.stringify(identity) },
        password: p.password,
        prove: recoveryProof(p.recovery, p.session.token, document),
        said: p.known ? await hands.said(ground.vault.wraps, p.recovery, document, p.session.name) : undefined,
      });
    },
    (current) => !sees(current),
  );
}
