// Whether the browser keeps what the app stores here. One that runs low on
// room may delete all of a site's databases, unless it said that it won't.

import { inApp } from "./system";

/// Whether the browser said that it keeps what is stored; true too in the
/// apps, whose web view gives no such promise and nobody to ask for it.
export async function isKept(): Promise<boolean> {
  if (inApp) return true;
  return (await navigator.storage?.persisted?.().catch(() => false)) ?? false;
}

/// Whether this browser can be asked at all.
export const canAsk = typeof navigator !== "undefined" && typeof navigator.storage?.persist === "function";

/// Asks the browser to keep what is stored, and answers whether it does now.
/// Not `byPerson`: only where the browser decides without a question, so not
/// in Firefox, which shows one.
export async function askToKeep(byPerson: boolean): Promise<boolean> {
  if (await isKept()) return true;
  if (!canAsk || (!byPerson && /Firefox\//.test(navigator.userAgent))) return false;
  return navigator.storage.persist().catch(() => false);
}

/// That an account of this server is on this device, and nothing about it.
/// Browsers that delete the databases leave this; signing out and erasing
/// the device take it along (`clearBrowser`).
const HAD_ACCOUNT = "moose.hadAccount";

export function noteAccount() {
  try {
    localStorage.setItem(HAD_ACCOUNT, "1");
  } catch {
    // Storage refused, as a private window may: a loss isn't told of there.
  }
}

/// Whether this device had an account that it was never signed out of.
export function hadAccount(): boolean {
  try {
    return localStorage.getItem(HAD_ACCOUNT) !== null;
  } catch {
    return false;
  }
}

export function forgetHadAccount() {
  try {
    localStorage.removeItem(HAD_ACCOUNT);
  } catch {
    // Nothing was noted.
  }
}
