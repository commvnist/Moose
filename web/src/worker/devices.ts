// The account's devices: where each was last used, what other devices did to the
// account, and the answers to that.

import { Problem } from "../problem";
import { claimedName } from "../shared/names";
import type { AccountChange, LastUse, WayIn } from "../shared/protocol";
import type { Saved } from "../shared/store";
import { let_in_by, notice_answer, way_order, way_public } from "../wasm/moose_wasm.js";
import { devices, homeName, keysOf, lookAtHome, ownInfo } from "./account";
import { account, refusal } from "./friends";
import { hub } from "./hub";
import { exportKeyOf } from "./renewal";
import { saved } from "./state";
import { keyOf, vaultOf } from "./vault";

// -- Where they were used ---------------------------------------------------------------

/// When each device of the account was last used, by its key; null where this
/// device isn't signed in.
export async function lastUses(): Promise<LastUse[] | null> {
  if (!saved?.token) return null;
  const response = await account("GET", "/v1/account/sessions");
  await refusal(response);
  const { sessions } = (await response.json()) as { sessions: { device_key: string; used: number }[] };
  return sessions.map(({ device_key, used }) => ({ device: device_key, used }));
}

// -- What was done to the account ----------------------------------------------------------

interface AccountNotice {
  id: number;
  kind: string;
  /// The device that came, or that renewed the account, and the one whose step
  /// it was.
  device_key: string;
  by: string;
  at: number;
}

/// What was done to the account, as a home's answer `said` it. Fails where
/// that is something else, as whatever stands before a home may answer.
function noticesIn(said: unknown): AccountNotice[] {
  const { notices } = said as { notices?: (Partial<AccountNotice> | null)[] };
  const whole = (n: Partial<AccountNotice> | null) => Number.isFinite(n?.id) && Number.isFinite(n?.at) && typeof n?.kind === "string" && typeof n.device_key === "string";
  if (!Array.isArray(notices) || !notices.every(whole)) throw new Error("the home's answer has no list of notices");
  return notices as AccountNotice[];
}

/// What other devices did to the account that this one hasn't answered,
/// the newest first, as the home last said.
let accountNotices: AccountNotice[] = [];
/// Answered here, so a reading on its way then doesn't bring them back.
const answeredNotices = new Set<number>();

/// Since the home's connection ended: its next answer to anything has them
/// read, as that connection may take a while to be tried again.
let due = false;
export function noticesAreDue() {
  due = true;
}
/// The home answered this account's sign-in something.
export function homeAnswered() {
  if (due) void readNotices();
}

/// Reads them: at each sign-in, and when the home says something of the
/// account's changed.
export async function readNotices() {
  due = false;
  if (!saved?.token) return;
  try {
    const response = await account("GET", "/v1/account/notices");
    if (!response.ok) {
      // It may have more to say later; not where it refuses, or knows of none.
      if (response.status >= 500 || response.status === 429) due = true;
      return;
    }
    accountNotices = noticesIn(await response.json());
    tellAnswersKept();
    hub.push();
  } catch (error) {
    due = true;
    console.warn("moose: the account's notices weren't read:", error);
  }
}

export function accountChange(state: Saved, kind: "password" | "sign-in"): AccountChange | null {
  let changes = accountNotices.filter((n) => n.kind === kind && !answeredNotices.has(n.id));
  // One that left since asks for nothing any more.
  if (kind === "sign-in") changes = changes.filter((n) => !ownInfo(state).all.some((d) => d.device === n.device_key && d.gone));
  if (changes.length === 0) return null;
  // Asked of one device at a time, the first that came first: what it let in
  // goes with it.
  const last = kind === "sign-in" ? changes.at(-1)! : changes[0];
  if (kind === "sign-in") changes = changes.filter((n) => n.device_key === last.device_key);
  const by = devices(state).find((d) => d.device === last.device_key);
  return { ids: changes.map((n) => n.id), at: last.at, device: by ? claimedName(by.label) : null };
}

