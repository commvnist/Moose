// Renewing the account: one request by which everything that lets anybody into
// it, or opens its vault, becomes new: the vault key, the account's secret, the
// password's record and its account code, and who is on the list of devices.
// Whoever had all that a device taken off had gets nothing of what comes after.
//
// It is one step of the account, which its password or recovery key approves.
// The home takes it with the new vault whole or not at all, and keeps the new
// vault key sealed for each device. So this device changes nothing of its own
// before the home has the step: whether the answer came, was lost, or the app
// ended in between, the next reading tells (`look`), as on the other devices.
//
// Each device keeps what the last one left at the home, and gives it back to a
// home that was put back to before it.

import { Problem } from "../problem";
import type { NewAccess, WayIn } from "../shared/protocol";
import type { AccountInfo, LastRenewal, OpenedVault, Piece, Vault, Wraps } from "../shared/pieces";
import { dayOf } from "../shared/dates";
import { refusalOf } from "../shared/refusal";
import type { Saved } from "../shared/store";
import { highest, listingOf, olderIn, wholeVault, type Listing } from "../shared/vault";
import {
  account_code,
  PasswordLogin,
  PasswordRegistration,
  public_key_of,
  renewal_step,
  seal_to_device,
  secrets_go_on,
  secrets_number,
  unwrap_for_recovery,
  vault_key,
  way_public,
} from "../wasm/moose_wasm.js";
import { heard, homeName, IN_BROWSER, infoOf, isLastRenewal, isListed, keysOf, lastRenewalIn, lookAtHome, NOT_REACHED, ownDevice, ownInfo, put, signed, type Made } from "./account";
import { account, refusal } from "./friends";
import { hub } from "./hub";
import { notTheKey } from "./newKey";
import { noteCode, type PasswordMade } from "./password";
import { allSpaces, conn, saved } from "./state";
import { isOpenedBy, isVaultKeyOf, keyOf, openVault, ownWrap, sealItems, vaultOf, type OwnWrap } from "./vault";

/// What a renewal asks of worker.ts.
interface Hands {
  /// Runs `job` after the vault's syncs under way, and holds the next ones.
  alone: <T>(job: () => Promise<T>) => Promise<T>;
  /// What `opened` holds beside what this device saw.
  listing: (opened: OpenedVault) => Promise<Listing>;
  /// This device's lists merged with those `held`, by their items.
  lists: (held: (item: string) => string | null) => Record<string, string>;
  /// What the person is told where `listing` lacks what neither it nor this
  /// device has; null where nothing is missing.
  lost: (listing: Listing) => string | null;
  /// What a device that has nothing of its own is told of `older` items.
  missing: (older: string[]) => string;
  /// Keeps an unsaved recovery key that stays for the password `made`, before
  /// the home has it: the one typed, or the copy that `exportKey` opens.
  keepCopy: (made: PasswordMade, typed: string | null, exportKey: string | null) => Promise<void>;
  /// The next save has the other tabs of this browser start again.
  anew: () => void;
  /// The account has new keys here.
  renewed: () => void;
}
let hands: Hands;

/// Sets up the renewals; before this, nothing is renewed.
export function startRenewals(from: Hands) {
  hands = from;
}

/// The codes of what a renewal ends with that isn't a failure: the person
/// looks at the devices again, or decides on lists the home left out.
export const DEVICES_CHANGED = "DEVICES_CHANGED";
export const LISTS_OLDER = "LISTS_OLDER";

const CHANGED_SAYS = "Your account was changed on another device meanwhile. Look at your devices again.";
const UNKNOWN_SAYS = "Your server took the change, but this device couldn't read it back yet. Look again in a moment.";
const NOT_OPENED = "Your server didn't give what opens your account. Try again in a moment.";

const waitsAlready = (due: number) =>
  `A new recovery key waits already, and counts from ${dayOf(due)}. Type your current one to make another now, or tick the device that asked for the one that waits.`;

// -- What an account has that is renewed ---------------------------------------

