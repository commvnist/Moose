// The account as a chain of signed steps (crates/identity/src/chain.rs): what
// it says, where its home's copy stands against this device's, and the steps
// this device adds. Every step goes to the home first. What is heard of the
// account from anybody is followed only where its steps hold.

import { Problem } from "../problem";
import { b64 } from "../shared/bytes";
import type { AccountDevice, AccountInfo, LastRenewal } from "../shared/pieces";
import type { HomeScreen } from "../shared/protocol";
import { APP } from "../shared/name";
import { isOutdated } from "../shared/newKey";
import { nameIn } from "../shared/ownName";
import { refusalOf } from "../shared/refusal";
import type { Saved } from "../shared/store";
import { account_reaches, kept, offer_account, public_key_of, read_account, sign_in, sign_out_step } from "../wasm/moose_wasm.js";
import { hub } from "./hub";
import { allSpaces, conn, saved } from "./state";

/// What `Saved.identity` holds.
export interface Keys {
  /// The account's steps, as far as this device knows them (`Account`).
  account: string;
  /// Its secrets, one more with each renewal.
  secrets: string;
  deviceSeed: string;
}

export const keysOf = (state: Pick<Saved, "identity">): Keys => JSON.parse(state.identity) as Keys;

/// Those asked for last, by their steps: reading one checks all its
/// signatures, and each push asks for this account's own.
const infos = new Map<string, AccountInfo>();
const INFOS_KEPT = 32;

/// What the steps of `account` say. `secrets`: those of this account, which
/// alone open the names of its devices. Throws where they don't hold.
export function infoOf(account: string, secrets?: string): AccountInfo {
  const of = `${secrets ?? ""} ${account}`;
  let known = infos.get(of);
  if (known) infos.delete(of);
  if (!known || isOutdated(known, Date.now())) {
    const read = JSON.parse(read_account(account, secrets, Date.now())) as Omit<AccountInfo, "all" | "devices"> & { devices: (Omit<AccountDevice, "label"> & { label: string | null })[] };
    const all = read.devices.map((d) => ({ ...d, label: d.label ?? "" })).sort((a, b) => a.addedAt - b.addedAt);
    known = { ...read, all, devices: all.filter((d) => !d.gone) };
  }
  infos.set(of, known);
  if (infos.size > INFOS_KEPT) infos.delete(infos.keys().next().value!);
  return known;
}

/// What this device's own account says.
export function ownInfo(state: Pick<Saved, "identity">): AccountInfo {
  const { account, secrets } = keysOf(state);
  return infoOf(account, secrets);
}

/// The name the person signs in with, and the same with this server's. Only
/// this server and the account's own devices know it.
export const homeName = (state: Saved): string => state.loginName;
export const addressOf = (state: Saved): string => `${state.loginName}@${location.hostname}`;

/// What the person is called, by everyone they share a place with.
export const ownName = (state: Saved): string => nameIn(state.called);

export const ownDevice = (state: Saved): string => public_key_of(keysOf(state).deviceSeed);

export const isListed = ({ devices }: AccountInfo, device: string) => devices.some((d) => d.device === device);

export function devices(state: Saved): HomeScreen["devices"] {
  return shownDevices(ownInfo(state), ownDevice(state));
}

/// The devices that `info` lists, for somebody on the device `own` to look at.
export const shownDevices = ({ all, devices, waiting }: AccountInfo, own: string | null): HomeScreen["devices"] =>
  devices.map(({ device, label, kind, addedAt, letInBy }) => {
    const left = all.find((d) => d.device === letInBy && d.gone);
    return {
      ...{ device, label, addedAt, letInBy, current: device === own },
      ...(left ? { letInByLeft: left.label } : {}),
      ...(kind === "browser" ? { browser: true } : {}),
      ...(waiting?.by === device ? { newKeyDue: waiting.due } : {}),
    };
  });

/// The account's names a new password mustn't hold.
export const ownNames = (state: Saved): string[] => [homeName(state), ownName(state)];

/// Whether the page comes from the server, as in a browser, and not with an
/// app. A new device says it of itself.
export const IN_BROWSER = import.meta.env?.VITE_MOOSE_PACKAGED !== "1";

