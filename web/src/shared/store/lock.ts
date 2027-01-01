// The ways to unlock this device, and what is kept of each (store.ts).

import { type Sealed, bound, sameBytes } from "./seal";

/// How a locked device unlocks, as kept in the clear under `lock`.
export interface PinWay {
  kind: "pin";
  /// Argon2id's salt and cost.
  salt: Uint8Array<ArrayBuffer>;
  m: number;
  t: number;
  p: number;
  /// Digits only, so the unlock screen shows a number pad.
  digits: boolean;
  wrap: Sealed;
  /// With remote wipe on: the wrap's data is sealed again under the
  /// home's share, with this IV.
  shared?: Uint8Array<ArrayBuffer>;
}

/// A lock that was turned off: the storage key is wrapped under a key
/// the browser keeps beside it, as before any lock, so it opens with no
/// prompt and is never sealed again when a lock is set once more.
export interface DeviceWay {
  kind: "device";
  key: CryptoKey;
  wrap: Sealed;
}

/// A passkey's PRF output, for a salt of this lock's own (never the
/// vault's), is the way's secret.
export interface PasskeyWay {
  kind: "passkey";
  /// The credential's id, base64url, so the prompt offers only it.
  credentialId: string;
  salt: Uint8Array<ArrayBuffer>;
  wrap: Sealed;
  /// As `PinWay.shared`.
  shared?: Uint8Array<ArrayBuffer>;
}

/// The secret that the system's key store seals (`Lock.system`) opens the
/// device with nothing asked.
export interface SystemWay {
  kind: "system";
  wrap: Sealed;
}

/// A PIN joined with that secret (`systemPinSecret`): from a copy of the
/// data alone, a PIN can't be tried.
export interface SystemPinWay {
  kind: "system-pin";
  /// As in `PinWay`; digits only.
  salt: Uint8Array<ArrayBuffer>;
  m: number;
  t: number;
  p: number;
  wrap: Sealed;
  shared?: Uint8Array<ArrayBuffer>;
}

/// 32 bytes the phone gives back only for a finger or face it knows, joined
/// with `salt` (`fingerSecret`). Only ever beside a PIN or password that is
/// asked for: the phone forgets them when its fingers or faces change.
export interface FingerWay {
  kind: "finger";
  /// What the phone made of them (finger.ts).
  sealed: Uint8Array<ArrayBuffer>;
  salt: Uint8Array<ArrayBuffer>;
  wrap: Sealed;
  shared?: Uint8Array<ArrayBuffer>;
}

/// A secret in the account's vault, which signing in gives where the other
/// ways are lost.
export interface AccountWay {
  kind: "account";
  /// The vault item that holds it.
  item: string;
  wrap: Sealed;
  shared?: Uint8Array<ArrayBuffer>;
}

export type Way = PinWay | PasskeyWay | DeviceWay | SystemWay | SystemPinWay | FingerWay | AccountWay;
export type Kind = Exclude<Way["kind"], "device">;
type Bare<W> = W extends Way ? Omit<W, "wrap" | "shared"> : never;

/// A way to set, with its 32-byte secret.
export type NewWay = { secret: Uint8Array<ArrayBuffer>; way: Bare<Exclude<Way, DeviceWay>> };

/// The secret of a way set now, proving the person may change the lock.
export type Proof = { kind: Kind; secret: Uint8Array<ArrayBuffer> };

/// Each way as a change leaves it: set anew, kept as it is, or dropped
/// (null, or left out).
export type NextWays = Partial<Record<Kind, NewWay | "keep" | null>>;

/// A secret sealed by the system's key store, with its SHA-256, which tells
/// it from another the store may answer. It is random, so the hash gives
/// nothing away.
export interface SystemSeal {
  blob: Uint8Array<ArrayBuffer>;
  hash: Uint8Array<ArrayBuffer>;
  /// Sealed anew as the store asked, in this run of the app: it takes the
  /// first one's place once it opened in another.
  next?: { blob: Uint8Array<ArrayBuffer>; run: string };
}

/// What was made to have the system's key store open this device, until it
/// is seen to open in another run of the app.
export interface Trial {
  system: SystemSeal;
  /// The vault item, with the SHA-256 of its secret; none for an account
  /// without a password.
  account: { item: string; hash: Uint8Array<ArrayBuffer> } | null;
  /// The run of the app that made it.
  run: string;
}

/// The home's side of remote wipe, as the worker reaches it. `open` throws
/// `RemoteWrong` for a wrong proof and `LockGone` once the share is gone.
export interface Remote {
  open(id: string, auth: Uint8Array<ArrayBuffer>): Promise<{ share: Uint8Array<ArrayBuffer>; failures: number }>;
  put(id: string, share: Uint8Array<ArrayBuffer>, auths: Uint8Array<ArrayBuffer>[], keep: string | null): Promise<void>;
  remove(id: string): Promise<void>;
}

