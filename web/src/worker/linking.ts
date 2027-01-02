// Letting a new device into the account from one that is signed in. The two
// speak over a relay of their home's, which reads nothing that counts
// (crates/identity/src/link.rs): a 6-digit code, shown on one and typed on the
// other, tells that nobody is in between.
//
// What goes through it: the signed-in device's one-time key; the new device's,
// sealed to that; then, once the code was typed, whose account it is and how
// far its steps go. The new device shows that, and where its person says yes
// it answers with its own key and its consent to join that account, over a
// relay made for the answer. No key that opens anything and no sign-in goes
// through either: the signed-in device adds the new one by a step at their
// home, and the new one then signs in by its own key.

import { Problem } from "../problem";
import type { Wraps } from "../shared/pieces";
import { splitDoor } from "../shared/links";
import { noAnswer } from "../shared/refusal";
import type { VaultSeen } from "../shared/vault";
import { fetch, way } from "../shared/ways";
import {
  account_reaches,
  consent,
  let_in_step,
  link_code,
  link_key,
  link_open_as_new_device,
  link_open_as_signed_in,
  link_seal_to_new_device,
  link_seal_to_signed_in,
  link_shown,
  qr_svg,
  seal_to_device,
  secrets_number,
} from "../wasm/moose_wasm.js";
import { addStep, atHome, deviceLabel, heard, homeName, infoOf, isListed, lookAtHome, NOT_REACHED, ownInfo, keysOf, type Made } from "./account";
import { limitOf } from "./friends";
import { hub } from "./hub";
import { dropPending, enterHere, keepPending, pendingDevice, pendingFor, pendingHere, signInNew, type Offer } from "./signIn";
import { saved } from "./state";
import { isVaultKeyOf, ownWrap } from "./vault";

/// What linking asks of worker.ts.
interface Hands {
  /// What this device saw of the vault.
  seen: () => Promise<VaultSeen>;
  /// This device, which kept its account, is signed in to it again.
  again: (token: string) => Promise<void>;
}
let hands: Hands;

export function startLinking(from: Hands) {
  hands = from;
}

interface Relay {
  id: string;
  ended: boolean;
}

/// A link under way on this device: as the new device (`new`), with its
/// one-time key, or as the signed-in device (`signedIn`), with what the new
/// device's link shows of its key, this device's own one-time key, and `peer`,
/// the key the new device sent since.
type Linking = Relay &
  ({ role: "new"; secret: string; public: string; signedIn: string | null } | { role: "signedIn"; shown: string; peer: string | null; secret: string; public: string; tries: number });
let linking: Linking | null = null;

/// The account a signed-in device offered to this one, which kept its own and
/// is signed out of it, until the person confirms it.
let offeredAgain: Offer | null = null;

/// Wrong codes allowed before a link ends. Whoever swapped keys has a 1 in
/// 1,000,000 chance that the one shown is right.
const LINK_TRIES = 3;
const LINK_GONE = "This link has expired or was used. Start again on the new device. If it doesn't work, update Moose on the other device first.";
const ENDED = "LINK_ENDED";

function stillOn(link: Relay) {
  if (link.ended) throw new Problem("Linking was cancelled.");
}

export function linkCancel() {
  if (linking) linking.ended = true;
  linking = null;
}

/// Stores relay message `slot`.
async function relayPut(link: Relay, slot: number, data: string) {
  stillOn(link);
  let response: Response;
  try {
    response = await fetch(`/v1/link/${link.id}/${slot}`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ data }),
      ...limitOf("/v1/link"),
    });
  } catch {
    throw new Problem(NOT_REACHED);
  }
  if (response.status === 404 || response.status === 409) throw new Problem(LINK_GONE, ENDED);
  if (!response.ok) throw new Problem(noAnswer("Your server", response.status, "Start again on the new device."));
}

/// How long the relay is given to answer: it says after 30 seconds that
/// nothing came.
const RELAY_TIMEOUT_MS = 45_000;

