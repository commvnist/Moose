// Passkeys on the page (the WebAuthn API isn't available in workers).
//
// A passkey's PRF output unlocks the account's vault. The salt is fixed, so
// the same passkey gives the same output on every device it syncs to.

const PRF_SALT = new TextEncoder().encode("comvoip.v1 vault prf salt 000001");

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
/// The desktop and Android apps (built with VITE_COMVOIP_PACKAGED=1) use
/// passwords: their platforms tie passkeys to domains an app must declare
/// ahead, which self-hosted servers can't be (desktop/README.md).
export async function passkeysLikely(): Promise<boolean> {
  if (import.meta.env.VITE_COMVOIP_PACKAGED === "1") return false;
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

/// Makes a passkey from the server's options and reads its PRF output,
/// asking a second time only on browsers that don't give it on creation.
export async function makePasskey(options: ServerOptions): Promise<MadePasskey> {
  const pk = options.publicKey;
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