/// The vault item `secrets`: the account's secrets, and the vault keys it had,
/// by the number of the secret that went with each.
interface SecretsItem {
  secrets: string;
  keys: Record<string, string>;
}

export function secretsIn(text: string | null): SecretsItem | null {
  try {
    const { secrets, keys = {} } = JSON.parse(text ?? "null") as SecretsItem;
    return typeof secrets === "string" ? { secrets, keys } : null;
  } catch {
    return null;
  }
}

/// This device's own of it, over what the vault holds; null where that has
/// what this device doesn't.
export function secretsItem(held: Record<string, unknown> | null): Record<string, unknown> | null {
  const { secrets } = keysOf(saved!);
  const there = held && secretsIn(JSON.stringify(held));
  if (there && !secrets_go_on(there.secrets, secrets)) return null;
  return { ...held, secrets, keys: { ...there?.keys, ...saved!.pastKeys } };
}

/// The vault item `last-renewal`: the one there or this device's, whichever
/// the account's steps name; null for neither.
export function lastRenewalItem(held: Record<string, unknown> | null): Record<string, unknown> | null {
  const s = saved!;
  const there = held && lastRenewalIn(JSON.stringify(held));
  const own = ownInfo(s);
  if (there && isLastRenewal(own, there)) {
    if (JSON.stringify(s.lastRenewal) !== JSON.stringify(there)) {
      s.lastRenewal = there;
      void hub.persist();
    }
    return held;
  }
  return s.lastRenewal && isLastRenewal(own, s.lastRenewal) ? { ...s.lastRenewal } : held;
}

/// Whether the account is to be renewed: a device that knows its keys left it
/// by itself.
export const renewalDue = (): boolean => !!saved?.token && ownInfo(saved).owesRenewal;

// -- A renewal another device made, or this one -----------------------------------

let taking: Promise<void> | null = null;

/// Looks whether the account was renewed since this device's keys, by the
/// `vault` its home just gave, and takes the new ones.
export async function look(vault: Vault): Promise<void> {
  if (taking) await taking;
  const s = saved;
  if (!s?.vaultKey || isOpenedBy(vault.wraps, s.vaultKey)) return;
  const { deviceSeed, secrets } = keysOf(s);
  const own = ownWrap(vault.wraps, deviceSeed);
  if (own && own.number > secrets_number(secrets)) {
    taking = take(s, vault, own).finally(() => (taking = null));
    return taking;
  }
  if (keyOf(vault.wraps) !== null) void giveBack();
}

/// Takes the vault key `own`, sealed to this device, with the secrets in
/// `vault`. It counts only where the account's steps name it.
async function take(s: Saved, vault: Vault, own: OwnWrap) {
  if (!isVaultKeyOf(ownInfo(s), own.vaultKey)) await lookAtHome();
  if (saved !== s) return;
  if (!isVaultKeyOf(ownInfo(s), own.vaultKey)) {
    console.warn("moose: the vault's new key isn't the one this account's steps name, and isn't taken");
    return;
  }
  await takeKey(own.vaultKey, vault);
}

/// Takes `vaultKey`, which opens `vault` and is the account's newest, with the
/// secrets in it.
export async function takeKey(vaultKey: string, vault: Vault) {
  const s = saved;
  if (!s || s.vaultKey === vaultKey) return;
  const held = secretsIn(openVault(vaultKey, vault).items.find((i) => i.item === "secrets")?.text ?? null);
  // Left out by the home: the next reading may have it.
  if (!held) return console.warn("moose: the vault's new key came without the account's secrets");
  if (!secrets_go_on(keysOf(s).secrets, held.secrets)) console.warn("moose: the account was renewed from before this device's own keys");
  const of = await vaultKeyHash(vaultKey);
  if (saved !== s) return;
  s.identity = JSON.stringify({ ...keysOf(s), secrets: held.secrets });
  s.vaultKey = vaultKey;
  s.pastKeys = held.keys;
  noteCode(vault.wraps.password);
  // The counters go on in the new vault.
  if (s.vaultSeen) s.vaultSeen = { ...s.vaultSeen, of };
  for (const k of conn ? [conn, ...allSpaces()] : []) k.session?.set_secrets(held.secrets, Date.now());
  hands.anew();
  hub.push();
  await hub.persist();
  hands.renewed();
}

