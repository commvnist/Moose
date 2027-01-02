// What its owner is told of a server's machine: the first thing wrong with
// it, in one line, with the command that helps. The machine gives a time and
// a word; the sentences are here.

import { dayOf } from "./dates";
import { claimedName } from "./names";
import type { HostState } from "./protocol";

/// One thing to tell. `id` names it until something new is wrong; `text`
/// has commands between backticks.
export interface Trouble {
  id: string;
  text: string;
}

export const BACKUP = new Map(Object.entries({
  "disk-full": "its disk is full",
  "key-damaged": "the key that locks its backups is damaged",
  database: "its database didn't answer",
  files: "members' files weren't there",
  docker: "Docker didn't answer",
  busy: "something else was at work on it for an hour",
}));
export const COPY = new Map(Object.entries({
  unreachable: "it couldn't be reached",
  refused: "it didn't let your server in",
  "disk-full": "its disk is full",
  busy: "something else was at work on your server for an hour",
}));
/// What of a server can be ill, and what that means.
const ILL = new Map(Object.entries({
  database: "its database isn't well",
  calls: "calls don't work on it; messages do",
  server: "a part of it isn't well",
  https: "it doesn't answer at its own address",
  docker: "Docker, in which it runs, doesn't answer",
}));
/// What can be half done to one.
const CHANGES = new Map(Object.entries({
  install: "Its installation",
  update: "An update of it",
  rollback: "Its way back to an earlier version",
  settings: "A change of its settings",
  restore: "Putting back a backup",
}));
const REASONS = new Set([...BACKUP.keys(), ...COPY.keys()]);

const VERSION = /^\d{1,5}(\.\d{1,5}){0,3}$/;
/// A server as others reach it, with its port if it has one.
const DOMAIN = /^[a-z0-9-]{1,63}(\.[a-z0-9-]{1,63}){0,9}(:\d{1,5})?$/;
const SPACE = /^\d{1,20}$/;
/// The last second of the year 9999.
const LAST = 253_402_300_799;
const TIME_OF_DAY = /^([01]\d|2[0-3]):[0-5]\d$/;

/// What a server said of its machine, with only what this app can put in its
/// own words: times, versions, numbers, domains and the words above. The rest counts
/// as not there, so nothing a server makes up reads as said by the app, or
/// as a command to type.
export function heardState(said: { [K in keyof HostState]?: unknown }): HostState {
  const whole = (v: unknown, most: number) => (typeof v === "number" && Number.isInteger(v) && v > 0 && v <= most ? v : 0);
  const time = (v: unknown) => whole(v, LAST);
  const version = (v: unknown) => (typeof v === "string" && VERSION.test(v) ? v : "");
  const parts = (v: unknown) => (v ?? {}) as Record<string, unknown>;
  const failure = (v: unknown) => {
    const { at, reason } = parts(v);
    return time(at) ? { at: time(at), reason: REASONS.has(reason as string) ? (reason as string) : "other" } : null;
  };
  const lasting = (v: unknown, words: Map<string, string>) => {
    const { since, what } = parts(v);
    return time(since) && words.has(what as string) ? { since: time(since), what: what as string } : null;
  };
  const clock = (v: unknown) => (typeof v === "string" && TIME_OF_DAY.test(v) ? v : "");
  const known = (v: unknown) => (typeof v === "boolean" ? v : null);
  const failed = parts(said.updateFailed);
  const gap = parts(said.gap);
  return {
    now: time(said.now),
    written: time(said.written),
    backup: time(said.backup),
    stale: said.stale === true,
    backupFailed: failure(said.backupFailed),
    copyFailed: failure(said.copyFailed),
    runs: version(said.runs),
    newer: version(said.newer),
    updatesAtNight: said.updatesAtNight === true,
    updateFailed: time(failed.at) && version(failed.version) ? { at: time(failed.at), version: version(failed.version) } : null,
    updateStuck: time(said.updateStuck),
    undone: time(said.undone),
    goesOnAt: (Array.isArray(said.goesOnAt) ? said.goesOnAt : []).slice(0, 20).flatMap((v) => {
      const { domain, space } = parts(v);
      const right = typeof domain === "string" && DOMAIN.test(domain) && typeof space === "string" && SPACE.test(space);
      return right ? [{ domain, space }] : [];
    }),
    gap: time(gap.from) && time(gap.until) ? { from: time(gap.from), until: time(gap.until) } : null,
    diskUsed: whole(said.diskUsed, 100),
    libraryUsed: whole(said.libraryUsed, Number.MAX_SAFE_INTEGER),
    libraryMost: whole(said.libraryMost, Number.MAX_SAFE_INTEGER),
    copied: time(said.copied),
    away: said.away === true,
    nightly: known(said.nightly),
    encrypted: known(said.encrypted),
    backupAt: clock(said.backupAt),
    backupWeeks: whole(said.backupWeeks, 104),
    calls: (["ok", "down", "off"] as const).find((c) => c === said.calls) ?? "",
    held: said.held === true,
    notice: said.notice === true,
    blindSince: time(said.blindSince),
    offer: version(said.offer),
    offerDue: time(said.offerDue),
    updateDays: whole(said.updateDays, 30),
    callNights: whole(said.callNights, 99),
    hears: said.hears === true,
    backupAsked: said.backupAsked === true,
    updateAsked: said.updateAsked === true,
    askedNothing: time(said.askedNothing),
    certificateEnds: time(said.certificateEnds),
    backupEvery: whole(said.backupEvery, 24),
    backupRests: whole(said.backupRests, 9_999),
    copyEvery: whole(said.copyEvery, 168),
    updateAt: clock(said.updateAt),
    moved: said.moved === true,
    changing: lasting(said.changing, CHANGES),
    ill: lasting(said.ill, ILL),
    quietSince: time(said.quietSince),
    releaseHides: version(said.releaseHides),
    releaseMissing: version(said.releaseMissing),
  };
}

