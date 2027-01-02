// Signing in: this device's own sign-in at its home, which its key renews, and
// a new device that comes into the account by its password or recovery key. A
// way in gives no more than a few minutes in which the vault can be read and
// one step added; what signs in after that is the device's own key.

import { Problem } from "../problem";
import { passwordProblem } from "../password";
import type { AccountInfo, Vault, Wraps } from "../shared/pieces";
import type { HomeScreen } from "../shared/protocol";
import { present } from "../shared/standing";
import { SignIns } from "../shared/signins";
import { socialDefaults, type ListEntry, type Saved } from "../shared/store";
import { indexOf, lacksAll, listingOf, olderIn, type Listing, type VaultSeen } from "../shared/vault";
import { ShutOut, fetch } from "../shared/ways";
import { come_in_step, names_meant, new_device, public_key_of, seal_to_device, secrets_number, unwrap_for_password, unwrap_for_recovery, way_order, way_public } from "../wasm/moose_wasm.js";
import { atHome, deviceLabel, enter, heard, infoOf, isListed, keysOf, lastRenewalIn, lookAtHome, named, NOT_REACHED, offered, ownDevice, ownInfo, put, type Entered, type Made } from "./account";
import { begun, limitOf } from "./friends";
import { hub } from "./hub";
import { NO_MATCH, ticketByPassword, type Ticket } from "./password";
import { strict } from "./people";
import { groundOf, LISTS_OLDER, renewAccount, renewArriving, secretsIn, type Ground } from "./renewal";
import { saved, store } from "./state";
import { openVault, VAULT } from "./vault";

/// What a sign-in asks of worker.ts.
interface Hands {
  /// Before a server is asked to take this device into an account.
  ready: () => Promise<void>;
  /// Keeps `state` as this browser's account and opens it.
  finish: (state: Saved, session: { token: string }) => Promise<void>;
  /// This device, which kept its account, is signed in to it again.
  again: (token: string) => Promise<void>;
  /// The intent that joins with an invite's secret.
  joinIntent: (secret: string) => unknown;
  /// What a device is told of `older` items the home left out.
  missing: (older: string[]) => string;
  /// The person typed the recovery key, which this device couldn't show.
  typedRecovery: () => Promise<void>;
  /// A request of this account's own sign-in was answered.
  answered: () => void;
  /// Every list is to be read and saved.
  syncAll: () => void;
}
let hands: Hands;

/// Sets up the sign-ins; before this, nobody signs in.
export function startSignIns(from: Hands) {
  hands = from;
}

// -- This device's own sign-in ------------------------------------------------------

/// This device's sign-in, renewed while it is used (signins.ts).
export const signInsHere = new SignIns({
  now: () => saved && { token: saved.token, kept: saved.signIn },
  async stored() {
    const kept = (await store?.load().catch(() => null)) as Saved | null | undefined;
    return kept && saved && kept.home === saved.home && keysOf(kept).deviceSeed === keysOf(saved).deviceSeed ? kept.token : null;
  },
  async take(was, kept) {
    // Another account may be signed in to here since.
    if (saved?.token !== was) return;
    saved.token = kept.token;
    saved.signIn = kept;
    await hub.persist();
  },
  async enter() {
    const entered = await enterHere();
    return "token" in entered ? entered.token : null;
  },
  strict: () => strict("password90"),
});

/// Signs this device in to its account by its key. Where the home doesn't let
/// it in, its steps are looked at: only they, and never the refusal, say
/// whether this device was taken off.
export async function enterHere(): Promise<Entered> {
  if (!saved) throw new Problem("This device isn't signed in any more.");
  const entered = await enter(ownInfo(saved).id, keysOf(saved).deviceSeed);
  if ("refused" in entered) await lookAtHome();
  return entered;
}

/// How often the sign-in's age is looked at while the app runs.
const TEND_MS = 6 * 3600 * 1000;
signInsHere.watch(TEND_MS);