/// Waits for relay message `slot`, asking again each time the relay's
/// 30-second wait ends with nothing.
async function relayGet(link: Relay, slot: number): Promise<string> {
  for (;;) {
    stillOn(link);
    let response: Response;
    let body: string;
    const asked = Date.now();
    try {
      response = await fetch(`/v1/link/${link.id}/${slot}`, { cache: "no-store", signal: AbortSignal.timeout(RELAY_TIMEOUT_MS) });
      body = await response.text();
    } catch {
      throw new Problem(NOT_REACHED);
    }
    stillOn(link);
    if (response.status === 204) {
      // One that doesn't wait isn't asked without a pause.
      await new Promise((resolve) => setTimeout(resolve, asked + 1000 - Date.now()));
      continue;
    }
    if (response.status === 404) throw new Problem(LINK_GONE, ENDED);
    if (!response.ok) throw new Problem(noAnswer("Your server", response.status, "Start again on the new device."));
    return (JSON.parse(body) as { data: string }).data;
  }
}

/// The link a new device shows: `https://{home}/link#{id}.{shown}`.
function parseLink(text: string): { host: string; id: string; shown: string } | null {
  try {
    const url = new URL(splitDoor(text.trim()).url);
    const [id, shown, extra] = url.hash.slice(1).split(".");
    if (url.pathname !== "/link" || !id || !shown || extra !== undefined) return null;
    if (!/^[A-Za-z0-9_-]{22}$/.test(id) || !/^[A-Za-z0-9_-]{43}$/.test(shown)) return null;
    return { host: url.host, id, shown };
  } catch {
    return null;
  }
}

const newRelay = () => hub.api<{ id: string }>("/v1/link", {});

// -- As the new device --------------------------------------------------------------------

/// Makes a relay and a one-time key, and returns the link to open on a
/// signed-in device, with its QR code.
export async function linkStart(): Promise<{ link: string; qr: string }> {
  linkCancel();
  const { id } = await newRelay();
  const key = JSON.parse(link_key()) as { secret: string; public: string };
  linking = { role: "new", id, secret: key.secret, public: key.public, signedIn: null, ended: false };
  const link = way.linkFor(`${location.protocol}//${location.host}/link#${id}.${link_shown(key.public)}`);
  return { link, qr: qr_svg(link) };
}

/// Waits for the signed-in device's key, sends this device's sealed to it, and
/// returns the code to type there. Not before: until then the link alone tells
/// of this one's key.
export async function linkCode(): Promise<{ code: string }> {
  const link = linking;
  // Under one key only one code is ever shown.
  if (link?.role !== "new" || link.signedIn) throw new Problem("Start linking again.");
  const signedIn = await relayGet(link, 1);
  if (link.signedIn || !/^[A-Za-z0-9_-]{43}$/.test(signedIn)) throw new Problem(LINK_GONE);
  link.signedIn = signedIn;
  await relayPut(link, 2, link_seal_to_signed_in(signedIn, link.public, "{}"));
  return { code: link_code(link.public, signedIn) };
}

const addressIn = ({ name }: Offer) => ({ address: `${name}@${location.host}` });

const SHORT = "Your server gave your account as it was some time ago, without what your other device knows of it. Nothing was signed in here. Try again in a moment.";

/// The steps that the home has of the account in `offer`, which have to go as
/// far as the other device said.
async function stepsIn(offer: Pick<Offer, "account" | "number" | "head">): Promise<string> {
  const there = await atHome(offer.account);
  if (there.is !== "here") throw new Problem(NOT_REACHED);
  const of = infoOf(there.account);
  if (of.id !== offer.account || of.ahead || !account_reaches(there.account, offer.number, offer.head)) throw new Problem(SHORT);
  return there.account;
}