/// The home counted a wrong proof: `triesLeft` remain.
export class RemoteWrong extends Error {
  /// `triesLeft` is the home's count, or null when its answer gave none.
  constructor(public triesLeft: number | null) {
    super("That isn't right.");
  }
}

/// The home holds no share for this device any more: it was removed from
/// the account, too many wrong proofs were tried, or the home was put back to
/// before this lock was set.
export class LockGone extends Error {
  constructor() {
    super("This device's data can't be opened. It was removed from your account, too many wrong PINs were tried, or your server was put back to an older backup.");
  }
}

/// A change with remote wipe on needs the proof of a way this device
/// hasn't been unlocked with since the lock was set.
export class AuthMissing extends Error {}

/// The lock record, kept in the clear: what unlocking needs.
export interface Lock {
  v: 1;
  /// Changes only when the storage key does (at the first lock), so a tab
  /// opened before then writes nothing the new key can't open.
  generation: string;
  ways: Way[];
  /// Minutes without input after which the app locks again; null: only
  /// when it closes. Absent: `IDLE_MINUTES`.
  idle?: number | null;
  /// The old storage key while the data is sealed again under the new
  /// one, which reads try first.
  rekeying?: CryptoKey;
  /// The same while a device whose data was already under the second names
  /// gets a new storage key (`renewWith`): `rekeying` goes from the first
  /// names to the second.
  renewing?: CryptoKey;
  /// With remote wipe on: the share's id at this site's home.
  server?: { id: string };
  /// Shares the home may still hold that this lock no longer uses, to be
  /// deleted there.
  stale?: string[];
  /// The secret `system` and `system-pin` need. Kept without either too, as
  /// it is known to open: it opens nothing by itself then.
  system?: SystemSeal;
  /// The bytes the databases took as `rekeying` or `renewing` began, where
  /// they were known: what is left to write follows from what they take now.
  took?: number;
}

/// What the unlock screen needs to know.
export interface LockInfo {
  remote?: boolean;
  pin?: { digits: boolean };
  passkey?: { credentialId: string; salt: Uint8Array<ArrayBuffer> };
  /// The phone's fingerprint or face, by what it sealed.
  finger?: { sealed: Uint8Array<ArrayBuffer> };
  /// The system's key store opens it with nothing asked.
  system?: boolean;
  /// The account can.
  account?: boolean;
  /// The lock was made with the system's key store.
  kept?: boolean;
}

/// The PIN or password doesn't open the lock.
export class WrongUnlock extends Error {}

/// How long a locked device stays open without input, unless changed.
export const IDLE_MINUTES = 60;

const KEK_INFO = new TextEncoder().encode("moose.v1 device-lock kek");
const AUTH_INFO = new TextEncoder().encode("moose.v1 device-lock auth");
const SHARE_PLACE = "moose.v1 device-lock share";
/// Each way's `auth`, sealed under the storage key, so a change made
/// after unlocking with one way can store them all with a new share.
export const AUTHS = "lock-auths@2";
/// Each way's proof for the home, with the salt of the way it proves (a
/// proof kept for a way since replaced is never sent), and the wrong
/// tries the home had counted for its share when this device last opened.
type KeptAuth = { salt: number[]; auth: number[] };
export type Auths = Partial<Record<Salted["kind"], KeptAuth>> & { seen?: { id: string; failures: number } };
/// The ways with a salt. The account's proof isn't kept beside theirs: its
/// secret is (`RECOVERY`).
type Salted = PinWay | PasskeyWay | SystemPinWay | FingerWay;
export const SALTED = ["pin", "passkey", "system-pin", "finger"] as const;
export type NewAuths = Partial<Record<Kind, Uint8Array<ArrayBuffer>>>;

/// Whether `kept` was noted for `way`, by its salt.
export function keptFor(kept: KeptAuth | undefined, way: Salted): kept is KeptAuth {
  return !!kept && kept.salt.length === way.salt.length && kept.salt.every((b, i) => b === way.salt[i]);
}

/// This device's own copy of the secret its vault item holds, sealed under
/// the storage key: what the vault lost is put back from it.
export const RECOVERY = "lock-recovery@2";
/// The copies of an unsaved recovery key (recoveryCopy.ts), as they are:
/// sealed under this device's own key, which lies behind the lock.
export const RECOVERY_COPY = "recovery-copy";
export interface DeviceKey {
  item: string;
  secret: Uint8Array<ArrayBuffer>;
}
/// The `Trial`, in the clear: it holds no secret.
export const TRIAL = "lock-try";
const WRAP_PLACE = "moose.v1 device-lock wrap";

