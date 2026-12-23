// Whether the browser keeps what the app stores here. One that runs low on
// room may delete all of a site's databases, unless it said that it won't.

import { desktop } from "./desktop";

/// Whether this is one of the apps, not the website. Their web view gives no
/// such promise, and nobody to ask for it.
export const inApp = import.meta.env.VITE_MOOSE_PACKAGED === "1" || !!desktop;

const agent = typeof navigator === "undefined" ? "" : navigator.userAgent;
export const firefox = /Firefox\//.test(agent);
/// Safari, and every browser on an iPhone or iPad. It deletes what a site's
/// scripts stored, a cookie included, after 7 days of its use without a visit
/// to the site, whatever it answered; not for a site added to the Home Screen
/// or the Dock.
export const forgetsUnvisited =
  !inApp &&
  /AppleWebKit\//.test(agent) &&
  !/Chrom(e|ium)\/|Android/.test(agent) &&
  !matchMedia("(display-mode: standalone)").matches;

/// Whether the browser said that it keeps what is stored; true too in the
/// apps, where asking changes nothing.
export async function isKept(): Promise<boolean> {
  if (inApp) return true;
  return (await navigator.storage?.persisted?.().catch(() => false)) ?? false;
}

/// Whether the browser may delete it by itself.
export async function atRisk(): Promise<boolean> {
  return forgetsUnvisited || !(await isKept());
}

/// Whether this browser can be asked at all.
export const canAsk = typeof navigator !== "undefined" && typeof navigator.storage?.persist === "function";

/// Asks the browser to keep what is stored, and answers whether it does now.
/// Not `byPerson`: only where the browser decides without a question, so not
/// in Firefox, which shows one.
export async function askToKeep(byPerson: boolean): Promise<boolean> {
  if (await isKept()) return true;
  if (!canAsk || (!byPerson && firefox)) return false;
  return navigator.storage.persist().catch(() => false);
}

/// That an account of this server is on this device, and nothing about it.
/// Kept twice. Chromium leaves localStorage as it deletes the databases;
/// Firefox deletes both and leaves the cookie. Safari may delete all three.
/// Signing out and erasing the device take it along (`clearBrowser`).
const HAD_ACCOUNT = "moose.hadAccount";
const YEAR_S = 365 * 24 * 60 * 60;

function setCookie(seconds: number) {
  document.cookie = `${HAD_ACCOUNT}=1; Max-Age=${seconds}; Path=/; Secure; SameSite=Strict`;
}

export function noteAccount() {
  try {
    setCookie(YEAR_S);
    localStorage.setItem(HAD_ACCOUNT, "1");
  } catch {
    // Storage refused, as a private window may: a loss isn't told of there.
  }
}

/// Whether this device had an account that it was never signed out of.
export function hadAccount(): boolean {
  try {
    if (document.cookie.split("; ").some((c) => c.startsWith(`${HAD_ACCOUNT}=`))) return true;
    return localStorage.getItem(HAD_ACCOUNT) !== null;
  } catch {
    return false;
  }
}

/// Runs `leave`, which takes the account from this device, with the note gone
/// before anything else: cut short, it isn't a loss. Back where it failed.
export async function notingFirst<T>(leave: () => Promise<T>): Promise<T> {
  forgetHadAccount();
  try {
    return await leave();
  } catch (error) {
    noteAccount();
    throw error;
  }
}

export function forgetHadAccount() {
  try {
    setCookie(0);
    localStorage.removeItem(HAD_ACCOUNT);
  } catch {
    // Nothing was noted.
  }
}