/// A request to this account's home with `token`; a network failure is
/// a Problem the person can act on.
///
/// Where this device's own sign-in has ended, it is renewed first.
export async function authed(token: string, method: string, path: string, body?: unknown): Promise<Response> {
  const own = signInsHere.current(token);
  const response = await sentAs(own, method, path, body);
  if (response.ok && own === saved?.token) hands.answered();
  if (response.status !== 401) return response;
  const said = (await response.clone().json().catch(() => null)) as { code?: string } | null;
  // Any other says that a proof was wrong.
  if (said?.code && said.code !== "NOT_AUTHENTICATED") return response;
  if (own !== saved?.token) {
    // Renewed while this was on its way, which ended the one it went with.
    const since = signInsHere.current(own);
    return since !== own && since === saved?.token ? sentAs(since, method, path, body) : response;
  }
  const next = await signInsHere.renew(own);
  if (!next) {
    if (signInsHere.unsure(own)) {
      renewLater(own);
      throw new Problem(NOT_REACHED);
    }
    return response;
  }
  void hub.syncList();
  return sentAs(next, method, path, body);
}

/// Has the sign-in with `own` renewed in a while, where the home gave no
/// answer: what waits for it may ask for nothing more by itself.
function renewLater(own: string) {
  renewSoon ??= setTimeout(() => {
    renewSoon = null;
    if (saved?.token === own) void authed(own, "GET", "/v1/account/me").catch(() => undefined);
  }, RENEW_AGAIN_MS);
}

let renewSoon: ReturnType<typeof setTimeout> | null = null;
const RENEW_AGAIN_MS = 30 * 1000;

/// A request to this account's home without its sign-in.
export function unsigned(path: string, body: unknown): Promise<Response> {
  return fetch(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body), ...limitOf(path) });
}

async function sentAs(token: string, method: string, path: string, body: unknown): Promise<Response> {
  try {
    // Bytes go as they are; anything else as JSON.
    const raw = body instanceof Uint8Array;
    const send = (limit: { signal?: AbortSignal }) =>
      fetch(path, {
        method,
        headers: {
          authorization: `Bearer ${token}`,
          ...(body ? { "content-type": raw ? "application/octet-stream" : "application/json" } : {}),
        },
        body: raw ? (body as Uint8Array<ArrayBuffer>) : body ? JSON.stringify(body) : undefined,
        ...limit,
      });
    const reads = method === "GET" && path.startsWith(VAULT);
    // Pictures take as long as the connection needs.
    const response = await (reads ? begun((signal) => send({ signal })) : send(raw ? {} : limitOf(path)));
    // A page is something else's between here and the home.
    if (response.ok && (response.headers.get("content-type") ?? "").startsWith("text/html")) throw new Error("a page answered");
    return response;
  } catch (error) {
    throw new Problem(error instanceof ShutOut ? error.message : NOT_REACHED);
  }
}

// -- The device that is to come in -----------------------------------------------------

/// This browser's device while signing in, kept in memory and in the
/// browser's store until a sign-in succeeds: a home that took it but whose
/// answer was lost lists it already, so a later attempt, after a reload too,
/// goes on with it rather than list a device no one holds.
export interface PendingDevice {
  deviceSeed: string;
  deviceKey: string;
  /// The account it was made for, once one is known: a device key never
  /// serves two.
  of: string | null;
  /// The account a signed-in device offered to let it into, kept until this
  /// device is signed in to it or the person declines it.
  offered?: Offer | null;
}

/// What a signed-in device says of the account a new one is to join.
export interface Offer {
  account: string;
  /// How far the account's steps go: what the home gives has to reach there.
  number: number;
  head: string;
  /// The name the home has for it.
  name: string;
  /// What that device saw of the vault.
  seen: VaultSeen;
  /// The relay for the new device's answer.
  answer: string;
  /// The one-time key that the answer is sealed to, and this device's own.
  signedIn: string;
  public: string;
}

let pending: PendingDevice | null = null;

export async function pendingDevice(): Promise<PendingDevice> {
  pending ??= (await store?.loadSigningIn<PendingDevice>()) ?? null;
  if (!pending) {
    const made = JSON.parse(new_device()) as { deviceSeed: string; deviceKey: string };
    pending = { ...made, of: null };
    await keepPending();
  }
  return pending;
}

/// The one there is, if any.
export async function pendingHere(): Promise<PendingDevice | null> {
  return (pending ??= (await store?.loadSigningIn<PendingDevice>()) ?? null);
}

/// Saves the pending device before the home can learn of it.
export async function keepPending() {
  if (!store) throw new Problem("This browser can't save anything for this site. Allow site data and try again.");
  await store.saveSigningIn(pending);
}

