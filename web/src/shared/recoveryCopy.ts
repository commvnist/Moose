// A copy of a recovery key nobody has saved, for after this device dropped
// the key itself. Only the account's password opens it, by the key that the
// home's answer gives with it, never by anything made from the password
// alone.

import { unwrap_for_password, vault_key, vault_open, vault_seal, wrap_for_password } from "../wasm/moose_wasm.js";

export interface RecoveryCopy {
  /// The public half of the recovery key it holds.
  recovery: string;
  /// The password that opens it (`passwordIn`).
  by: string;
  /// The key it is sealed under, made for it alone, wrapped by the password.
  wrap: string;
  sealed: string;
  /// When it was made (Unix ms).
  at: number;
  /// The password that opens it only counts in some days, if nobody objects.
  asked?: true;
}

/// All copies kept, sealed under a key of this device's own, so that they
/// lie behind its lock with the rest. More than one only while a change of
/// the password is on its way.
export interface KeptCopies {
  iv: Uint8Array<ArrayBuffer>;
  sealed: ArrayBuffer;
}

/// What a sign-in gave: OPAQUE's export key.
export type SignInKey = { exportKey: string };

const PLACE = "recovery-copy";
const PASSWORD = "wrap/password";

/// The password whose wrap of the vault key is `wrapped`, as `by` names it.
/// Versions wouldn't do: an account made again starts them anew.
export async function passwordOf(wrapped: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(wrapped));
  return `${PASSWORD} ${Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("")}`;
}

/// The password the vault's `items` say the account has, as `by` names it.
export async function passwordIn(items: { item: string; ciphertext: string }[]): Promise<string | null> {
  const wrapped = items.find((i) => i.item === PASSWORD);
  return wrapped ? passwordOf(wrapped.ciphertext) : null;
}

/// How long a copy may wait for the home to have the password that opens it:
/// an answer that was lost may have told of a change still to come.
const WAITS_MS = 60 * 60_000;

/// Whether `copy`, which the account's password doesn't open now, may still be
/// opened by one to come. `stands`: a password that was asked for waits, or
/// the home didn't say.
export function copyWaits(copy: Pick<RecoveryCopy, "at" | "asked">, stands: boolean): boolean {
  return copy.asked ? stands : Date.now() - copy.at < WAITS_MS;
}

export function sealCopy(key: string, recovery: string, by: string, given: SignInKey, asked = false): RecoveryCopy {
  const own = vault_key();
  return {
    recovery,
    by,
    wrap: wrap_for_password(own, given.exportKey),
    sealed: vault_seal(own, PLACE, new TextEncoder().encode(key)),
    at: Date.now(),
    ...(asked && { asked }),
  };
}

/// The recovery key `copy` holds, or null where `given` doesn't open it.
export function openCopy(copy: RecoveryCopy, given: SignInKey): string | null {
  try {
    return new TextDecoder().decode(vault_open(unwrap_for_password(copy.wrap, given.exportKey), PLACE, copy.sealed));
  } catch {
    return null;
  }
}

async function deviceKeyOf(deviceSeed: string): Promise<CryptoKey> {
  const text = new TextEncoder();
  const base = await crypto.subtle.importKey("raw", text.encode(deviceSeed), "HKDF", false, ["deriveKey"]);
  const how = { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info: text.encode("moose.v1 recovery-copy") };
  return crypto.subtle.deriveKey(how, base, { name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
}

export async function sealCopies(copies: RecoveryCopy[], deviceSeed: string): Promise<KeptCopies> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  return { iv, sealed: await crypto.subtle.encrypt({ name: "AES-GCM", iv }, await deviceKeyOf(deviceSeed), new TextEncoder().encode(JSON.stringify(copies))) };
}

/// The copies in `kept`, or null where they are another device's or
/// account's.
export async function openCopies(kept: KeptCopies, deviceSeed: string): Promise<RecoveryCopy[] | null> {
  try {
    const text = await crypto.subtle.decrypt({ name: "AES-GCM", iv: kept.iv }, await deviceKeyOf(deviceSeed), kept.sealed);
    return JSON.parse(new TextDecoder().decode(text)) as RecoveryCopy[];
  } catch {
    return null;
  }
}
