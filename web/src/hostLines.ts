// The page "Your server": how the machine of the owner's server stands, a line
// for each thing, with the command that changes it. What isn't known isn't
// said, and nothing is said to work that nobody saw working.

import { dayOf, when } from "./shared/dates";
import { BACKUP, because, certificate, changing, COPY, hides, ill, missing, quiet } from "./shared/host";
import type { HostState } from "./shared/protocol";

export interface HostLine {
  id: "releases" | "quiet" | "changing" | "ill" | "moved" | "backup" | "nightly" | "kept" | "copies" | "locked" | "calls" | "disk" | "libraries" | "certificate" | "version" | "updates" | "notice";
  name: string;
  text: string;
  /// It needs its owner.
  wrong?: true;
  /// What to type on the server, and what that does.
  command: string;
  does: string;
}

const DAY = 86_400;
const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
const size = (bytes: number) => (bytes >= 1e9 ? `${Number((bytes / 1e9).toFixed(1))} GB` : `${Math.round(bytes / 1e6)} MB`);

export function hostLines(h: HostState): HostLine[] {
  const out: HostLine[] = [];
  const line = (id: HostLine["id"], name: string, text: string, command: string, does: string, wrong = false) =>
    out.push({ id, name, text, command: `sudo moose ${command}`, does, ...(wrong ? { wrong: true as const } : {}) });
  // An older installer, or none, notes less or nothing.
  const tells = h.nightly !== null;
  // Looked after each minute, not each night.
  const minutely = !!h.updateAt;

  if (h.releaseHides) line("releases", "Releases", hides(h.releaseHides), "releases", "Shows what was found", true);
  else if (h.releaseMissing) line("releases", "Releases", missing(h.releaseMissing), "releases", "Shows what was found", true);
  if (h.quietSince) line("quiet", "The machine", quiet(h), "doctor", "Says why", true);
  if (h.changing) line("changing", "Half done", changing(h.changing), "doctor", "Shows how it is now", true);
  if (h.ill) line("ill", "Not well", ill(h.ill), "doctor", "Says what helps", true);
  if (h.moved) line("moved", "Moved", "Your server went to another machine and isn't to run on this one.", "start --not-moved", "Has it run here after all", true);

  if (h.written) {
    const last = h.backup ? `The newest is from ${dayOf(h.backup)}.` : "There is none yet.";
    if (h.backupFailed) line("backup", "Last backup", `The last try failed${because(BACKUP, h.backupFailed.reason)}. ${last}`, "doctor", "Says what helps", true);
    else line("backup", "Last backup", h.backup ? `Made ${when(h.backup)}.` : last, "backup", "Backs up now", h.stale || !h.backup);
  }
  if (tells) {
    if (h.nightly && h.backupEvery) {
      const rests = h.backupRests > h.backupEvery ? ` A backup takes so long here that ${h.backupRests} hours lie between two.` : "";
      line("nightly", h.backupEvery === 1 ? "Every hour" : `Every ${h.backupEvery} hours`, `It is backed up by itself.${rests}`, `set MOOSE_BACKUP_EVERY=${h.backupEvery}`, "Sets every how many hours");
    } else if (minutely) line("nightly", "By itself", "It isn't backed up by itself.", "set MOOSE_BACKUP_EVERY=1", "Has it backed up every hour", true);
    else if (h.nightly) line("nightly", "Every night", h.backupAt ? `It is backed up at ${h.backupAt} by the server's clock, or up to half an hour later.` : "It is backed up every night.", `set MOOSE_BACKUP_TIME=${h.backupAt || "03:30"}`, "Sets the time");
    else line("nightly", "Every night", "It isn't backed up by itself.", "doctor", "Says how to turn that on", true);
    if (h.backupWeeks) line("kept", "Backups are kept", `${minutely ? "All of a day, one" : "One"} a day for a week, and one a week for ${count(h.backupWeeks, "week")}.`, `set MOOSE_BACKUP_WEEKS=${h.backupWeeks}`, "Sets for how many weeks");
    if (h.copyFailed) line("copies", "Copies elsewhere", `${minutely ? "Backups don't get to your other machine" : "The last backup wasn't copied to your other machine"}${because(COPY, h.copyFailed.reason)}.`, "backup-copy now", "Tries again and says why", true);
    else if (h.copied) line("copies", "Copies elsewhere", `Last copied to your other machine ${when(h.copied)}.`, "backup-copy now", "Copies now", h.now - h.copied > Math.max(3 * DAY, 2 * h.copyEvery * 3_600));
    else if (h.copyEvery) line("copies", "Copies elsewhere", "None has got to your other machine yet.", "backup-copy now", "Copies now");
    else if (h.away) line("copies", "Copies elsewhere", "The backups are on another machine's disk.", "doctor", "Shows more");
    else line("copies", "Copies elsewhere", "The backups exist only on this machine. If it is lost, so are they.", "backup-copy name@machine:folder", minutely ? "Copies them to another machine too" : "Copies them to another machine each night");
    if (h.encrypted) line("locked", "Locked backups", "Only your backup key opens them.", "backup-key check", "Tries whether you have the right key");
    else line("locked", "Locked backups", "They aren't. Whoever gets a copy can read who is on your server.", "backup-key", "Locks them with a key for you to keep");
  }
  if (h.calls === "ok") line("calls", "Calls", "The call server runs.", "doctor", "Looks closer");
  if (h.calls === "down") line("calls", "Calls", "Calls don't work. Messages do.", "doctor", "Says what is wrong", true);
  if (h.calls === "off") line("calls", "Calls", "They aren't set up.", "update", "Adds them", true);
  if (h.diskUsed) line("disk", "Disk", `${h.diskUsed}% full.${h.diskUsed >= 90 ? " Once it's full, nobody can send messages." : ""}`, "doctor", h.diskUsed >= 90 ? "Says what helps" : "Looks closer", h.diskUsed >= 90);
  // The libraries' room is half of the cap on all files.
  if (h.libraryMost) line("libraries", "Libraries", `${size(h.libraryUsed)} of ${size(h.libraryMost)}`, `set MOOSE_MEDIA_MAX_GB=${Math.round((h.libraryMost * 2) / 1e9)}`, "Sets the room for all files");
  if (h.certificateEnds) line("certificate", "Certificate", certificate(h), "doctor", "Says why", true);
  if (h.runs) {
    const runs = `It runs ${h.runs}.`;
    if (h.held) line("version", "Version", `${runs} It stays there since it was taken back.`, "update --newest", "Goes on to the newest");
    else if (h.updateFailed) line("version", "Version", `${runs} ${h.updateFailed.version} didn't start here on ${dayOf(h.updateFailed.at)}.`, "update", "Tries again and says why", true);
    else if (h.blindSince && h.now - h.blindSince >= 3 * DAY) line("version", "Version", `${runs} Since ${dayOf(h.blindSince)} it couldn't be told which versions are out.`, "update", "Tries, and says why not", true);
    else if (h.updatesAtNight && h.newer) line("version", "Version", `${runs} ${h.newer} should have installed itself by now, and hasn't.`, "update", "Installs it and says why not", true);
    else if (h.askedNothing && !h.offer && h.now - h.askedNothing < 7 * DAY) line("version", "Version", `${runs} The version you asked for on ${dayOf(h.askedNothing)} was no longer offered, so nothing was installed.`, "update", "Installs the newest there is");
    else if (h.offer) {
      const calls = h.callNights ? ` Calls put it off for ${count(h.callNights, "night")}.` : "";
      line("version", "Version", `${runs} ${h.offer}${h.offerDue ? ` installs itself at night, around ${dayOf(h.offerDue)}.${calls}` : " is out."}`, "update", "Installs the newest now");
    } else line("version", "Version", runs, "update", "Installs the newest, if there is one");
  }
  if (tells && !h.held) {
    if (h.updatesAtNight) line("updates", "New versions", `They install themselves at ${minutely ? `${h.updateAt} by the server's clock` : "night"}, ${count(h.updateDays || 3, "day")} after your server first saw them, urgent ones after a day.`, "auto-update off", "Leaves that to you");
    else line("updates", "New versions", "You install them yourself.", "auto-update on", "Has them installed at night");
  }
  if (tells) {
    if (h.notice) line("notice", "Word of trouble", "An address of yours is told when something is wrong.", "notice", "Sends it a test");
    else line("notice", "Word of trouble", "Only this app tells you when something is wrong.", "set MOOSE_NOTICE_URL", "Has an address of yours told too");
  }
  // What needs its owner first, and the rest in the order above.
  return out.sort((a, b) => Number(b.wrong ?? false) - Number(a.wrong ?? false));
}

/// What a button says under itself, or null for the button: it was asked for.
export const backupAsked = (h: HostState) => (h.backupAsked ? `Asked for. It is made in a minute, or ${h.updateAt ? "an hour" : "6 hours"} after the last you asked for.` : null);
export const updateAsked = (h: HostState) => (h.updateAsked && h.offer ? `${h.offer} is installed tonight, after the backup.` : null);