export async function dropPending() {
  pending = null;
  await store?.saveSigningIn(null);
}

/// The device to come into the account `id` with.
export async function pendingFor(id: string): Promise<PendingDevice> {
  let device = await pendingDevice();
  if (device.of !== null && device.of !== id) {
    await dropPending();
    device = await pendingDevice();
  }
  if (device.of !== id) {
    device.of = id;
    await keepPending();
  }
  return device;
}

// -- By a way into the account ---------------------------------------------------------

const ANOTHER = "That's another account than the one on this device.";
const NOT_ITS_ACCOUNT = "Your server gave an account that isn't the one you have the keys to. Don't go on: ask whoever runs it.";

/// The steps of the account that `at` is for, of which the way in is `way`:
/// whoever made up another account couldn't have put that there.
async function stepsOf(at: Ticket, way: { password: string } | { recovery: string }): Promise<string> {
  const there = await atHome(at.account);
  if (there.is !== "here") throw new Problem(NOT_REACHED);
  const of = infoOf(there.account);
  const holds = "password" in way ? of.ways.password === way.password : of.ways.recovery === way.recovery;
  if (of.id !== at.account || of.ahead || !holds) throw new Problem(NOT_ITS_ACCOUNT);
  return there.account;
}

/// What a way in gave, and how to ask for another: the home ends one after a
/// few minutes, and as another device changes the account.
interface Entry extends Ticket {
  again: () => Promise<Ticket>;
}

/// Does `step` with the ticket of `at`, and once more with a new one where the
/// home ended that.
async function ticketed<T>(at: Entry, step: () => Promise<T>): Promise<T> {
  try {
    return await step();
  } catch (error) {
    if (!(error instanceof Problem) || error.status !== 401) throw error;
    const next = await at.again();
    if (next.account !== at.account) throw new Problem(NOT_ITS_ACCOUNT);
    at.ticket = next.ticket;
    return step();
  }
}

/// What a sign-in by a way goes on with.
interface Arrival {
  at: Entry;
  device: PendingDevice;
  read: () => Promise<Ground>;
  approve: { approveExportKey: string } | { approveRecovery: string };
  /// The account's password, for where the account is to be renewed.
  password: string;
  inviteCode?: string;
}

/// Goes on with a sign-in that stopped as the account's home didn't give all of
/// the vault, after reading that again.
let stopped: ((anyway: boolean) => Promise<void>) | null = null;

/// A sign-in by the recovery key that waits for the person to choose a new
/// password and who stays: the account is renewed with it.
let arriving: {
  at: Entry;
  recovery: string;
  device: PendingDevice | null;
  read: () => Promise<Ground>;
  /// The devices the person was shown.
  seen: string[];
  inviteCode?: string;
} | null = null;

/// Gives up the sign-ins that wait for the person.
export function signInStop() {
  arriving = null;
  stopped = null;
}

/// Signs in with the account's password and its account code, and answers what
/// that password opens things by.
export async function signInPassword(asTyped: string, password: string, typed: string, inviteCode?: string): Promise<string> {
  const { at: first, exportKey } = await underItsName(asTyped, (name) => ticketByPassword(name, password, typed));
  const at: Entry = { ...first, again: async () => (await ticketByPassword(first.name, password, typed)).at };
  const way = { password: way_public(exportKey) };
  const account = await stepsOf(at, way);
  if (saved) {
    await signInKept(at.account, account);
    return exportKey;
  }
  const device = await pendingFor(at.account);
  const read = async () => groundOf(at.ticket, await stepsOf(at, way), (wraps) => unwrap_for_password(wraps.password!, exportKey));
  await arrive({ at, device, read, approve: { approveExportKey: exportKey }, password, inviteCode }, false);
  return exportKey;
}

/// The device that kept its account, of which the person showed a way in, is
/// signed in to it again by its key.
async function signInKept(id: string, account: string) {
  if (ownInfo(saved!).id !== id) throw new Problem(ANOTHER);
  await heard(account);
  if (!saved) return;
  const entered = await enterHere();
  if (!saved) return;
  if ("refused" in entered) throw new Problem(entered.says);
  await hands.again(entered.token);
}