/// The key that wraps the storage key, from a way's 32-byte secret.
export async function kekOf(secret: Uint8Array<ArrayBuffer>): Promise<CryptoKey> {
  const base = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveKey"]);
  return crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info: KEK_INFO },
    base,
    { name: "AES-GCM", length: 256 },
    false,
    ["wrapKey", "unwrapKey"],
  );
}

/// What the home stores (as SHA-256) to give the share for a way, from
/// its 32-byte secret.
export async function authOf(secret: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
  const base = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits(
    { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info: AUTH_INFO },
    base,
    256,
  );
  return new Uint8Array(bits);
}

/// The secret of a `system-pin` way, from the PIN's (Argon2id) and the one
/// the system's key store seals.
export async function systemPinSecret(
  pin: Uint8Array<ArrayBuffer>,
  system: Uint8Array<ArrayBuffer>,
): Promise<Uint8Array<ArrayBuffer>> {
  return joined(pin, system, "moose.v1 device-lock system-pin");
}

/// The secret of a `finger` way, from the bytes the phone opened.
export const fingerSecret = (opened: Uint8Array<ArrayBuffer>, salt: Uint8Array<ArrayBuffer>) =>
  joined(opened, salt, "moose.v1 device-lock finger");

async function joined(one: Uint8Array<ArrayBuffer>, other: Uint8Array<ArrayBuffer>, what: string): Promise<Uint8Array<ArrayBuffer>> {
  const base = await crypto.subtle.importKey("raw", new Uint8Array([...one, ...other]), "HKDF", false, ["deriveBits"]);
  const info = new TextEncoder().encode(what);
  const bits = await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info }, base, 256);
  return new Uint8Array(bits);
}

export async function sha256(bytes: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
  return new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
}

async function shareKey(share: Uint8Array<ArrayBuffer>): Promise<CryptoKey> {
  return crypto.subtle.importKey("raw", share, "AES-GCM", false, ["encrypt", "decrypt"]);
}

/// `way` with its wrap sealed again under `share` (null: as it is).
export async function shareWay(way: Way, share: Uint8Array<ArrayBuffer> | null): Promise<Way> {
  if (!share || way.kind === "device" || way.kind === "system") return way;
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv, ...bound(SHARE_PLACE) }, await shareKey(share), way.wrap.data);
  return { ...way, wrap: { iv: way.wrap.iv, data }, shared: iv };
}

/// `way` with its wrap as only its own key seals it, opening the home's
/// layer with `share`.
export async function unshareWay(way: Way, share: Uint8Array<ArrayBuffer> | null): Promise<Way> {
  if (way.kind === "device" || way.kind === "system" || !way.shared) return way;
  if (!share) throw new Error("The home's share is needed.");
  const data = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: way.shared, ...bound(SHARE_PLACE) },
    await shareKey(share),
    way.wrap.data,
  );
  const plain = { ...way, wrap: { iv: way.wrap.iv, data } };
  delete plain.shared;
  return plain;
}

export async function wrapUnder(kek: CryptoKey, key: CryptoKey): Promise<Sealed> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.wrapKey("raw", key, kek, { name: "AES-GCM", iv, ...bound(WRAP_PLACE) });
  return { iv, data };
}

export async function unwrapUnder(kek: CryptoKey, wrap: Sealed, extractable = false): Promise<CryptoKey> {
  return crypto.subtle.unwrapKey(
    "raw",
    wrap.data,
    kek,
    { name: "AES-GCM", iv: wrap.iv as BufferSource, ...bound(WRAP_PLACE) },
    { name: "AES-GCM", length: 256 },
    extractable,
    ["encrypt", "decrypt"],
  );
}

/// Each new way's `auth`, by kind.
export async function authsOf(news: NewWay[]): Promise<NewAuths> {
  const auths: NewAuths = {};
  for (const { secret, way } of news) auths[way.kind] = await authOf(secret);
  return auths;
}

/// Each way of `news` with `key` wrapped under its secret, passkey first.
export async function wrapEach(news: NewWay[], key: CryptoKey): Promise<Way[]> {
  const ways: Way[] = [];
  for (const { secret, way } of news) {
    ways.push({ ...way, wrap: await wrapUnder(await kekOf(secret), key) } as Way);
  }
  return ways.sort((a, b) => (a.kind === "passkey" ? -1 : 0) - (b.kind === "passkey" ? -1 : 0));
}

/// Whether two lists of ways are the same ways, by their wraps.
export function sameWays(a: Way[], b: Way[]): boolean {
  return a.length === b.length && a.every((w, i) => sameBytes(w.wrap.iv, b[i].wrap.iv));
}
