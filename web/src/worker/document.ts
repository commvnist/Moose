// What this identity's document says, and the keys that sign it. Reading a
// document is all that is done here; taking a new one in is worker.ts's.

import { legible } from "../legible";
import { domainOf, hostNaming, serverName } from "../shared/links";
import type { HomeScreen } from "../shared/protocol";
import { present } from "../shared/standing";
import type { Saved } from "../shared/store";
import { document_info, public_key_of } from "../wasm/moose_wasm.js";
import { saved } from "./state";

export interface Keys {
  identitySeed: string;
  /// The account's secrets, which change with each renewal (renewal.ts).
  secrets: string;
  deviceSeed: string;
  document: string;
  certificate: string;
}

export function devices(state: Saved): HomeScreen["devices"] {
  const keys = keysOf(state);
  const mine = public_key_of(keys.deviceSeed);
  return info(keys.document)
    .devices.map((d) => ({ ...d, current: d.device === mine }))
    .sort((a, b) => a.issuedAt - b.issuedAt);
}

export function keysOf(state: Saved): Keys {
  return JSON.parse(state.identity) as Keys;
}

/// The address of this account, as its document says: asked for each member
/// shown, each time something is.
let ownAddress = { by: "", address: "" };

export function addressOf(state: Saved): string {
  if (ownAddress.by !== state.identity) ownAddress = { by: state.identity, address: info(keysOf(state).document).address };
  return ownAddress.address;
}

/// Shared by all who ask (`info`), so nobody changes it.
export interface DocumentInfo {
  readonly identity: string;
  readonly version: number;
  readonly address: string;
  readonly displayName: string;
  readonly devices: readonly Readonly<{ device: string; label: string; issuedAt: number }>[];
  readonly revoked: readonly string[];
  /// The recovery key it pins: its public signing key.
  readonly recovery: string;
}

/// What the documents asked for last say, by their text, the last used at
/// the end. Reading one checks all its signatures, and each push asks for
/// this account's own once for every member shown.
const infos = new Map<string, DocumentInfo>();

const INFOS_KEPT = 32;

export function info(document: string): DocumentInfo {
  // The names of this account's own devices are only for those that have
  // its secrets.
  const secrets = saved ? keysOf(saved).secrets : undefined;
  const of = `${secrets ?? ""} ${document}`;
  let known = infos.get(of);
  if (known) infos.delete(of);
  else {
    const read = JSON.parse(document_info(document, secrets)) as DocumentInfo;
    known = { ...read, displayName: legible(read.displayName) };
  }
  infos.set(of, known);
  if (infos.size > INFOS_KEPT) infos.delete(infos.keys().next().value!);
  return known;
}

/// The account's name at this device's home, from its document until the
/// account moves away.
export function homeName(state: Saved): string {
  if (state.nameHere) return state.nameHere;
  const address = info(keysOf(state).document).address;
  return address.slice(0, address.lastIndexOf("@"));
}

/// Where this account moved, when its newest document names another
/// server than this device's home, with the host this device reaches that
/// server at.
export function movedTo(): { address: string; host: string } | null {
  if (!saved) return null;
  const address = info(keysOf(saved).document).address;
  const domain = domainOf(address);
  if (!domain || domain === serverName(saved.home)) return null;
  const host = hostNaming(present(saved.list).map((e) => e.server), domain) ?? domain;
  return { address, host };
}