/// What says which vault key counters are of, without saying the key.
export const vaultKeyHash = async (vaultKey: string): Promise<string> => {
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`moose vault ${vaultKey}`));
  return btoa(String.fromCharCode(...new Uint8Array(hash))).replace(/\+/g, "-").replace(/\//g, "_").slice(0, 16);
};

// -- The request ------------------------------------------------------------------

/// Whose account is renewed, by which sign-in, and on what ground.
interface Sending {
  token: string;
  /// The account's steps, which the new one follows.
  account: string;
  deviceSeed: string;
  secrets: string;
  pastKeys: Record<string, string>;
  /// The vault as it is, and the key that opens it.
  vault: Vault;
  vaultKey: string;
  listing: Listing;
  /// The items that change; all others go along as they are.
  texts: Record<string, string>;
  password: string;
  approve: { approveExportKey: string } | { approveRecovery: string };
  remove: string[];
  newRecovery?: string;
  comesIn?: { label: string; browser: boolean; startedFrom: number };
  /// Runs before the home can have it.
  before?: (made: PasswordMade) => Promise<void>;
}

/// What a renewal made: the account from here on, and the key of its vault.
export interface Renewed {
  account: string;
  vaultKey: string;
}

type Sent = ({ is: "taken" } & Renewed) | { is: "conflict"; account: string };

const text = (listing: Listing, item: string) => listing.items.find((i) => i.item === item)?.text ?? null;

const DEVICE_KEY = "device-key/";

/// The pieces of the vault in `listing` under `vaultKey`, with `texts` in place
/// of what it has of them, for the account as `of` has it.
function piecesUnder(vaultKey: string, listing: Listing, texts: Record<string, string>, of: AccountInfo): Piece[] {
  const changed = { ...texts };
  const kept: Record<string, string> = {};
  const carried: Record<string, number> = {};
  for (const { item, text } of listing.items) {
    if (item === "index" || item in changed || text === null || !listing.counts.has(item)) continue;
    if (item.startsWith(DEVICE_KEY)) {
      const { device, gone } = JSON.parse(text) as { device?: string; gone?: true };
      // Nothing opens a device that left any more.
      if (!gone && !isListed(of, device ?? "")) {
        changed[item] = JSON.stringify({ v: 1, gone: true });
        continue;
      }
    }
    kept[item] = text;
    const n = listing.counts.get(item);
    if (n) carried[item] = n;
  }
  return sealItems(vaultKey, { ...kept, ...wholeVault(changed, { steps: of.number }, highest(listing), carried, listing.index ?? {}) });
}

interface RenewalMade extends Made {
  secrets: string;
  wraps: Wraps;
  devices: Record<string, string>;
}

/// Sends one renewal, and says what came of it.
async function send(p: Sending): Promise<Sent> {
  const registration = new PasswordRegistration(p.password);
  try {
    const answer = await hub.authed(p.token, "POST", "/v1/account/renew/start", { request: registration.request });
    await refusal(answer);
    const started = (await answer.json()) as { ceremony: string; response: string };
    const vaultKey = vault_key();
    const made = JSON.parse(registration.finish(started.response, vaultKey)) as PasswordMade;
    const given = {
      ...p.approve,
      remove: p.remove,
      vaultKey,
      exportKey: made.exportKey,
      upload: made.upload,
      wrapped: made.wrapped,
      newRecovery: p.newRecovery,
      comesIn: p.comesIn,
    };
    const step = JSON.parse(renewal_step(p.account, p.deviceSeed, p.secrets, JSON.stringify(given), Date.now())) as RenewalMade;
    const of = infoOf(step.account);
    const own: SecretsItem = { secrets: step.secrets, keys: { ...p.pastKeys, [secrets_number(p.secrets)]: p.vaultKey } };
    const last: LastRenewal = { record: made.upload, wraps: step.wraps };
    const pieces = piecesUnder(vaultKey, p.listing, { ...p.texts, secrets: JSON.stringify(own), "last-renewal": JSON.stringify(last) }, of);
    await p.before?.(made);
    const body = { ceremony: started.ceremony, upload: made.upload, steps: step.step, base: p.vault.version, pieces, wraps: step.wraps, devices: step.devices };
    const first = await put(p.token, "/v1/account/renew", body, p.account, step);
    return first === null ? { is: "taken", account: step.account, vaultKey } : { is: "conflict", account: first };
  } finally {
    registration.free();
  }
}

