// The account's password and the account code that goes with it: a sign-in by
// both, and the code as this device keeps it.

import { Problem } from "../problem";
import type { VaultItem } from "../shared/vault";
import { account_code, is_account_code, PasswordLogin } from "../wasm/moose_wasm.js";
import { hub } from "./hub";
import { saved } from "./state";

/// Reads the account's vault items with the session `token`.
type Read = (token: string) => Promise<VaultItem[]>;

/// The code of a problem with a name and what was given with it: together
/// they are no account's here, whichever of the two is wrong.
export const NO_MATCH = "NO_MATCH";

/// What a new password comes with (`PasswordRegistration.finish`): what its
/// home is given, its export key, and the vault key wrapped under it with the
/// new account code.
export interface PasswordMade {
  upload: string;
  exportKey: string;
  wrapped: string;
}

/// The account code, which belongs to the password the account has now, and
/// that password's wrap, which holds it.
export async function ownCode(read: Read): Promise<{ code: string; wrapped: string }> {
  if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device first.");
  const wrapped = (await read(saved.token)).find((i) => i.item === "wrap/password")?.ciphertext;
  if (!wrapped) throw new Problem("Your account has no password yet.");
  try {
    return { code: account_code(wrapped, saved.vaultKey), wrapped };
  } catch {
    throw new Problem("Your server didn't give what belongs to your password. Try again in a moment.");
  }
}

/// A sign-in by `password` on a device of the account, which has the code
/// that goes with it.
export async function ownLogin(password: string, read: Read): Promise<{ login: PasswordLogin; wrapped: string }> {
  const { code, wrapped } = await ownCode(read);
  return { login: new PasswordLogin(password, code), wrapped };
}

/// Keeps the account code, for when this device is signed out of its account
/// and its person signs in to it again by the password. Another account's
/// doesn't open.
export function noteCode(wrapped: string | undefined) {
  if (!saved?.vaultKey || !wrapped) return;
  let code: string;
  try {
    code = account_code(wrapped, saved.vaultKey);
  } catch {
    return;
  }
  if (code === saved.accountCode) return;
  saved.accountCode = code;
  void hub.persist().catch((error: unknown) => console.warn("moose: the account code isn't kept yet:", error));
}

/// Signs in to the account `name` here by its password, for the device `of`
/// gives, asked once the password is known to be right, or for none. `typed`:
/// the account code; left empty, the one that a device signed out of its
/// account still has.
export async function signInByPassword<Device extends { deviceKey: string }>(name: string, password: string, typed: string, of?: (name: string) => Promise<Device>) {
  const code = typed.trim() || saved?.accountCode;
  if (!code) throw new Problem("Enter your account code too.", "CODE");
  if (!is_account_code(code)) throw new Problem("That isn't an account code. Check it for a missing or mistyped character.", "CODE");
  const login = new PasswordLogin(password, code);
  try {
    const started = await hub.api<{ ceremony: string; response: string }>("/v1/account/password/login/start", { name, request: login.request });
    let finished: { finalization: string; exportKey: string };
    try {
      finished = JSON.parse(login.finish(started.response)) as typeof finished;
    } catch {
      throw new Problem(
        typed.trim()
          ? "That name, password and account code don't match an account here."
          : "That didn't sign you in. If your password was changed on another device, type its new account code too.",
        NO_MATCH,
      );
    }
    const device = await of?.(name);
    const session = await hub.api<{ token: string; name: string }>("/v1/account/password/login/finish", {
      ceremony: started.ceremony,
      finalization: finished.finalization,
      ...(device ? { device_key: device.deviceKey } : {}),
    });
    return { session, exportKey: finished.exportKey, device };
  } finally {
    login.free();
  }
}