/// Waits for the account the signed-in device offers once the code matched,
/// and keeps it for the person to confirm: anyone who saw this device's link
/// could answer it with an account of theirs.
export async function linkFinish(): Promise<{ address: string }> {
  const link = linking;
  if (link?.role !== "new" || !link.signedIn) throw new Problem("Start linking again.");
  const sealed = await relayGet(link, 3);
  let said: Omit<Offer, "name" | "signedIn" | "public">;
  try {
    said = JSON.parse(link_open_as_new_device(link.secret, sealed)) as typeof said;
  } catch {
    throw new Problem(LINK_GONE);
  }
  linking = null;
  // The name shown is the account's own.
  const { loginName } = infoOf(await stepsIn(said));
  const offer: Offer = { ...said, name: loginName, signedIn: link.signedIn, public: link.public };
  if (saved) {
    if (ownInfo(saved).id !== offer.account) throw new Problem("That's another account than the one on this device.");
    offeredAgain = offer;
  } else {
    const device = await pendingFor(offer.account);
    device.offered = offer;
    await keepPending();
  }
  return addressIn(offer);
}

/// The account offered that is still to be signed in to, as after a sign-in
/// whose answer was lost.
export async function linkKept(): Promise<{ address: string } | null> {
  const offer = saved ? offeredAgain : (await pendingHere())?.offered;
  return offer ? addressIn(offer) : null;
}

/// Refuses it.
export async function linkDecline() {
  offeredAgain = null;
  if (!saved && (await pendingHere())?.offered) await dropPending();
}

/// Joins the account offered, once the person confirmed it, and signs in. A
/// failure keeps it, so trying again finishes. `address`: the account they
/// confirmed. An older link may have been answered since, by whoever saw it.
export async function linkUse(address: string, inviteCode?: string) {
  if (saved) return linkAgain(address);
  const device = await pendingDevice();
  const offer = device.offered;
  if (!offer || addressIn(offer).address !== address) throw new Problem("Start linking again.", offer ? ENDED : undefined);
  let account = await stepsIn(offer);
  if (!isListed(infoOf(account), device.deviceKey)) {
    await letMeIn(offer, { device: device.deviceKey, consent: consent(device.deviceSeed, offer.account), label: deviceLabel(), browser: true }).catch(async (error: unknown) => {
      if (error instanceof Problem && error.code === ENDED) await dropPending();
      throw error;
    });
    account = await stepsIn(offer);
  }
  if (!isListed(infoOf(account), device.deviceKey)) throw new Problem("Your other device didn't let this one in. Show a new link and try again.", ENDED);
  const key = (wraps: Wraps, of: ReturnType<typeof infoOf>) => {
    const own = ownWrap(wraps, device.deviceSeed);
    if (!own || !isVaultKeyOf(of, own.vaultKey)) throw new Problem("Your server didn't give what opens your account. Try again in a moment.");
    return own.vaultKey;
  };
  await signInNew(device, { account, vaultKey: key }, { inviteCode, seen: offer.seen });
}

interface Asking {
  device: string;
  consent: string;
  label: string;
  browser: boolean;
}

/// Gives the signed-in device this one's key and its consent, and waits until
/// that says it let this one in.
async function letMeIn(offer: Offer, asks: Asking) {
  const relay: Relay = { id: offer.answer, ended: false };
  const gone = (error: unknown) => {
    throw error instanceof Problem && error.code === ENDED ? new Problem("Your other device didn't answer. Show a new link and link this device again.", ENDED) : error;
  };
  await relayPut(relay, 1, link_seal_to_signed_in(offer.signedIn, offer.public, JSON.stringify(asks))).catch(gone);
  // Whether it did shows in the account's steps alone.
  await relayGet(relay, 2).catch(gone);
}

/// As a device that kept its account and is signed out of it: signs in to it
/// again, keeping everything it has.
async function linkAgain(address: string) {
  const offer = offeredAgain;
  if (!saved || !offer || addressIn(offer).address !== address) throw new Problem("Start linking again.");
  await heard(await stepsIn(offer));
  if (!saved) return;
  const entered = await enterHere();
  if (!saved) return;
  offeredAgain = null;
  if ("refused" in entered) throw new Problem(entered.says, ENDED);
  await hands.again(entered.token);
}