/// The person answered `ids` here. Signed by this device, that counts for the
/// account's others too where a sign-in came after this one.
export async function noticesSeen(ids: number[]) {
  if (!saved) return;
  const answered = accountNotices.filter((n) => ids.includes(n.id)).map(({ id, at }) => ({ id, at }));
  saved.answered = [...(saved.answered ?? []).filter((a) => !ids.includes(a.id)), ...answered];
  for (const id of ids) answeredNotices.add(id);
  // Before the question goes: the app may be closed the moment it has.
  await hub.persist().catch((error: unknown) => console.warn("moose: an answer wasn't kept:", error));
  hub.push();
  await tellAnswers(ids);
}

/// Tells the home what was answered here. Where it can't be reached or can't
/// take it now, the answer stays, and goes at the next reading of the notices;
/// refused for good, it is forgotten, and the question stands again.
async function tellAnswers(ids: number[]) {
  let response: Response;
  try {
    const signature = notice_answer(keysOf(saved!).deviceSeed, location.hostname, JSON.stringify(ids));
    response = await account("POST", "/v1/account/notices/seen", { ids, signature });
  } catch (error) {
    console.warn("moose: an answer waits for the home:", error);
    return;
  }
  if (!response.ok && (response.status >= 500 || [401, 408, 429].includes(response.status))) return;
  if (!response.ok) for (const id of ids) answeredNotices.delete(id);
  keepAnswers((saved?.answered ?? []).filter((a) => !ids.includes(a.id)));
  hub.push();
  await refusal(response);
}

function keepAnswers(left: NonNullable<Saved["answered"]>) {
  if (!saved?.answered || left.length === saved.answered.length) return;
  if (left.length > 0) saved.answered = left;
  else delete saved.answered;
  void hub.persist().catch((error: unknown) => console.warn("moose: an answer the home has is still kept:", error));
}

/// Tells the home the answers it doesn't have yet. Those to what it doesn't
/// tell of any more are done with.
function tellAnswersKept() {
  const left = (saved?.answered ?? []).filter((a) => accountNotices.some((n) => n.id === a.id && n.at === a.at));
  keepAnswers(left);
  const ids = left.map((a) => a.id);
  for (const id of ids) answeredNotices.add(id);
  if (ids.length > 0) void tellAnswers(ids).catch((error: unknown) => console.warn("moose: the home refused an answer:", error));
}

/// The devices that came as the notices `ids` tell, with all that they let in,
/// as far as the account has them now: what goes where that wasn't the person.
export async function notMine(ids: number[]): Promise<string[]> {
  const told = new Set(accountNotices.filter((n) => ids.includes(n.id)).map((n) => n.device_key));
  const isHere = () => !!saved && [...told].every((device) => ownInfo(saved!).all.some((d) => d.device === device));
  if (!isHere()) await lookAtHome();
  if (!saved) return [];
  const { account } = keysOf(saved);
  const all = [...told].flatMap((device) => [device, ...(JSON.parse(let_in_by(account, device)) as string[])]);
  return devices(saved)
    .filter((d) => !d.current && all.includes(d.device))
    .map((d) => d.device);
}

// -- Deleting the account --------------------------------------------------------------------

/// The home's order to delete the account, signed by the way that `way` opens:
/// good for one deletion within five minutes.
export async function deletionBy(way: WayIn): Promise<{ ceremony: string; signature: string }> {
  const state = saved;
  if (!state?.token) throw new Problem("Sign in again on this device to delete your account.");
  const { id, ways } = ownInfo(state);
  let exportKey: string | undefined;
  let recovery: string | undefined;
  if ("password" in way) {
    const { wraps } = await vaultOf(state.token);
    const key = keyOf(wraps);
    if (!key) throw new Problem("Your server didn't give what belongs to your password. Try again in a moment.");
    exportKey = await exportKeyOf(way.password, homeName(state), wraps, key);
  } else {
    recovery = way.recovery.trim();
    let known: string | null = null;
    try {
      known = way_public(undefined, recovery);
    } catch {
      // Not a key at all.
    }
    if (known !== ways.recovery) throw new Problem("That isn't your recovery key.");
  }
  const { ceremony, challenge } = await hub.api<{ ceremony: string; challenge: string }>("/v1/account/challenge", {});
  return { ceremony, signature: way_order(exportKey, recovery, location.hostname, "delete", id, challenge) };
}
