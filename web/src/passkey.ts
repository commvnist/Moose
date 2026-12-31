// Passkeys on the page (the WebAuthn API isn't available in workers).
//
// A passkey's PRF output unlocks the account's vault. The salt is fixed, so
// the same passkey gives the same output on every device it syncs to.

import { platform } from "./platform";
import type { PasskeyJson } from "./phonePasskey";

const phonePasskey = platform.passkey;
const PRF_SALT = new TextEncoder().encode("moose.v1 vault prf salt 000001");

function b64(bytes: ArrayBuffer | Uint8Array): string {
  const view = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let s = "";
  for (const b of view) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function unb64(text: string): Uint8Array<ArrayBuffer> {
  const s = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(s, (c) => c.charCodeAt(0));
}

/// Whether this browser could make a passkey that unlocks a vault: false
/// when it says it can't, true when it says it can or doesn't say.
/// The desktop app (built with VITE_MOOSE_PACKAGED=1, as the Android app is)
/// uses passwords: its platforms tie passkeys to domains an app must declare
/// ahead, which self-hosted servers can't be (desktop/README.md). On Android
/// it is the server that names the app (phonePasskey.ts).
export async function passkeysLikely(): Promise<boolean> {
  if (phonePasskey) return phonePasskey.likely();
  if (platform.packaged) return false;
  if (typeof PublicKeyCredential === "undefined" || !navigator.credentials) return false;
  const withCapabilities = PublicKeyCredential as unknown as {
    getClientCapabilities?: () => Promise<Record<string, boolean>>;
  };
  try {
    const capabilities = await withCapabilities.getClientCapabilities?.();
    if (capabilities && capabilities["extension:prf"] === false) return false;
  } catch {
    // Unknown: try.
  }
  return true;
}

/// The passkey couldn't unlock a vault, so the account needs a password.
export class NoPrf extends Error {}

/// The person dismissed the prompt or it timed out.
export class Cancelled extends Error {}

interface ServerOptions {
  publicKey: {
    challenge: string;
    user: { id: string; name: string; displayName: string };
    excludeCredentials?: { id: string; type: string; transports?: string[] }[];
    [key: string]: unknown;
  };
}

export interface MadePasskey {
  credential: unknown;
  prfOutput: string;
  credentialId: string;
}

/// The answer of a passkey made or used through the Android app, as the
/// server takes a browser's.
function fromPhone({ id, rawId, type, response, clientExtensionResults }: PasskeyJson) {
  const output = clientExtensionResults?.prf?.results?.first;
  return {
    credential: { id, rawId, type, response, extensions: {} },
    prfOutput: output ? b64(unb64(output)) : null,
    credentialId: b64(unb64(rawId)),
  };
}

const withPrf = (options: { extensions?: unknown }) => ({
  ...options,
  extensions: { ...(options.extensions as object | undefined), prf: { eval: { first: b64(PRF_SALT) } } },
});

async function throughPhone(call: "make" | "use", options: object, dismissed: string) {
  try {
    return fromPhone(await phonePasskey![call](withPrf(options)));
  } catch (error) {
    if (error instanceof DOMException && error.name === "NotAllowedError") throw new Cancelled(dismissed);
    throw error;
  }
}

/// Makes a passkey from the server's options and reads its PRF output,
/// asking a second time only on browsers that don't give it on creation.
export async function makePasskey(options: ServerOptions): Promise<MadePasskey> {
  const pk = options.publicKey;
  if (phonePasskey) {
    const made = await throughPhone("make", pk, "The passkey wasn't made.");
    // Some give it only as the passkey is used.
    const allowCredentials = [{ type: "public-key", id: made.credentialId }];
    const challenge = b64(crypto.getRandomValues(new Uint8Array(32)));
    const prfOutput =
      made.prfOutput ?? (await throughPhone("use", { challenge, allowCredentials, userVerification: "required" }, "").catch(() => null))?.prfOutput;
    if (!prfOutput) throw new NoPrf("This passkey can't unlock an encrypted vault.");
    return { ...made, prfOutput };
  }
  const publicKey: PublicKeyCredentialCreationOptions = {
    ...(pk as unknown as PublicKeyCredentialCreationOptions),
    challenge: unb64(pk.challenge),
    user: { ...pk.user, id: unb64(pk.user.id) },
    excludeCredentials: (pk.excludeCredentials ?? []).map((c) => ({
      type: "public-key" as const,
      id: unb64(c.id),
      transports: c.transports as AuthenticatorTransport[] | undefined,
    })),
    extensions: {
      ...((pk.extensions as AuthenticationExtensionsClientInputs | undefined) ?? {}),
      prf: { eval: { first: PRF_SALT } },
    } as AuthenticationExtensionsClientInputs,
  };
  let created: PublicKeyCredential;
  try {
    created = (await navigator.credentials.create({ publicKey })) as PublicKeyCredential;
  } catch (error) {
    if (error instanceof DOMException && (error.name === "NotAllowedError" || error.name === "AbortError")) {
      throw new Cancelled("The passkey wasn't made.");
    }
    throw error;
  }
  const response = created.response as AuthenticatorAttestationResponse;
  const credential = {
    id: created.id,
    rawId: b64(created.rawId),
    type: created.type,
    response: {
      attestationObject: b64(response.attestationObject),
      clientDataJSON: b64(response.clientDataJSON),
      transports: response.getTransports?.() ?? [],
    },
    extensions: {},
  };
  type PrfResults = { prf?: { enabled?: boolean; results?: { first?: ArrayBuffer } } };
  const results = created.getClientExtensionResults() as PrfResults;
  let output = results.prf?.results?.first;
  if (!output && results.prf?.enabled !== false) {
    output = await prfFromAssertion(created.rawId);
  }
  if (!output) throw new NoPrf("This passkey can't unlock an encrypted vault.");
  return { credential, prfOutput: b64(output), credentialId: b64(created.rawId) };
}

/// The PRF output by signing in with the new passkey; the assertion itself
/// is only read here, never sent.
async function prfFromAssertion(rawId: ArrayBuffer): Promise<ArrayBuffer | undefined> {
  try {
    const assertion = (await navigator.credentials.get({
      publicKey: {
        challenge: crypto.getRandomValues(new Uint8Array(32)),
        allowCredentials: [{ type: "public-key", id: rawId }],
        userVerification: "required",
        extensions: { prf: { eval: { first: PRF_SALT } } } as AuthenticationExtensionsClientInputs,
      },
    })) as PublicKeyCredential | null;
    const results = assertion?.getClientExtensionResults() as
      | { prf?: { results?: { first?: ArrayBuffer } } }
      | undefined;
    return results?.prf?.results?.first;
  } catch {
    return undefined;
  }
}

export interface UsedPasskey {
  credential: unknown;
  /// Null when this browser gives no PRF output for the passkey.
  prfOutput: string | null;
  credentialId: string;
}

/// Signs in with whichever passkey the person picks (the server asked
/// for a discoverable one), reading its PRF output in the same prompt.
export async function usePasskey(options: { publicKey: Record<string, unknown> }): Promise<UsedPasskey> {
  const pk = options.publicKey as {
    challenge: string;
    allowCredentials?: { id: string; type: string; transports?: string[] }[];
    extensions?: AuthenticationExtensionsClientInputs;
    [key: string]: unknown;
  };
  if (phonePasskey) return throughPhone("use", pk, "No passkey was used.");
  const publicKey: PublicKeyCredentialRequestOptions = {
    ...(pk as unknown as PublicKeyCredentialRequestOptions),
    challenge: unb64(pk.challenge),
    allowCredentials: (pk.allowCredentials ?? []).map((c) => ({
      type: "public-key" as const,
      id: unb64(c.id),
      transports: c.transports as AuthenticatorTransport[] | undefined,
    })),
    extensions: {
      ...(pk.extensions ?? {}),
      prf: { eval: { first: PRF_SALT } },
    } as AuthenticationExtensionsClientInputs,
  };
  let used: PublicKeyCredential;
  try {
    used = (await navigator.credentials.get({ publicKey })) as PublicKeyCredential;
  } catch (error) {
    if (error instanceof DOMException && (error.name === "NotAllowedError" || error.name === "AbortError")) {
      throw new Cancelled("No passkey was used.");
    }
    throw error;
  }
  const response = used.response as AuthenticatorAssertionResponse;
  const credential = {
    id: used.id,
    rawId: b64(used.rawId),
    type: used.type,
    response: {
      authenticatorData: b64(response.authenticatorData),
      clientDataJSON: b64(response.clientDataJSON),
      signature: b64(response.signature),
      userHandle: response.userHandle ? b64(response.userHandle) : null,
    },
    extensions: {},
  };
  const results = used.getClientExtensionResults() as { prf?: { results?: { first?: ArrayBuffer } } };
  const output = results.prf?.results?.first;
  return { credential, prfOutput: output ? b64(output) : null, credentialId: b64(used.rawId) };
}

/// The output of the account's passkey, which the person picks, to show the
/// worker that it is theirs: nothing of it goes to the server.
export async function openWithPasskey(): Promise<{ prfOutput: string; credentialId: string }> {
  const challenge = b64(crypto.getRandomValues(new Uint8Array(32)));
  const { prfOutput, credentialId } = await usePasskey({ publicKey: { challenge, userVerification: "required" } });
  if (!prfOutput) throw new NoPrf("This browser can't unlock your account with this passkey.");
  return { prfOutput, credentialId };
}

/// A passkey made to lock this device: its id and its PRF output for
/// `salt` (both base64url).
export interface LockKey {
  credentialId: string;
  prf: string;
}

/// Makes a passkey for this device's lock and reads its PRF output for
/// `salt` (base64url), the lock's own. The passkey is kept by the browser
/// or the platform for this site; the server never sees it. Throws
/// `NoPrf` when the passkey gives no PRF output.
export async function makeLockPasskey(salt: string): Promise<LockKey> {
  const prf = { eval: { first: unb64(salt) } };
  let created: PublicKeyCredential;
  try {
    created = (await navigator.credentials.create({
      publicKey: {
        rp: { name: "Moose" },
        user: {
          id: crypto.getRandomValues(new Uint8Array(16)),
          name: "This device's lock",
          displayName: "Moose lock for this device",
        },
        challenge: crypto.getRandomValues(new Uint8Array(32)),
        pubKeyCredParams: [
          { type: "public-key", alg: -7 },
          { type: "public-key", alg: -257 },
        ],
        authenticatorSelection: { userVerification: "required", residentKey: "discouraged" },
        extensions: { prf } as AuthenticationExtensionsClientInputs,
      },
    })) as PublicKeyCredential;
  } catch (error) {
    if (error instanceof DOMException && (error.name === "NotAllowedError" || error.name === "AbortError")) {
      throw new Cancelled("No passkey was made.");
    }
    throw error;
  }
  const results = created.getClientExtensionResults() as { prf?: { enabled?: boolean; results?: { first?: ArrayBuffer } } };
  const credentialId = b64(created.rawId);
  if (results.prf?.enabled === false) throw new NoPrf("This passkey can't lock this device. Use a PIN instead.");
  const output = results.prf?.results?.first;
  return { credentialId, prf: output ? b64(output) : await lockPasskeyPrf(credentialId, salt) };
}

/// The PRF output for `salt` of the passkey `credentialId` (base64url),
/// after its prompt. Throws `Cancelled` when dismissed, `NoPrf` when the
/// passkey gives none.
export async function lockPasskeyPrf(credentialId: string, salt: string): Promise<string> {
  let used: PublicKeyCredential | null;
  try {
    used = (await navigator.credentials.get({
      publicKey: {
        challenge: crypto.getRandomValues(new Uint8Array(32)),
        allowCredentials: [{ type: "public-key", id: unb64(credentialId) }],
        userVerification: "required",
        extensions: { prf: { eval: { first: unb64(salt) } } } as AuthenticationExtensionsClientInputs,
      },
    })) as PublicKeyCredential | null;
  } catch (error) {
    if (error instanceof DOMException && (error.name === "NotAllowedError" || error.name === "AbortError")) {
      throw new Cancelled("The passkey wasn't used.");
    }
    throw error;
  }
  const results = used?.getClientExtensionResults() as { prf?: { results?: { first?: ArrayBuffer } } } | undefined;
  const output = results?.prf?.results?.first;
  if (!output) throw new NoPrf("This passkey can't lock this device. Use a PIN instead.");
  return b64(output);
}

/// A new salt for a lock's passkey: 32 random bytes, base64url.
export function lockSalt(): string {
  return b64(crypto.getRandomValues(new Uint8Array(32)));
}
