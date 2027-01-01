// Open sign-up: whether the server shown takes it, and whether a setup link
// still works.

import { fetch } from "../shared/ways";
import { Problem } from "../problem";
import { PasswordRegistration } from "../wasm/moose_wasm.js";
import { hub as up } from "./hub";

export async function signupOpen(): Promise<boolean> {
  try {
    const response = await fetch("/v1/signup", { cache: "no-store" });
    return response.ok && ((await response.json()) as { open?: boolean }).open === true;
  } catch {
    return false;
  }
}

/// Whether the setup link with `token` still works, asked by starting an
/// account with it and leaving it there: a start uses nothing up, and the
/// server forgets it after some minutes. True where the server doesn't say.
export async function setupLinkWorks(token: string, unsure = true): Promise<boolean> {
  // Never used after: it only has to be of the right form.
  const registration = new PasswordRegistration("setup");
  try {
    await up.api("/v1/account/password/register/start", {
      name: "setup",
      request: registration.request,
      ...up.admissionBody({ claimToken: token }, "setup"),
    });
    return true;
  } catch (error) {
    return unsure && !(error instanceof Problem && error.code === "NOT_PERMITTED");
  } finally {
    registration.free();
  }
}