/// Goes on with the sign-in that was stopped, after reading the vault again.
export async function signInGoOn(anyway: boolean) {
  if (!stopped) throw new Problem("Start again: the sign-in was interrupted.");
  await stopped(anyway);
}

const ATTEMPTS = 4;

/// Stops a sign-in to a vault, as `listing` has it, that the home didn't give
/// all of; `next` goes on with it.
function whole(listing: Listing, next: NonNullable<typeof stopped>) {
  const older = olderIn(listing);
  if (older.length === 0) return;
  signInStop();
  stopped = next;
  throw new Problem(hands.missing(older), LISTS_OLDER);
}

/// Puts this device on the account by the way that `p` came with, and signs it
/// in. Where the account owes a renewal, that is one step with it.
async function arrive(p: Arrival, anyway: boolean) {
  const { newCode, ...of } = await ticketed(p.at, () => putIn(p, anyway));
  await signInNew(p.device, of, { inviteCode: p.inviteCode, anyway, byPassword: true, newCode });
}

/// The account once this device is on it, with its vault's key.
async function putIn(p: Arrival, anyway: boolean): Promise<{ account: string; vaultKey: string; newCode: boolean }> {
  const { at, device } = p;
  const ground = await p.read();
  let { account, vaultKey } = ground;
  const before = infoOf(account);
  const { secrets } = ground;
  let newCode = false;
  if (!isListed(before, device.deviceKey)) {
    const listing = listingOf(ground.opened, { of: "", n: 0, items: {} }, { device: device.deviceKey, steps: before.number, devices: before.devices.map((d) => d.device) });
    if (!anyway) whole(listing, (anyway) => arrive(p, anyway));
    await hands.ready();
    const label = deviceLabel();
    if (before.owesRenewal) {
      ({ account, vaultKey } = await renewArriving({ token: at.ticket, read: p.read, deviceSeed: device.deviceSeed, label, approve: p.approve, password: p.password, remove: [], seen: null, anyway }));
      newCode = true;
    } else {
      const details = JSON.stringify({ label, browser: true, startedFrom: listing.index?.n ?? 0 });
      account = await comeIn(at.ticket, device, account, secrets, p.approve, details, { [device.deviceKey]: seal_to_device(vaultKey, secrets_number(secrets), device.deviceSeed, device.deviceKey) });
    }
  } else await hands.ready();
  return { account, vaultKey, newCode };
}

/// Adds `device` to the account by a step that a way in signs.
async function comeIn(
  ticket: string,
  device: PendingDevice,
  account: string,
  secrets: string,
  approve: Arrival["approve"],
  details: string,
  devices: Record<string, string>,
): Promise<string> {
  const [exportKey, recovery] = "approveExportKey" in approve ? [approve.approveExportKey, undefined] : [undefined, approve.approveRecovery];
  for (let attempt = 1; ; attempt++) {
    const made = JSON.parse(come_in_step(account, device.deviceSeed, secrets, exportKey, recovery, details, Date.now())) as Made;
    const first = await put(ticket, "/v1/account/steps", { steps: made.step, devices }, account, made);
    if (first === null) return made.account;
    // Renewed meanwhile, the account has other keys than those read.
    const next = offered(account, first).account;
    if (attempt === ATTEMPTS || next === account || infoOf(next).vaultId !== infoOf(account).vaultId) throw new Problem("Your account was changed on another device meanwhile. Sign in again.");
    account = next;
  }
}

export interface ComesIn {
  inviteCode?: string;
  /// What the device that let this one in saw of the vault.
  seen?: VaultSeen;
  /// Whatever the home left out.
  anyway?: boolean;
  /// The person gave the account's password here.
  byPassword?: boolean;
  /// The account got a new code with this.
  newCode?: boolean;
}