/// How often a renewal is made anew where another device only saved something
/// to the vault meanwhile.
const ATTEMPTS = 4;

/// `changed`: whether the home's steps, which came first, have devices that the
/// person wasn't shown.
async function untilTaken(once: () => Promise<Sent>, changed: (account: string) => boolean): Promise<Renewed> {
  for (let attempt = 1; ; attempt++) {
    const sent = await once();
    if (sent.is === "taken") return sent;
    if (attempt === ATTEMPTS || changed(sent.account)) throw new Problem(CHANGED_SAYS, DEVICES_CHANGED);
  }
}

/// Whether `typed` is the recovery key that the account has.
function isRecoveryOf({ ways }: AccountInfo, typed: string): boolean {
  try {
    return way_public(undefined, typed) === ways.recovery;
  } catch {
    return false;
  }
}

/// What the account's password opens, by the home's answer to it; nothing is
/// signed in by this.
export async function exportKeyOf(password: string, name: string, wraps: Wraps, vaultKey: string): Promise<string> {
  const login = new PasswordLogin(password, account_code(wraps.password!, vaultKey));
  try {
    const started = await hub.api<{ ceremony: string; response: string }>("/v1/account/password/login/start", { name, request: login.request });
    return (JSON.parse(login.finish(started.response)) as { exportKey: string }).exportKey;
  } catch (error) {
    throw error instanceof Problem ? error : new Problem("That isn't your account password.", "WRONG");
  } finally {
    login.free();
  }
}

/// Renews the account of this device: see the top of this file.
export async function renewAccount(ask: NewAccess): Promise<void> {
  await hands.alone(() => renewOnce(ask));
}

async function renewOnce({ way, next, recovery, off, seen, anyway }: NewAccess) {
  const s = saved;
  if (!s?.vaultKey || !s.token) throw new Problem("Sign in again on this device first.");
  const own = ownDevice(s);
  if (off.includes(own)) throw new Problem("This is the device you're using.");
  const password = next ?? ("password" in way ? way.password : undefined);
  if (!password) throw new Problem("Choose a new password.");
  const started = secrets_number(keysOf(s).secrets);
  const sees = (of: AccountInfo) => of.devices.every(({ device }) => device === own || seen.includes(device));
  const gone = new Problem("This device isn't on your account any more.");
  const { vaultKey, account } = await untilTaken(
    async () => {
      if ((await lookAtHome()) !== "here") throw new Problem(NOT_REACHED);
      if (saved !== s || !s.token) throw gone;
      const vault = await vaultOf(s.token);
      if (saved !== s) throw gone;
      const { deviceSeed, secrets, account } = keysOf(s);
      const of = ownInfo(s);
      // The person looked at the devices before another one renewed it, or came.
      if (secrets_number(secrets) !== started || !sees(of)) throw new Problem(CHANGED_SAYS, DEVICES_CHANGED);
      const opens = keyOf(vault.wraps) ?? openedByRecovery(vault.wraps, way);
      if (!opens) throw new Problem(NOT_OPENED);
      const listing = await hands.listing(openVault(opens, vault));
      const lost = anyway ? null : hands.lost(listing);
      if (lost) throw new Problem(lost, LISTS_OLDER);

      const typed = "recovery" in way ? way.recovery.trim() : null;
      const key = recovery?.current ?? typed;
      if (key && !isRecoveryOf(of, key)) throw new Problem(notTheKey(of, key), "WRONG");
      const waiting = recovery && !key ? of.waiting : null;
      if (waiting && !off.includes(waiting.by)) throw new Problem(waitsAlready(waiting.due));
      const exportKey = "password" in way ? await exportKeyOf(way.password, homeName(s), vault.wraps, opens) : null;
      return send({
        ...{ token: s.token!, account, deviceSeed, secrets, pastKeys: s.pastKeys ?? {}, vault, vaultKey: opens, listing, password },
        texts: hands.lists((item) => (listing.counts.has(item) ? text(listing, item) : null)),
        approve: key ? { approveRecovery: key } : { approveExportKey: exportKey! },
        remove: off.filter((device) => isListed(of, device)),
        newRecovery: recovery?.fresh,
        before: (made) => (recovery && key ? Promise.resolve() : hands.keepCopy(made, typed, exportKey)),
      });
    },
    (account) => !sees(infoOf(account)),
  );
  if (saved !== s) return;
  await heard(account);
  s.newCode = true;
  // This device's own sign-in takes the keys as it reads them.
  await vaultOf(s.token!);
  if (saved === s && s.vaultKey !== vaultKey) throw new Problem(UNKNOWN_SAYS);
}