/// This device's name in the device list, such as "Chrome on Linux", or in an
/// app "Moose on Linux".
export function deviceLabel(): string {
  const agent = navigator.userAgent;
  const first = (names: [RegExp, string][]) => names.find(([is]) => is.test(agent))?.[1];
  const browser = !IN_BROWSER ? APP : first([
    [/Edg\//, "Edge"],
    [/Firefox\//, "Firefox"],
    [/Chrome\//, "Chrome"],
    [/Safari\//, "Safari"],
  ]);
  const system = first([
    [/Android/, "Android"],
    [/iPhone|iPad/, "iOS"],
    [/Windows/, "Windows"],
    [/Mac OS X/, "macOS"],
    [/Linux/, "Linux"],
  ]);
  return system ? `${browser ?? "Browser"} on ${system}` : (browser ?? "Browser");
}

// -- What is heard of the account ------------------------------------------------

type Offered = "known" | "older" | "newer" | "replaces" | "parted" | "ahead" | "wrong";

/// What `other` is to whoever holds `held`, and what is held after it.
export function offered(held: string, other: string): { is: Offered; account: string } {
  const said = JSON.parse(offer_account(held, other, Date.now())) as { is: Offered; account?: string };
  return { is: said.is, account: said.account ?? held };
}

/// Takes what somebody says are this account's steps, where they go on from
/// those held. A step that takes this device off erases it.
export async function heard(other: string): Promise<Offered> {
  const state = saved;
  if (!state) return "wrong";
  const { is, account } = offered(keysOf(state).account, other);
  if (is === "newer" || is === "replaces") await take(state, account);
  else if (is !== "known" && is !== "older") console.warn(`moose: steps of this account that don't go on from its own weren't taken: ${is}`);
  return is;
}

/// Keeps `account`, which goes on from what `state` holds, and hands it to
/// every connection.
async function take(state: Saved, account: string) {
  if (saved !== state) return;
  const before = ownInfo(state);
  const now = infoOf(account, keysOf(state).secrets);
  const own = ownDevice(state);
  if (!isListed(now, own)) return hub.removed(now.all.some((d) => d.device === own && d.gone?.by === own));
  state.identity = JSON.stringify({ ...keysOf(state), account });
  for (const k of conn ? [conn, ...allSpaces()] : []) k.session?.take_account(account, Date.now());
  if (conn) hub.after(conn);
  await hub.persist();
  hub.push();
  hub.accountMoved(before, ownInfo(state));
}

/// The home's answer to who an account is: its steps, that its person deleted
/// it, that the home hasn't got it, or nothing ("away"). `signsIn`: somebody
/// signs in to it there; it may have its steps from a community's log alone.
export type AtHome = { is: "here"; account: string; signsIn: boolean } | { is: "deleted" | "none" | "away" };

export async function atHome(id: string): Promise<AtHome> {
  try {
    const response = await hub.published("account", id);
    if (response.status === 410) return { is: "deleted" };
    if (response.status === 404) return { is: "none" };
    if (!response.ok) return { is: "away" };
    return { is: "here", account: b64(new Uint8Array(await response.arrayBuffer())), signsIn: response.headers.get("moose-signs-in") !== "no" };
  } catch {
    return { is: "away" };
  }
}

/// Reads this account's steps at its home and takes what is new: as the app
/// starts, as the home says that something changed, and where a server refused
/// this device. An account its person deleted is erased here.
export async function lookAtHome(): Promise<AtHome["is"]> {
  const state = saved;
  if (!state) return "away";
  const there = await atHome(ownInfo(state).id);
  if (saved !== state) return "away";
  if (there.is === "deleted") await hub.removed();
  if (there.is === "here") await heard(there.account);
  return there.is;
}

// -- Steps this device adds ---------------------------------------------------------

export const NOT_REACHED = "Can't reach your server. Check your connection and try again.";
const CHANGED = "Your account was changed on another device meanwhile. Try again.";

/// A step made on this device, and the account with it.
export interface Made {
  step: string;
  account: string;
}

const hasStep = (account: string, { head, number }: AccountInfo) => account_reaches(account, number, head);

/// Sends `body`, which carries `made`, a step on `base`, with the sign-in
/// `token`. Answers null once the home has the step, whether or not its answer
/// came; else the home's steps, which another device added to first.
export async function put(token: string, path: string, body: object, base: string, made: Made): Promise<string | null> {
  const own = infoOf(made.account);
  const response = await hub.authed(token, "POST", path, body).catch((error: unknown) => {
    if (error instanceof Problem) return error;
    throw error;
  });
  if (!(response instanceof Problem) && response.ok) return null;
  if (!(response instanceof Problem) && response.status === 409) {
    const said = (await response.json()) as { steps?: string; message?: string };
    if (!said.steps) throw new Problem(said.message ?? CHANGED);
    return hasStep(said.steps, own) ? null : said.steps;
  }
  // No answer doesn't say that nothing was done.
  const there = await atHome(own.id);
  if (there.is === "here" && hasStep(there.account, own)) return null;
  const ended = !(response instanceof Problem) && response.status === 401;
  if (ended) throw new Problem(await refusalOf(response, "Your server"), undefined, 401);
  if (there.is === "here" && infoOf(there.account).head !== infoOf(base).head) return there.account;
  throw response instanceof Problem ? response : new Problem(await refusalOf(response, "Your server"));
}

const ATTEMPTS = 4;

/// Adds the step that `make` makes on what this device holds of the account,
/// and makes it again where another device was first. `devices`: the vault key
/// sealed to the device it lets in. `done`: what comes once the home has it.
export async function addStep(make: (keys: Keys) => Made, devices: Record<string, string> = {}, done: (account: string) => Promise<unknown> = heard): Promise<void> {
  for (let attempt = 1; ; attempt++) {
    const state = saved;
    if (!state?.token) throw new Problem("Sign in again on this device first.");
    const keys = keysOf(state);
    const made = make(keys);
    const first = await put(state.token, "/v1/account/steps", { steps: made.step, devices }, keys.account, made);
    if (first === null) {
      await done(made.account);
      return;
    }
    await heard(first);
    if (saved !== state) throw new Problem("This device isn't on your account any more.");
    if (attempt === ATTEMPTS) throw new Problem(CHANGED);
  }
}

/// Takes this device off the account at its home. What it keeps stays until
/// `done`.
export const leaveAccount = (done: () => Promise<unknown>): Promise<void> =>
  addStep(({ account, deviceSeed }) => JSON.parse(sign_out_step(account, deviceSeed, Date.now())) as Made, {}, done);

// -- This device's sign-in at the home -------------------------------------------------

/// What came of signing in as a listed device: a session, or why not. "off":
/// the home doesn't list this device; "none": it hasn't got the account;
/// "refused": neither, as `says` tells.
export type Entered = { token: string; name: string } | { refused: "off" | "none" | "refused"; says: string };

export interface Signed {
  account: string;
  device_key: string;
  ceremony: string;
  signature: string;
}

/// This device's answer to a challenge of the home's.
export async function signed(id: string, deviceSeed: string): Promise<Signed> {
  const { ceremony, challenge } = await hub.api<{ ceremony: string; challenge: string }>("/v1/account/challenge", {});
  return { account: id, device_key: public_key_of(deviceSeed), ceremony, signature: sign_in(deviceSeed, location.hostname, id, challenge) };
}

/// Signs the device of `deviceSeed` in to the account `id` by its key. Throws
/// where the home gives no answer.
export async function enter(id: string, deviceSeed: string): Promise<Entered> {
  const response = await hub.unsigned("/v1/account/session", await signed(id, deviceSeed)).catch(() => null);
  if (!response || response.status === 429 || response.status >= 500) throw new Problem(NOT_REACHED);
  if (response.ok) return (await response.json()) as { token: string; name: string };
  const said = (await response.json().catch(() => null)) as { code?: string; message?: string } | null;
  const refused = response.status === 404 ? "none" : said?.code === "DEVICE_REVOKED" ? "off" : "refused";
  return { refused, says: said?.message ?? "Your server didn't let this device in." };
}

// -- What the last renewal left at the home -----------------------------------------------

export function lastRenewalIn(text: string | null): LastRenewal | null {
  try {
    const { record, wraps } = JSON.parse(text ?? "null") as LastRenewal;
    return typeof record === "string" && typeof wraps === "object" && wraps ? { record, wraps } : null;
  } catch {
    return null;
  }
}

/// Whether `last` is what the account's last renewal put there, as its steps
/// say: nobody else's record or keys are ever given back.
export function isLastRenewal(of: AccountInfo, { record, wraps }: LastRenewal): boolean {
  try {
    return of.kept === kept(record, wraps.password ?? "", wraps.recovery ?? "", wraps.waiting ?? "");
  } catch {
    return false;
  }
}
