// Whether the browser keeps what the app stores here. One that runs low on
// room may delete all of a site's databases, unless it said that it won't.

import { desktop } from "./desktop";

/// Whether this is one of the apps, not the website. Their web view gives no
/// such promise, and nobody to ask for it.
const inApp = import.meta.env.VITE_MOOSE_PACKAGED === "1" || !!desktop;

/// Whether the browser said that it keeps what is stored; true too in the
/// apps, where asking changes nothing.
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