/// The vault key in `wraps`, by the recovery key that `way` has.
function openedByRecovery(wraps: Wraps, way: WayIn): string | null {
  if (!("recovery" in way) || !wraps.recovery) return null;
  try {
    return unwrap_for_recovery(wraps.recovery, way.recovery.trim());
  } catch {
    return null;
  }
}

// -- A device that comes in with a renewal --------------------------------------------

/// What a device that signs in by a way knows of the account.
export interface Ground {
  account: string;
  secrets: string;
  pastKeys: Record<string, string>;
  vault: Vault;
  vaultKey: string;
  opened: OpenedVault;
}

/// What `open` opens of the account that the ticket `token` is for, whose steps
/// are `account`.
export async function groundOf(token: string, account: string, open: (wraps: Wraps) => string): Promise<Ground> {
  const vault = await vaultOf(token);
  let vaultKey: string;
  try {
    vaultKey = open(vault.wraps);
  } catch {
    throw new Problem(NOT_OPENED);
  }
  if (!isVaultKeyOf(infoOf(account), vaultKey)) throw new Problem(NOT_OPENED);
  const opened = openVault(vaultKey, vault);
  const secrets = secretsIn(opened.items.find((i) => i.item === "secrets")?.text ?? null);
  if (!secrets) throw new Problem(NOT_OPENED);
  return { account, secrets: secrets.secrets, pastKeys: secrets.keys, vault, vaultKey, opened };
}

/// Puts a new device on the account with a renewal, in one step, by which the
/// devices `remove` leave it. `read` reads the account as it is now.
export async function renewArriving(p: {
  token: string;
  read: () => Promise<Ground>;
  deviceSeed: string;
  label: string;
  approve: Sending["approve"];
  password: string;
  /// Of the devices the person was shown, or null where they weren't asked.
  remove: string[];
  seen: string[] | null;
  anyway?: boolean;
}): Promise<Renewed> {
  const own = public_key_of(p.deviceSeed);
  const sees = (of: AccountInfo) => !p.seen || of.devices.every(({ device }) => device === own || p.seen!.includes(device));
  return untilTaken(
    async () => {
      const ground = await p.read();
      const { account, secrets, pastKeys, vault, vaultKey } = ground;
      const of = infoOf(account);
      if (!sees(of)) throw new Problem(CHANGED_SAYS, DEVICES_CHANGED);
      const listing = listingOf(ground.opened, { of: "", n: 0, items: {} }, { device: own, steps: of.number, devices: of.devices.map((d) => d.device) });
      const older = olderIn(listing);
      if (older.length > 0 && !p.anyway) throw new Problem(hands.missing(older), LISTS_OLDER);
      return send({
        ...{ token: p.token, account, deviceSeed: p.deviceSeed, secrets, pastKeys, vault, vaultKey, listing, texts: {}, password: p.password, approve: p.approve },
        remove: p.remove.filter((device) => isListed(of, device)),
        ...(isListed(of, own) ? {} : { comesIn: { label: p.label, browser: IN_BROWSER, startedFrom: listing.index?.n ?? 0 } }),
      });
    },
    (account) => !sees(infoOf(account)),
  );
}