export const because = (why: Map<string, string>, reason: string) => (why.has(reason) ? `: ${why.get(reason)}` : "");

/// From how full a disk is told of, and told of again; what was put away
/// comes back only once it was below `DISK_WELL` in between.
const DISK_STEPS = [90, 95, 99];
const DISK_WELL = 85;
const DISK = "disk:";

/// Of a certificate that wasn't renewed, before and after its end.
export const certificate = (h: HostState) =>
  h.certificateEnds > h.now
    ? `Your server's certificate wasn't renewed and ends on ${dayOf(h.certificateEnds)}. After that, nobody who reaches the server directly can use it, nor anyone through a proxy that checks it.`
    : `Your server's certificate wasn't renewed and ended on ${dayOf(h.certificateEnds)}. Nobody who reaches the server directly can use it now, nor anyone through a proxy that checks it.`;

/// How it runs where that isn't as it should be: what is known of it, each as
/// one sentence or two.
export const quiet = (h: HostState) => `Since ${dayOf(h.quietSince)} nothing looks after your server's machine, so it makes no backups and installs no new versions.`;
export const changing = ({ since, what }: NonNullable<HostState["changing"]>) => `${CHANGES.get(what)} began on ${dayOf(since)} and is half done. It goes on by itself.`;
export const ill = ({ since, what }: NonNullable<HostState["ill"]>) => `Since ${dayOf(since)} your server isn't well: ${ILL.get(what)}.`;
export const hides = (version: string) => `Moose ${version}, which your server was offered, hides another release from it. Install nothing until you know why.`;
export const missing = (version: string) => `Moose ${version}, which your server runs, isn't on the public list of releases. It may have been made for your server alone.`;

