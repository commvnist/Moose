// What a library holds, as its messages say it: items (releases and
// documents), their versions and the files added to them. Read from the
// messages as they are shown (rich.ts), and decided here alone.

import type { ChatMessage } from "./protocol";
import { numberOf } from "./sorted";
import type { Shown } from "./rich";

export type ItemKind = "releases" | "document";

/// What an app holds or shows of one version's files at most, whatever a
/// server lets through (crates/client/src/messages/library.rs).
export const MOST_FILES = 1000;
/// The longest list of files that goes in the message itself, and the longest
/// there is, in bytes.
export const MOST_INLINE_LIST = 32 * 1024;
export const MOST_LIST = 1 << 20;

/// What an edit, or the version itself, says of a version. `withdrawn`: the
/// reason, "" for none given; null while it isn't.
export interface VersionState {
  preRelease: boolean;
  withdrawn: string | null;
}

/// A file as its message's list names it.
export interface NotedFile {
  name: string;
  size: number;
  sha256: string;
}

/// What a message says of a library, as the page sees it: what opens its
/// files stays in the worker.
export interface LibraryNote {
  item?: ItemKind;
  version?: VersionState & { number: number; madeFrom: string | null };
  addsTo?: { version: number; ref: string };
  /// Of an edit: what it says of its version.
  state?: VersionState;
  files?: NotedFile[];
  /// Set where its files are listed in a file of their own, not read yet
  /// (`versionFiles`). In the worker, what opens that file.
  list?: boolean | object;
  /// Its list couldn't be had or opened.
  unopened?: boolean;
}

/// What a report says of a library, read from the reported message by the
/// engine: nothing that fetches or opens a file.
export type ReportedNote =
  | { item: ItemKind }
  /// `item`: the root of its item's thread. `listed`: its files are named in
  /// a file of their own, which a report doesn't open.
  | { version: VersionState & { item: number; number: number; files: NotedFile[]; listed: boolean } }
  /// An edit, which says the words now and names no files: what it says of a
  /// version, or null for an item.
  | { edit: { version: VersionState | null } };

/// Whether a report offers to delete what it is of. Never an item: its
/// server takes all its versions with it. `libraryEdit`: the report is of an
/// edit in a library, and `edited` the message it changed, where it is here;
/// then only a version, which is deleted along with the edit.
export function mayDeleteReported(note: ReportedNote | null, libraryEdit: boolean, edited: Pick<ChatMessage, "library" | "thread" | "deleted"> | null | undefined): boolean {
  if (edited?.library?.item || (note && ("item" in note || ("edit" in note && !note.edit.version)))) return false;
  if (!libraryEdit) return true;
  // By the message itself too: a changed app could mark an item's edit as a
  // version's.
  return !!note && "edit" in note && !!edited?.library?.version && !!edited.thread && !edited.deleted;
}

export interface LibraryFile {
  name: string;
  size: number;
  sha256: string;
  /// The message that names it, and its place in that message's list: what
  /// `openFile` and `openDownload` take.
  message: number;
  index: number;
}

export interface Version {
  message: number;
  ref: string;
  name: string;
  number: number;
  notes: string;
  preRelease: boolean;
  withdrawn: string | null;
  by: string;
  at: number;
  mayPublishNow: boolean;
  files: LibraryFile[];
  /// Its list couldn't be had or opened.
  unopened: boolean;
  /// Other versions of the same number.
  beside: number[];
  /// The messages that name its files: its own and its additions.
  sources: number;
  /// The automod rule its name or notes match, by which they show hidden.
  held: string | null;
}

export interface Item {
  root: number;
  kind: ItemKind;
  name: string;
  about: string;
  by: string;
  /// The newest first; a document's by number.
  versions: Version[];
  latest: Version | null;
  held: string | null;
}

/// A publication begun and not finished.
export interface Unfinished {
  set: string;
  item: number;
  addsTo: number | null;
  /// `name`: null of one begun on another device, which alone has them.
  files: { name: string | null; size: number; complete: boolean }[];
  /// Begun on this device, so it can go on.
  here: boolean;
}

/// A publication under way, as the screen shows it.
export interface Publication {
  set: string;
  channel: number;
  item: number;
  files: { name: string; size: number; sent: number; total: number }[];
}