// -- A home that was put back to a backup ----------------------------------------------

/// The vault as this device has it, under the account's key: for a home whose
/// own, `vault`, is from before the last renewal, or that has none.
async function wholeAgain(s: Saved, last: LastRenewal, vault: Vault | null, opens: string | null) {
  const { secrets, deviceSeed } = keysOf(s);
  const of = ownInfo(s);
  const listing = await hands.listing(vault && opens ? openVault(opens, vault) : { items: [], unopened: [] });
  const own: SecretsItem = { secrets, keys: s.pastKeys ?? {} };
  const texts = {
    ...hands.lists((item) => (listing.counts.has(item) ? text(listing, item) : null)),
    secrets: JSON.stringify(own),
    "last-renewal": JSON.stringify(last),
  };
  const number = secrets_number(secrets);
  return {
    pieces: piecesUnder(s.vaultKey!, listing, texts, of),
    devices: Object.fromEntries(of.devices.map(({ device }) => [device, seal_to_device(s.vaultKey!, number, deviceSeed, device)])),
  };
}

const lastRenewalOf = (s: Saved): LastRenewal | null => (s.lastRenewal && isLastRenewal(ownInfo(s), s.lastRenewal) ? s.lastRenewal : null);

let givingBack: Promise<void> | null = null;

/// Gives the home what the account's last renewal left there, which it hasn't
/// any more. It takes that only once it has the renewal's step, which the
/// engine gives back as it connects: until then the next reading tries again.
function giveBack(): Promise<void> {
  givingBack ??= hands
    .alone(async () => {
      const s = saved;
      if (!s?.vaultKey || !s.token) return;
      const last = lastRenewalOf(s);
      const response = await account("GET", "/v1/account/vault");
      if (!last || !response.ok) return;
      const vault = (await response.json()) as Vault;
      const opens = keyOf(vault.wraps);
      if (saved !== s || !opens || opens === s.vaultKey) return;
      const { pieces, devices } = await wholeAgain(s, last, vault, opens);
      const put = await account("PUT", "/v1/account/kept", { record: last.record, base: vault.version, pieces, wraps: last.wraps, devices });
      if (!put.ok) console.warn(`moose: the home didn't take back the account's last renewal yet: ${put.status}`);
    })
    .catch((error: unknown) => console.warn("moose: the account's last renewal wasn't given back:", error))
    .finally(() => (givingBack = null));
  return givingBack;
}

/// Makes this device's account again at its home, which doesn't have it any
/// more: the same steps, password, vault and lists. Answers the sign-in there.
export async function makeAgain(admission: object): Promise<{ token: string; name: string }> {
  const s = saved;
  const last = s?.vaultKey ? lastRenewalOf(s) : null;
  if (!s || !last) throw new Problem("This device doesn't have all that it takes. Open Moose on another of your devices: it may.");
  const { account, deviceSeed } = keysOf(s);
  const { pieces, devices } = await wholeAgain(s, last, null, null);
  const response = await hub.unsigned("/v1/account/again", {
    name: homeName(s),
    record: last.record,
    made: { steps: account, vault: pieces, wraps: last.wraps, ...(Object.keys(devices).length > 1 ? { devices } : {}) },
    ...admission,
    ...(await signed(ownInfo(s).id, deviceSeed)),
  });
  if (!response.ok) throw new Problem(await refusalOf(response, "Your server"), undefined, response.status);
  return (await response.json()) as { token: string; name: string };
}
