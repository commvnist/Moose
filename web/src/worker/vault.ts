// The account's vault at its home: read, opened, and changed. What its items
// say, and how devices keep them the same, is in shared/vault.ts.

import { Problem } from "../problem";
import { changedVault, readPieces, replaceItem, type GivenVault, type OpenedVault, type Piece, type PieceHome, type Vault, type VaultItem, type Wraps } from "../shared/pieces";
import { refusalOf } from "../shared/refusal";
import { vaultAt } from "../shared/rehost";
import { counterOf } from "../shared/vault";
import { account_code, open_as_device, vault_cut, vault_id, vault_join } from "../wasm/moose_wasm.js";
import { keysOf, ownInfo } from "./account";
import { account } from "./friends";
import { hub } from "./hub";
import { here, saved } from "./state";

export const VAULT = "/v1/account/vault";

/// The items in `vault`, which `vaultKey` opens, with the account's server
/// named as it is called now.
export const openVault = (vaultKey: string, vault: Vault): OpenedVault => vaultAt(JSON.parse(vault_join(vaultKey, JSON.stringify(vault.pieces))) as OpenedVault, here());

/// The texts of vault items, sealed in pieces.
export function sealItems(vaultKey: string, texts: Record<string, string>): Piece[] {
  const items = Object.entries(texts).map(([item, text]) => ({ item, n: counterOf(text), text }));
  return (JSON.parse(vault_cut(vaultKey, JSON.stringify(items))) as Piece[][]).flat();
}

/// Whether `vaultKey` is the one that `wraps` seal.
export function isOpenedBy({ password }: Wraps, vaultKey: string): boolean {
  // The account code is sealed with the vault key.
  try {
    return !password || !!account_code(password, vaultKey);
  } catch {
    return false;
  }
}

/// The vault key as it was sealed to this device, with the number of the
/// account's secret that goes with it.
export interface OwnWrap {
  vaultKey: string;
  number: number;
}

/// What `wraps` hold for the device of `deviceSeed`; null for nothing that
/// opens the vault they are of.
export function ownWrap(wraps: Wraps, deviceSeed: string): OwnWrap | null {
  if (!wraps.device) return null;
  try {
    const opened = JSON.parse(open_as_device(deviceSeed, wraps.device) ?? "null") as OwnWrap | null;
    return opened && isOpenedBy(wraps, opened.vaultKey) ? opened : null;
  } catch {
    return null;
  }
}

/// Whether `vaultKey` is the one that the account's last renewal made, as its
/// steps say.
export const isVaultKeyOf = ({ vaultId }: { vaultId: string | null }, vaultKey: string): boolean => vault_id(vaultKey) === vaultId;

/// The vault key that `wraps` seal, where this device has it: its own, the
/// account's newest as it was sealed to this device, or one from before a
/// renewal, as a home put back to a backup may have.
export function keyOf(wraps: Wraps): string | null {
  if (!saved?.vaultKey) return null;
  const sealed = ownWrap(wraps, keysOf(saved).deviceSeed);
  const newest = sealed && isVaultKeyOf(ownInfo(saved), sealed.vaultKey);
  const known = [saved.vaultKey, ...(newest ? [sealed.vaultKey] : []), ...Object.values(saved.pastKeys ?? {})];
  return known.find((key) => isOpenedBy(wraps, key)) ?? null;
}

/// The vault as this device last read or changed it, and the key it is of:
/// what it has needn't come again.
let held: { of: string; vault: Vault } | null = null;

/// Reads this account's vault by `get`; null where the home gives none.
async function readOwn(get: (path: string) => Promise<Response>, refused: (answer: Response) => Promise<null>): Promise<Vault | null> {
  const of = saved?.vaultKey;
  if (!of) return null;
  const ask = async (after: number) => {
    const answer = await get(after ? `${VAULT}?after=${after}` : VAULT);
    return answer.ok ? ((await answer.json()) as GivenVault) : refused(answer);
  };
  const vault = await readPieces(ask, held?.of === of ? held.vault : null);
  if (!vault) return null;
  // A renewal made on another device gives this one a new key.
  await hub.look(vault);
  if (saved?.vaultKey) held = { of: saved.vaultKey, vault };
  return vault;
}

/// Whether this device's key opens the vault as it was last read.
export const isVaultOwn = () => !!saved?.vaultKey && held?.of === saved.vaultKey && isOpenedBy(held.vault.wraps, saved.vaultKey);

/// Reads this account's vault with its own sign-in; null where the home
/// doesn't give it.
export const ownVault = () => readOwn((path) => account("GET", path), async () => null);

/// Reads the vault of the account that `token`, a sign-in's or one a way in
/// gave, is for. `refused`:
/// what an answer without one comes to; by default it is thrown.
export async function vaultOf(token: string): Promise<Vault>;
export async function vaultOf(token: string, refused: (answer: Response) => Promise<null>): Promise<Vault | null>;
export async function vaultOf(token: string, refused = refuse): Promise<Vault | null> {
  const get = (path: string) => hub.authed(token, "GET", path);
  if (saved?.vaultKey && token === saved.token) return readOwn(get, refused);
  const answer = await get(VAULT);
  return answer.ok ? ((await answer.json()) as Vault) : refused(answer);
}

async function refuse(answer: Response): Promise<null> {
  throw new Problem(await refusalOf(answer, "Your server", "Try signing in again in a moment."));
}

const home: PieceHome = {
  vault: async () => (held && held.of === saved?.vaultKey ? held.vault : ownVault()),
  read: ownVault,
  open: (vault) => openVault(saved!.vaultKey!, vault),
  key: () => saved!.vaultKey!,
  seal: (item, text) => sealItems(saved!.vaultKey!, { [item]: text }),
  async change(change) {
    const of = saved?.vaultKey;
    const answer = await account("POST", VAULT, change);
    if (answer.status === 409) return null;
    if (!answer.ok) throw new Error(`saving to the vault answered ${answer.status}`);
    const { version } = (await answer.json()) as { version: number };
    const vault = held && held.of === of && changedVault(held.vault, change, version);
    held = vault && of ? { of, vault } : null;
    return version;
  },
};

/// Saves `text` as `item` of this account's vault (`replaceItem`).
export const saveItem = (item: string, text: string, over: string[], clear?: string[]): Promise<VaultItem | null> => replaceItem(home, item, text, over, clear);
