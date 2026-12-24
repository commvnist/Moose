// What its owner is told of a server's machine: the first thing wrong with
// it, in one line, with the command that helps. The machine gives a time and
// a word; the sentences are here.

import { dayOf } from "./dates";
import type { HostState } from "./protocol";

/// One thing to tell. `id` names it until something new is wrong; `text`
/// has commands between backticks.
export interface Trouble {
  id: string;
  text: string;
}

const BACKUP = new Map(Object.entries({
  "disk-full": "its disk is full",
  "key-damaged": "the key that locks its backups is damaged",
  database: "its database didn't answer",
  files: "members' files weren't there",
  docker: "Docker didn't answer",
  busy: "something else was at work on it for an hour",
}));
const COPY = new Map(Object.entries({
  unreachable: "it couldn't be reached",
  refused: "it didn't let your server in",
  "disk-full": "its disk is full",
  busy: "something else was at work on your server for an hour",
}));
const because = (why: Map<string, string>, reason: string) => (why.has(reason) ? `: ${why.get(reason)}` : "");

/// From how full a disk is told of, and told of again; what was put away
/// comes back only once it was below `DISK_WELL` in between.
const DISK_STEPS = [90, 95, 99];
const DISK_WELL = 85;
const DISK = "disk:";

/// All there is to tell, the most pressing first.
export function troubles(h: HostState): Trouble[] {
  const out: Trouble[] = [];
  const tell = (id: string | number, text: string) => out.push({ id: `${id}`, text });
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
  if (h.copyFailed) {
    tell(
      `copy:${h.copyFailed.reason}`,
      `Your server's last backup wasn't copied to your other machine${because(COPY, h.copyFailed.reason)}. To see what helps, type on the server: \`sudo moose doctor\``,
    );
  }
  // One that comes by itself at night the server names only once it is late.
  // After a rollback only `--newest` goes on to it; elsewhere it changes nothing.
  if (h.newer) tell(`newer:${h.newer}`, `Moose ${h.newer} is out. To install it, type on your server: \`sudo moose update --newest\``);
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