// -- As the signed-in device ---------------------------------------------------------------

/// Takes the new device's link and sends this device's one-time key; answers
/// the address the new device will sign in as.
export async function linkAccept(text: string): Promise<{ address: string }> {
  if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device to link another.");
  const parsed = parseLink(text);
  if (!parsed) throw new Problem(`That isn't a link from "Use a signed-in device". They look like ${location.protocol}//${location.host}/link#…`);
  if (parsed.host !== location.host) {
    throw new Problem(
      `That link signs in at ${parsed.host}, but your account is at ${location.host}. On the new device, open Moose at ${location.host} and choose "Use a signed-in device" there.`,
    );
  }
  linkCancel();
  const key = JSON.parse(link_key()) as { secret: string; public: string };
  const link: Linking = { role: "signedIn", id: parsed.id, shown: parsed.shown, peer: null, secret: key.secret, public: key.public, tries: 0, ended: false };
  linking = link;
  await relayPut(link, 1, key.public);
  return { address: `${homeName(saved)}@${location.host}` };
}

/// The one-time key of the device that shows the link. Refuses `code` unless it
/// is the one that device shows.
async function peerOf(link: Extract<Linking, { role: "signedIn" }>, code: string): Promise<string> {
  if (!link.peer) {
    const sealed = await relayGet(link, 2);
    try {
      link.peer = (JSON.parse(link_open_as_signed_in(link.secret, link.shown, sealed)) as { key: string }).key;
    } catch {
      linkCancel();
      throw new Problem(LINK_GONE, ENDED);
    }
  }
  if (code.replace(/\s/g, "") === link_code(link.peer, link.public)) return link.peer;
  link.tries += 1;
  if (link.tries >= LINK_TRIES) {
    linkCancel();
    throw new Problem("That code doesn't match either. Nothing was sent; start again on the new device.", ENDED);
  }
  throw new Problem("That code doesn't match the one on your other device. Check it and type it again.");
}

/// Checks the code typed from the new device's screen and, when it matches,
/// tells the new device whose account it may join. Its answer is waited for
/// while the app is open.
export async function linkConfirm(code: string) {
  const link = linking;
  if (link?.role !== "signedIn") throw new Problem("Open the new device's link again.");
  const here = () => {
    if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device to link another.");
    return saved;
  };
  here();
  const peer = await peerOf(link, code);
  await lookAtHome();
  const seen = await hands.seen();
  const { id } = await newRelay();
  const { id: account, number, head } = ownInfo(here());
  await relayPut(link, 3, link_seal_to_new_device(peer, JSON.stringify({ account, number, head, seen: { ...seen, of: "" }, answer: id })));
  linking = null;
  void letIn({ id, ended: false }, link, seen.n).catch((error: unknown) => console.warn("moose: a new device wasn't let in:", error));
}

/// That the new device's answer was looked at.
const DONE = "AQ";

/// Waits for the new device's consent, and puts it on the account.
async function letIn(answer: Relay, { secret, shown }: Extract<Linking, { role: "signedIn" }>, startedFrom: number) {
  const { key: _, text } = JSON.parse(link_open_as_signed_in(secret, shown, await relayGet(answer, 1))) as { key: string; text: string };
  const asks = JSON.parse(text) as Asking;
  try {
    await admit({ device: asks.device, consent: asks.consent, label: asks.label, browser: asks.browser, startedFrom });
  } finally {
    await relayPut(answer, 2, DONE);
  }
}

async function admit(asks: Asking & { startedFrom: number }) {
  const state = saved;
  if (!state?.vaultKey || isListed(ownInfo(state), asks.device)) return;
  const sealed = seal_to_device(state.vaultKey, secrets_number(keysOf(state).secrets), keysOf(state).deviceSeed, asks.device);
  await addStep(({ account, deviceSeed, secrets }) => JSON.parse(let_in_step(account, deviceSeed, secrets, JSON.stringify(asks), Date.now())) as Made, { [asks.device]: sealed });
}