/// Signs `device`, which the account lists by now, in to it by its key, and
/// starts from what the vault holds. `of`: the account's steps as far as this
/// device knows them, and its vault's key; `key` finds that where it came sealed
/// to this device.
export async function signInNew(device: PendingDevice, of: { account: string; vaultKey: string | ((wraps: Wraps, of: AccountInfo) => string) }, how: ComesIn) {
  const entered = await enter(infoOf(of.account).id, device.deviceSeed);
  if ("refused" in entered) throw new Problem(entered.says);
  const answer = await authed(entered.token, "GET", VAULT);
  if (!answer.ok) throw new Problem(NOT_REACHED);
  const given = (await answer.json()) as Vault;
  const vaultKey = typeof of.vaultKey === "string" ? of.vaultKey : of.vaultKey(given.wraps, infoOf(of.account));
  const opened = openVault(vaultKey, given);
  if (how.seen && !how.anyway) {
    const { number, devices } = infoOf(of.account);
    const me = { device: device.deviceKey, steps: number, devices: devices.map((d) => d.device) };
    whole(listingOf(opened, how.seen, me), (anyway) => signInNew(device, of, { ...how, anyway }));
  }
  const textOf = (item: string) => opened.items.find((i) => i.item === item)?.text ?? null;
  /// What `item` holds; null where the home left it out, or gave something
  /// that doesn't open.
  const held = <T>(item: string): T | null => {
    try {
      return JSON.parse(textOf(item) ?? "null") as T | null;
    } catch {
      return null;
    }
  };
  const renewed = secretsIn(textOf("secrets"));
  if (!renewed) throw new Problem("Your server didn't give what opens your account. Try again in a moment.");
  const host = location.host;
  const list = held<ListEntry[]>("servers");
  const entries = (list ?? []).filter((e) => e.server);
  const root = entries.find((e) => e.server === host)?.root;
  const profileKey = held<{ key: string }>("profile")?.key;
  const last = lastRenewalIn(textOf("last-renewal"));
  const { inviteCode, seen, anyway, byPassword, newCode } = how;
  // Another device, which has seen newer lists than these, says so itself
  // (`lookAtStarts`): the person is asked only where there is none.
  const alone = infoOf(of.account).devices.length < 2;
  const listsFrom = seen || !alone ? 0 : (indexOf(textOf("index") ?? "null")?.at ?? 0);
  const state: Saved = {
    ...(profileKey ? { profileKey } : {}),
    home: host,
    identity: JSON.stringify({ account: of.account, secrets: renewed.secrets, deviceSeed: device.deviceSeed }),
    pastKeys: renewed.keys,
    ...(last ? { lastRenewal: last } : {}),
    ownKeyOf: secrets_number(renewed.secrets),
    ...((inviteCode || !list || present(entries).some((e) => e.server === host)) && {
      server: {
        snapshot: null,
        // Signed in only, to the community the list names; or, from
        // this server's invite page, joining with that invite.
        intent: JSON.stringify(inviteCode ? hands.joinIntent(inviteCode) : root ? { root } : {}),
        inviteLink: null,
      },
    }),
    list: entries.filter((e) => e.server === host),
    vaultKey,
    token: entered.token,
    ...socialDefaults(),
    // What the other one saw, this one doesn't hold yet.
    ...(seen ? { vaultSeen: { ...seen, lacks: lacksAll(seen) } } : {}),
    ...(listsFrom ? { listsFrom } : {}),
    ...(byPassword ? { keyStore: true } : {}),
    ...(newCode ? { newCode: true } : {}),
    // The person was told just now.
    ...(anyway ? { olderLists: { at: Date.now(), back: false, done: true }, listsAnyway: true } : {}),
  };
  await hands.finish(state, entered);
  signInStop();
  await dropPending();
  hands.syncAll();
}

// -- By the recovery key ------------------------------------------------------------------

/// Begins to sign in with the recovery key to the account whose name was
/// typed, for someone who has no other way in, and answers its devices.
export async function signInRecovery(asTyped: string, typed: string, inviteCode?: string): Promise<HomeScreen["devices"]> {
  const recovery = typed.trim();
  let way: { recovery: string };
  try {
    way = { recovery: way_public(undefined, recovery) };
  } catch {
    throw new Problem("That isn't a recovery key. Check it for a missing or mistyped character.");
  }
  const first = await underItsName(asTyped, (name) => ticketByRecovery(name, recovery));
  const at: Entry = { ...first, again: () => ticketByRecovery(first.name, recovery) };
  const account = await stepsOf(at, way);
  if (saved && ownInfo(saved).id !== at.account) throw new Problem(ANOTHER);
  const read = async () => groundOf(at.ticket, await stepsOf(at, way), (wraps) => unwrap_for_recovery(wraps.recovery!, recovery));
  if (saved) await heard(account);
  // The names of its devices open with the account's secrets alone.
  const { secrets } = await read();
  const own = saved && ownDevice(saved);
  const listed = infoOf(account, secrets).devices.map(({ device, label, addedAt, letInBy }) => ({ device, label, addedAt, letInBy, current: device === own }));
  const device = saved ? null : await pendingFor(at.account);
  signInStop();
  arriving = { at, recovery, device, read, seen: listed.map((d) => d.device), inviteCode };
  return listed.filter((d) => d.device !== device?.deviceKey);
}