const HASH = /^[0-9a-f]{64}$/;

/// The files of a version and of what was added to it: those of `sources`,
/// the first by message and place, each name once whatever its case.
export function filesOf(sources: readonly Pick<ChatMessage, "id" | "library">[]): LibraryFile[] {
  const out: LibraryFile[] = [];
  const names = new Set<string>();
  for (const m of [...sources].sort((a, b) => a.id - b.id)) {
    for (const [index, { name, size, sha256 }] of (m.library?.files ?? []).entries()) {
      const key = name.toLowerCase();
      if (!name || !HASH.test(sha256) || names.has(key)) continue;
      names.add(key);
      out.push({ name, size, sha256, message: m.id, index });
      if (out.length === MOST_FILES) return out;
    }
  }
  return out;
}

/// Whether any message here is a version in the item `root`'s thread, listed
/// or not: one whose deletion is on its way, say.
export const holdsVersion = (all: readonly Pick<ChatMessage, "thread" | "library" | "deleted">[], root: number) => all.some((m) => m.thread?.id === root && !!m.library?.version && !m.deleted);

/// Whether `m` is in the thread of the message `root`.
const isIn = (m: ChatMessage, root: ChatMessage) => m.thread?.id === numberOf(root) && m.thread.hash === root.hash;

/// Whether `m` adds files to the version `version`: only its own sender's do,
/// in its thread, naming it by number and ref.
export function addsTo(m: ChatMessage, version: ChatMessage): boolean {
  const named = m.library?.addsTo;
  return !!named && m.sender === version.sender && !!version.thread && m.thread?.id === version.thread.id && m.thread.hash === version.thread.hash && named.version === numberOf(version) && named.ref === version.ref;
}

function versionOf(s: Shown, all: readonly Shown[], mayPublish: (who: string) => boolean): Version {
  const m = s.message;
  const said = m.library!.version!;
  // The newest edit says all it may change, and so counts alone.
  const state = (m.saving ?? s.current).library?.state ?? said;
  const added = all.filter((a) => !a.gone && addsTo(a.message, m)).map((a) => a.message);
  return {
    message: numberOf(m),
    ref: m.ref!,
    name: s.title,
    number: said.number,
    notes: s.text,
    preRelease: state.preRelease,
    withdrawn: state.withdrawn,
    by: m.sender,
    at: m.serverTime,
    mayPublishNow: mayPublish(m.sender),
    files: filesOf([m, ...added]),
    unopened: [m, ...added].some((x) => !!x.library?.unopened),
    beside: [],
    sources: added.length + 1,
    held: s.held,
  };
}

const newest = (a: Version, b: Version) => b.message - a.message;
const highest = (a: Version, b: Version) => b.number - a.number || b.message - a.message;

/// The items of a library whose messages show as `shown` (rich.ts `fold`),
/// for the member `me`. One with no version is its maker's alone to see.
export function itemsOf(shown: Shown[], me: string, mayPublish: (who: string) => boolean): Item[] {
  const versionsIn = new Map<number, Shown[]>();
  for (const s of shown) {
    const { thread } = s.message;
    if (!thread) continue;
    const list = versionsIn.get(thread.id);
    if (list) list.push(s);
    else versionsIn.set(thread.id, [s]);
  }
  return shown.flatMap((s) => {
    const root = s.message;
    const kind = root.library?.item;
    if (s.gone || root.thread || !kind) return [];
    const its = (versionsIn.get(numberOf(root)) ?? []).filter((v) => isIn(v.message, root));
    const order = kind === "document" ? highest : newest;
    const versions = its
      .filter((v) => !v.gone && v.message.library?.version && v.message.ref)
      .map((v) => versionOf(v, its, mayPublish))
      .sort(order);
    if (versions.length === 0 && root.sender !== me) return [];
    for (const v of versions) {
      if (v.number > 0) v.beside = versions.filter((o) => o !== v && o.number === v.number).map((o) => o.message);
    }
    const latest = versions.find((v) => !v.preRelease && v.withdrawn === null) ?? null;
    return [{ root: numberOf(root), kind, name: s.title, about: s.text, by: root.sender, versions, latest, held: s.held }];
  });
}
