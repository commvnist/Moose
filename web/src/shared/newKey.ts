// A new recovery key that the account's password alone brought. The account's
// steps say from when it counts, seven days after it came. Each device also
// counts seven days of its own, from when it first saw the key: a server may
// have held the step back until the key was due.

import { claimedName } from "./names";
import type { AccountInfo } from "./pieces";

const DAY_MS = 24 * 60 * 60 * 1000;
const OWN_WAIT_MS = 7 * DAY_MS;

/// What this device keeps of it.
export interface NewKeySeen {
  /// The key's public half.
  of: string;
  /// When this device first saw it (Unix ms).
  at: number;
  /// The person saved it on this device.
  held?: true;
}

/// What the screen says of it.
export interface NewKey {
  /// From when it counts (Unix seconds), and whether that has come.
  due: number;
  counts: boolean;
  /// The device that brought it, what that calls itself, and whether it is
  /// this one.
  by: string;
  device: string | null;
  here: boolean;
}

/// Whether what `info` says of the ways was read for another time than `now`:
/// the day of a recovery key that waited came since.
export const isOutdated = ({ byPassword, waiting }: AccountInfo, now: number): boolean => !!byPassword && (waiting !== null) !== now < byPassword.due * 1000;

/// What this device keeps from `now` on, of what it `kept`. `came`: the key came
/// with steps this device just took. One that counted before this device knew
/// the account is none of its business.
export function seenAfter(kept: NewKeySeen | undefined, { byPassword, waiting }: AccountInfo, came: boolean, now: number): NewKeySeen | undefined {
  if (!byPassword) return undefined;
  if (kept?.of === byPassword.key) return kept;
  return waiting || came ? { of: byPassword.key, at: now } : undefined;
}

const ownEnd = (info: AccountInfo, kept: NewKeySeen | undefined) => (kept && kept.of === info.byPassword?.key ? kept.at + OWN_WAIT_MS : 0);

/// What the device `own` tells of it; null where there is nothing to tell. The
/// device that brought it has nothing to ask once it counts.
export function newKeyOf(info: AccountInfo, kept: NewKeySeen | undefined, own: string, now: number): NewKey | null {
  const { byPassword, waiting, all } = info;
  if (!byPassword) return null;
  const { by, due } = byPassword;
  const here = by === own;
  if (!waiting && (here || now >= ownEnd(info, kept))) return null;
  const label = all.find((d) => d.device === by)?.label ?? "";
  return { due, counts: !waiting, by, device: claimedName(label) || null, here };
}

/// How long until what this device tells changes by itself (ms), at most a day;
/// null where it doesn't.
export function nextLook(info: AccountInfo, kept: NewKeySeen | undefined, now: number): number | null {
  const at = info.waiting ? info.waiting.due * 1000 : ownEnd(info, kept);
  return at > now ? Math.min(at - now, DAY_MS) : null;
}