/// Ends the sign-in that `signInRecovery` began: renews the account with the
/// new `password`, by which all of its devices but those in `keep` leave it.
export async function signInRenew(password: string, keep: string[], anyway?: boolean) {
  if (!arriving) throw new Problem("Start again: the sign-in was interrupted.");
  const { at, device, recovery, read, seen, inviteCode } = arriving;
  const problem = await passwordProblem(password, [at.name]);
  if (problem) throw new Problem(problem);
  const own = device ? public_key_of(device.deviceSeed) : ownDevice(saved!);
  const off = seen.filter((d) => d !== own && !keep.includes(d));
  if (device) {
    await hands.ready();
    const renewed = await ticketed(at, () =>
      renewArriving({ token: at.ticket, read, deviceSeed: device.deviceSeed, label: deviceLabel(), approve: { approveRecovery: recovery }, password, remove: off, seen, anyway }),
    );
    await signInNew(device, renewed, { inviteCode, anyway, byPassword: true, newCode: true });
  } else {
    await signInKept(at.account, (await ticketed(at, read)).account);
    await renewAccount({ way: { recovery }, next: password, off, seen, anyway });
  }
  if (!saved) return;
  signInStop();
  await hands.typedRecovery();
}

/// Shows the home that the person has the recovery key of the account `name`.
async function ticketByRecovery(name: string, recovery: string): Promise<Ticket> {
  const wrong = () => new Problem("That name and recovery key don't match an account here.", NO_MATCH);
  const account = await named(name);
  if (!account) throw wrong();
  const { id } = infoOf(account);
  const { ceremony, challenge } = await hub.api<{ ceremony: string; challenge: string }>("/v1/account/challenge", {});
  const signature = way_order(undefined, recovery, location.hostname, "sign-in", id, challenge);
  return hub.api<Ticket>("/v1/account/recovery/login", { name, ceremony, signature }).catch((e: unknown) => {
    throw e instanceof Problem && e.status === 401 ? wrong() : e;
  });
}

// -- Under which name --------------------------------------------------------------------

/// The names the account may have here of what someone typed to sign in with,
/// which may be what they are called: the likeliest first.
export function namesHere(asTyped: string): string[] {
  const typed = asTyped.trim().toLowerCase();
  const at = typed.lastIndexOf("@");
  if (at >= 0 && typed.slice(at + 1) !== location.hostname) throw new Problem(`That account is on ${typed.slice(at + 1)}. Sign in there.`);
  return JSON.parse(names_meant(at < 0 ? typed : typed.slice(0, at))) as string[];
}

/// The longest wait, in seconds, for the server to take the next name.
const NEXT_NAME_WAIT_S = 10;

/// Signs in by `signIn` under what was typed, and only where that is no
/// account's, under the next name it may mean. Each is a try of its own to
/// the server, which is waited for where it asks for that.
export async function underItsName<T>(asTyped: string, signIn: (name: string) => Promise<T>): Promise<T> {
  let refused: Problem | null = null;
  for (const name of namesHere(asTyped)) {
    const again = async (error: unknown) => {
      if (!refused || !(error instanceof Problem) || !error.wait || error.wait > NEXT_NAME_WAIT_S) throw error;
      await new Promise((done) => setTimeout(done, error.wait! * 1000));
      return signIn(name);
    };
    try {
      return await signIn(name).catch(again);
    } catch (error) {
      if (!(error instanceof Problem) || error.code !== NO_MATCH) throw error;
      refused = error;
    }
  }
  throw new Problem(
    `${refused!.message} If your name was taken when you joined, yours has a number at its end. Someone in your community can look it up under your name there.`,
    NO_MATCH,
  );
}