/// All there is to tell, the most pressing first.
export function troubles(h: HostState): Trouble[] {
  const out: Trouble[] = [];
  const tell = (id: string | number, text: string) => out.push({ id: `${id}`, text });
  if (h.releaseHides) tell(`hides:${h.releaseHides}`, `${hides(h.releaseHides)} To see what was found, type on the server: \`sudo moose releases\``);
  if (h.releaseMissing) tell(`missing:${h.releaseMissing}`, `${missing(h.releaseMissing)} To see what was found, type on the server: \`sudo moose releases\``);
  if (h.quietSince) tell(`quiet:${h.quietSince}`, `${quiet(h)} To see why, type on the server: \`sudo moose doctor\``);
  if (h.changing) tell(`changing:${h.changing.since}`, `${changing(h.changing)} To see how the server is now, type there: \`sudo moose doctor\``);
  if (h.ill) tell(`ill:${h.ill.what}:${h.ill.since}`, `${ill(h.ill)} To see what helps, type on the server: \`sudo moose doctor\``);
  if (h.backupFailed) {
    tell(
      `backup:${h.backupFailed.reason}:${h.backup}`,
      `The last backup of your server failed${because(BACKUP, h.backupFailed.reason)}. To see what helps, type on the server: \`sudo moose doctor\``,
    );
  }
  if (h.stale) {
    const since = h.backup ? `No backup of your server was made since ${dayOf(h.backup)}.` : "Your server has made no backup yet.";
    tell(`stale:${h.backup}`, `${since} To see why, type on the server: \`sudo moose doctor\``);
  }
  const step = DISK_STEPS.findLast((s) => h.diskUsed >= s);
  if (step !== undefined) {
    tell(`${DISK}${step}`, `Your server's disk is ${h.diskUsed}% full. Once it's full, nobody can send messages. To see what helps, type on the server: \`sudo moose doctor\``);
  }
  if (h.certificateEnds) tell(`certificate:${h.certificateEnds}`, `${certificate(h)} To see why, type on the server: \`sudo moose doctor\``);
  if (h.gap) {
    tell(
      `gap:${h.gap.from}`,
      `Your server noted nothing from ${dayOf(h.gap.from)} to ${dayOf(h.gap.until)}. If it was only switched off, or made no backups at night then, type there: \`sudo moose restored no\`. If its disk was put back to an earlier state: \`sudo moose restored yes\``,
    );
  }
  if (h.undone) {
    tell(`undone:${h.undone}`, `A change to your server was cut off on ${dayOf(h.undone)}, so it was undone. To see how the server is now, type there: \`sudo moose doctor\``);
  }
  if (h.updateFailed) {
    tell(
      `update:${h.updateFailed.version}`,
      `Version ${h.updateFailed.version} didn't start on your server, so ${h.runs || "the one before"} runs on. To try again and see why, type there: \`sudo moose update\``,
    );
  } else if (h.updateStuck) {
    // One id for every night: it is tried again each time.
    tell("stuck", `The update of your server on the night of ${dayOf(h.updateStuck)} didn't work, so ${h.runs || "the version before"} runs on. To try again and see why, type there: \`sudo moose update\``);
  }
  if (h.blindSince && h.now - h.blindSince >= 3 * 86_400) {
    tell(`blind:${h.blindSince}`, `Since ${dayOf(h.blindSince)} your server can't tell which new versions are out, so it installs none. To see why, type there: \`sudo moose update\``);
  }
  if (h.copyFailed) {
    tell(
      `copy:${h.copyFailed.reason}`,
      `${h.copyEvery ? "Your server's backups don't get to your other machine" : "Your server's last backup wasn't copied to your other machine"}${because(COPY, h.copyFailed.reason)}. To see what helps, type on the server: \`sudo moose doctor\``,
    );
  }
  // One that comes by itself at night the server names only once it is late.
  // Not one that didn't start here: that was told, or put away.
  // After a rollback only `--newest` goes on to it; elsewhere it changes nothing.
  if (h.newer && h.newer !== h.updateFailed?.version) tell(`newer:${h.newer}`, `Moose ${h.newer} is out. To install it, type on your server: \`sudo moose update --newest\``);
  for (const { domain, space, name } of h.goesOnAt) {
    const plain = claimedName((name ?? "").replaceAll("`", ""));
    const what = plain ? `“${plain}”` : "A community";
    tell(
      `twice:${space}@${domain}`,
      `${what} may be going on in two places: your server took it over, and ${domain}, where it was before, is back. Agree with its owner on which one to keep.`,
    );
  }
  return out;
}

const diskStep = (id: string) => (id.startsWith(DISK) ? Number(id.slice(DISK.length)) : null);

/// Whether `t` was put away: a disk also while it is no fuller than then.
const isAway = (t: Trouble, away: string[]) => {
  const step = diskStep(t.id);
  return away.some((id) => id === t.id || (step !== null && (diskStep(id) ?? -1) >= step));
};

/// What to show of `h` where `away` was put away.
export const toTell = (h: HostState, away: string[]): Trouble | null => troubles(h).find((t) => !isAway(t, away)) ?? null;

/// `away` without what is over, so that it is told when it comes again.
export function stillAway(h: HostState, away: string[]): string[] {
  const now = troubles(h).map((t) => t.id);
  const still = away.filter((id) => now.includes(id) || (diskStep(id) !== null && h.diskUsed >= DISK_WELL));
  return still.length === away.length ? away : still;
}

/// `away` with `t` put away: a backup that failed says with it that none was
/// made for days.
export function putAway(h: HostState, away: string[], t: Trouble): string[] {
  const with_ = t.id.startsWith("backup:") ? troubles(h).filter((o) => o.id.startsWith("stale:")) : [];
  return [...away, t.id, ...with_.map((o) => o.id)];
}
