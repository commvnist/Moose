// A library's requests: publishing items and versions, what is begun and not
// finished, and reading a version's files. It holds what opens those files on
// their way to the page, which is told names, sizes and hashes alone. It
// reads state.ts and calls upwards through the hub and its host.

import { paddedSize } from "../files";
import type { ForumReading } from "../forum";
import { b64 } from "../shared/bytes";
import { library_list, read_library_list } from "../wasm/moose_wasm.js";
import { Problem } from "../problem";
import { MOST_FILES, MOST_INLINE_LIST, MOST_LIST, addsTo, filesOf, type LibraryFile, type LibraryNote, type Publication, type Unfinished } from "../shared/library";
import type { ChatMessage, Request } from "../shared/protocol";
import type { LibraryRequest } from "../shared/protocol/library";
import type { KeptPublication } from "../shared/store";
import type { EngineEvent, Keeper, Unsent } from "./conn";
import { LIST, type FilesService, type Upload } from "./files";
import { hub } from "./hub";
import { me, placeKnown, reaches, sessionOf, store } from "./state";

/// Files uploaded at once.
const AT_ONCE = 2;
/// The longest the server is waited for with an answer.
const ANSWER_MS = 30_000;

/// What the worker does for publications that rests on what it alone keeps.
export interface PublishingHost {
  files: FilesService;
  /// Serves a request as one of the page's.
  ask(request: Request): Promise<unknown>;
  /// The reading of a channel's list (forum.ts), where there is one.
  reading(where: string, channel: number): Pick<ForumReading, "count" | "up" | "headlinesRead"> | null;
  /// Shows message `id` with `library` from now on, and keeps it so.
  noted(where: string, channel: number, id: number, library: LibraryNote): void;
}

/// What opens a file, as the engine gives it and this device keeps it.
interface FileKeys {
  blob: string;
  readSecret: string;
  key: string;
  type: string;
  size: number;
  paddedSize?: number;
}
type FullFile = FileKeys & { name: string; sha256: string };
type Opening = Omit<LibraryNote, "files" | "list"> & { files?: (FullFile | { name: string; size: number; sha256: string })[]; list?: boolean | FileKeys };

type Publish = Extract<LibraryRequest, { op: "publishVersion" | "addFiles" }>;
type SetsRead = Extract<EngineEvent, { type: "setsRead" }>["sets"];

export class Publishing {
  /// Publications of this run, by set: also where the device keeps nothing.
  private readonly kept = new Map<string, KeptPublication>();
  /// Those under way, by set.
  private readonly running = new Map<string, { uploads: Set<Upload>; stopped: boolean }>();
  /// Messages written and waited for, by ref.
  private readonly awaited = new Map<string, { resolve: (id: number) => void; reject: (why: Error) => void }>();
  /// Those that wait for a set to be opened, by `${where}#${handle}`.
  private readonly opening = new Map<string, (answer: { set: string } | { why: string }) => void>();
  /// Those that wait for the sets of a channel, by `${where}#${channel}`.
  private readonly listing = new Map<string, ((sets: SetsRead) => void)[]>();
  /// Those that wait until something of a set is given up, by set.
  private readonly dropping = new Map<string, (() => void)[]>();

  constructor(private readonly host: PublishingHost) {}

  asked(where: string, request: LibraryRequest): unknown {
    const { channel } = request;
    switch (request.op) {
      case "createItem":
        return this.createItem(where, channel, request);
      case "publishVersion":
      case "addFiles":
        return this.publish(where, request);
      case "editItem": {
        const root = this.item(where, channel, request.item);
        if (!request.name.trim()) throw new Problem("Give it a name.");
        // In the item's own thread, as an edit of a forum post's title goes.
        const thread = { id: request.item, hash: root.hash! };
        return this.host.ask({ op: "edit", community: where, channel, target: request.item, targetRef: root.ref!, thread, title: request.name, text: request.about });
      }
      case "editVersion": {
        const m = this.version(where, channel, request.version);
        const { name: title, notes: text, preRelease, withdrawn } = request;
        return this.host.ask({ op: "edit", community: where, channel, target: request.version, targetRef: m.ref!, thread: m.thread!, title, text, library: { state: { preRelease, withdrawn } } });
      }
      case "deleteVersion":
        return this.host.ask({ op: "deleteMessage", community: where, channel, id: this.version(where, channel, request.version).id });
      case "loadItems": {
        const reading = this.host.reading(where, channel);
        return (request.before === 0 ? reading?.count() : reading?.up()) ?? null;
      }
      case "unfinished":
        return this.unfinished(where, channel);
      case "dropUnfinished":
        return this.drop(where, channel, request.set);
      case "versionFiles":
        return this.versionFiles(where, channel, request.version);
    }
  }

  /// What `m` says of a library as the page may see it; what opens its files
  /// stays here.
  seen(where: string, m: Pick<ChatMessage, "id" | "channel" | "ref" | "library">): { library?: LibraryNote } {
    this.arrived(m);
    const note = m.library as Opening | undefined;
    if (!note) return {};
    const { files, list, ...said } = note;
    const keep = (index: number, f: FileKeys) =>
      this.host.files.setSecret(where, m.channel, m.id, index, { blob: f.blob, readSecret: f.readSecret, key: f.key, type: f.type, size: f.size, paddedSize: f.paddedSize ?? 0 });
    if (typeof list === "object") keep(LIST, list);
    const shown = files?.map((f, index) => {
      if ("blob" in f) keep(index, f);
      return { name: f.name, size: f.size, sha256: f.sha256 };
    });
    return { library: { ...said, ...(shown ? { files: shown } : {}), ...(list ? { list: true } : {}) } };
  }

  /// `m` as it is kept again: with what opens its files.
  keeping(where: string, channel: number, id: number, m: Pick<ChatMessage, "library">): { library?: LibraryNote } {
    const note = m.library;
    if (!note) return {};
    const secret = (index: number) => this.host.files.getSecret(where, channel, id, index);
    const files = note.files?.map((f, index) => {
      const s = secret(index);
      return s ? { ...f, blob: s.blob, readSecret: s.readSecret, key: s.key, type: s.type, paddedSize: s.paddedSize } : f;
    });
    const list = note.list ? secret(LIST) : undefined;
    // That it couldn't be fetched just now isn't kept: it is tried again.
    const { unopened, ...said } = note;
    return { library: { ...said, ...(files ? { files } : {}), ...(note.list ? { list: list ? { blob: list.blob, readSecret: list.readSecret, key: list.key, type: list.type, size: list.size, paddedSize: list.paddedSize } : true } : unopened ? { unopened } : {}) } };
  }

  /// A message of one's own is here: what waited for it goes on.
  private arrived(m: Pick<ChatMessage, "id" | "ref">) {
    if (!m.ref) return;
    for (const kept of this.kept.values()) if (kept.ref === m.ref) void this.forget(kept.set);
    this.awaited.get(m.ref)?.resolve(m.id);
    this.awaited.delete(m.ref);
  }

  /// A message of a library that won't be sent, and why. Answers whether it
  /// was one: such a message shows in no field, so it makes no row there.
  failed(where: string, unsent: Unsent, message: string): boolean {
    if (!unsent.library) return false;
    const waits = this.awaited.get(unsent.ref);
    this.awaited.delete(unsent.ref);
    if (waits) waits.reject(new Problem(message));
    else {
      const screen = sessionOf(where)?.screen;
      if (screen) screen.notice = message;
    }
    return true;
  }

  heard(where: string, event: Extract<EngineEvent, { type: "setOpened" | "setRefused" | "setDropped" | "setsRead" | "headlinesRead" }>) {
    // A list says it is loading until these came. A channel listed no longer
    // has a reading of another kind.
    if (event.type === "headlinesRead") return this.host.reading(where, event.channel)?.headlinesRead?.(event.roots);
    if (event.type === "setsRead") {
      const key = `${where}#${event.channel}`;
      for (const done of this.listing.get(key) ?? []) done(event.sets);
      this.listing.delete(key);
      return;
    }
    if (event.type === "setDropped") {
      for (const done of this.dropping.get(event.set) ?? []) done();
      this.dropping.delete(event.set);
      return;
    }
    const key = `${where}#${event.handle}`;
    this.opening.get(key)?.(event.type === "setOpened" ? { set: event.set } : { why: event.why });
    this.opening.delete(key);
  }

  /// The publications under way in `where`, for the screen.
  progress(where: string): { publishing?: Publication[] } {
    const publishing = [...this.running].flatMap(([set, run]) => {
      const kept = this.kept.get(set);
      if (kept?.where !== where) return [];
      const files = kept.files.map((f) => {
        const u = [...run.uploads].find((x) => x.name === f.name);
        const total = u?.total ?? f.size;
        return { name: f.name, size: f.size, sent: f.up ? total : (u?.sent ?? 0), total };
      });
      return [{ set, channel: kept.channel, item: kept.item, files }];
    });
    return publishing.length > 0 ? { publishing } : {};
  }

  // -- What is shown -------------------------------------------------------------

  private messages(where: string, channel: number): ChatMessage[] {
    const screen = placeKnown(where)?.screen as Partial<Keeper["screen"] & { loaded: Record<number, ChatMessage[]> }> | undefined;
    return [...(screen?.messages?.[channel] ?? []), ...(screen?.loaded?.[channel] ?? [])];
  }

  private item(where: string, channel: number, id: number): ChatMessage {
    const root = this.messages(where, channel).find((m) => !m.thread && m.id === id && m.library?.item);
    if (!root?.hash) throw new Problem("That item isn't here any more.");
    return root;
  }

  private version(where: string, channel: number, id: number): ChatMessage {
    const m = this.messages(where, channel).find((x) => !!x.thread && x.id === id && x.library?.version && !x.deleted);
    if (!m?.ref) throw new Problem("That version isn't here any more.");
    return m;
  }

  /// The files of `version` here, its additions' too.
  private filesIn(where: string, channel: number, version: ChatMessage): LibraryFile[] {
    return filesOf([version, ...this.messages(where, channel).filter((m) => addsTo(m, version) && !m.deleted)]);
  }

  private session(where: string) {
    const target = sessionOf(where);
    if (!target || !reaches(where)) throw new Problem("Not connected yet.");
    return target;
  }

  // -- Writing --------------------------------------------------------------------

  /// Writes a message with `content`; answers its number once the server has
  /// it. `written` hears its ref before it goes.
  private async write(where: string, channel: number, content: object, written?: (ref: string) => Promise<void>): Promise<number> {
    const target = this.session(where);
    const ref = target.session.send_content(channel, JSON.stringify(content), Date.now());
    const arrived = new Promise<number>((resolve, reject) => this.awaited.set(ref, { resolve, reject }));
    // Heard of from here on, so that nothing is missed while it is kept.
    const settled = arrived.then(
      (id) => ({ id }),
      (error: unknown) => ({ error }),
    );
    await written?.(ref);
    target.flush();
    const answer = await settled;
    if ("error" in answer) throw answer.error;
    return answer.id;
  }

  private createItem(where: string, channel: number, { kind, name, about }: Extract<LibraryRequest, { op: "createItem" }>): Promise<number> {
    if (!name.trim()) throw new Problem("Give it a name.");
    const content = { kind: "text", text: about.trim(), title: name.trim(), library: { item: kind }, sendId: randomId() };
    return this.write(where, channel, content);
  }

  // -- Publishing -------------------------------------------------------------

  private limits(where: string, files: File[], already: number) {
    const long = files.find((f) => [...f.name].length > 255);
    if (long) throw new Problem(`${long.name.slice(0, 60)}… has too long a name. A file's name is up to 255 characters.`);
    const view = placeKnown(where)?.screen.view;
    const most = Math.min(view?.maxReleaseFiles ?? MOST_FILES, MOST_FILES);
    if (files.length + already > most) throw new Problem(`A release holds up to ${most.toLocaleString("en")} files here.`);
    const size = view?.maxLibraryFile;
    const large = size ? files.find((f) => f.size > size) : undefined;
    if (large) throw new Problem(`${large.name} is too large. Files here can be up to ${Math.floor(size! / 1_000_000)} MB.`);
  }

  private publish(where: string, request: Publish): Promise<null> {
    const { goOn } = request;
    if (!goOn) return this.publishAs(where, request, null);
    // One tab at a time: another may be at it.
    return navigator.locks.request(lockOf(goOn), { ifAvailable: true }, async (lock) => {
      if (!lock) throw new Problem("That is being published already.");
      return this.publishAs(where, request, await this.begun(where, goOn));
    });
  }

  private async publishAs(where: string, request: Publish, begun: KeptPublication | null): Promise<null> {
    const { channel, files } = request;
    let publication = begun;
    const item = publication?.item ?? request.item;
    const addsToVersion = publication ? publication.addsTo : request.op === "addFiles" ? request.version : null;
    const root = this.item(where, channel, item);
    const version = addsToVersion === null ? null : this.version(where, channel, addsToVersion);
    const names = new Set(version ? this.filesIn(where, channel, version).map((f) => f.name.toLowerCase()) : []);
    const already = names.size;
    const chosen = new Map<string, File>();
    for (const file of files) {
      const name = file.name.toLowerCase();
      if (names.has(name)) throw new Problem(`There already is a file called ${file.name}. Each needs a name of its own.`);
      names.add(name);
      chosen.set(file.name, file);
    }
    if (publication) {
      await this.tidy(publication);
      // Those chosen again are those that aren't up yet.
      const missing = publication.files.filter((f) => !f.up && chosen.get(f.name)?.size !== f.size);
      if (missing.length > 0) throw new Problem(`Choose ${missing.map((f) => f.name).join(", ")} again, unchanged.`);
    } else {
      if (files.length === 0) throw new Problem("Add at least one file.");
      const document = root.library!.item === "document";
      if (document && (request.op === "addFiles" || files.length !== 1)) throw new Problem("A document has one file for each version.");
      if (request.op === "publishVersion" && !document && !request.name.trim()) throw new Problem("Give the version a name.");
      if (request.op === "publishVersion" && [...request.name.trim()].length > 100) throw new Problem("A version name is up to 100 characters.");
      this.limits(where, files, already);
      const said =
        request.op === "publishVersion"
          ? { addsTo: null, name: request.name.trim(), number: request.number, notes: request.notes.trim(), preRelease: request.preRelease, madeFrom: request.madeFrom }
          : { addsTo: request.version, name: "", number: 0, notes: "", preRelease: false, madeFrom: null };
      const bytes = files.reduce((all, f) => all + this.host.files.sealedSize(f.size), 0);
      const set = await this.openSet(where, channel, item, version, bytes);
      publication = { where, set, channel, item, ...said, sendId: randomId(), files: files.map((f) => ({ name: f.name, size: f.size, type: f.type })) };
    }
    const ready = publication;
    const go = () => this.run(ready, chosen, root, version);
    return begun ? go() : navigator.locks.request(lockOf(ready.set), go);
  }

  private async run(publication: KeptPublication, chosen: Map<string, File>, root: ChatMessage, version: ChatMessage | null): Promise<null> {
    const { set } = publication;
    const run = { uploads: new Set<Upload>(), stopped: false };
    this.running.set(set, run);
    try {
      await this.keep(publication);
      await this.upload(publication, chosen, run);
      await this.send(publication, root, version, run);
      return null;
    } finally {
      this.running.delete(set);
      hub.push();
    }
  }

  /// Opens a set for files of `bytes`, sealed: a new version of `item`, or more
  /// files of `version`.
  private openSet(where: string, channel: number, item: number, version: ChatMessage | null, bytes: number): Promise<string> {
    const target = this.session(where);
    const addsTo = version ? JSON.stringify({ id: version.id, ref: version.ref, secret: version.secret ?? 0 }) : undefined;
    const handle = target.session.open_set(channel, item, addsTo, bytes, Date.now());
    const answer = new Promise<{ set: string } | { why: string }>((resolve) => this.opening.set(`${where}#${handle}`, resolve));
    target.flush();
    return answer.then((a) => {
      if ("why" in a) throw new Problem(a.why);
      return a.set;
    });
  }

  /// Puts up one file of `set`.
  private put(where: string, channel: number, set: string, file: File, list: boolean, run: { uploads: Set<Upload>; stopped: boolean }): Promise<Upload> {
    return this.host.files.putInSet(
      where,
      channel,
      set,
      file,
      list,
      (u) => run.uploads.add(u),
      () => run.stopped,
    );
  }

  /// Puts up the files of `publication` that aren't yet, a few at a time, and
  /// keeps what opens each as it is there.
  private async upload(publication: KeptPublication, chosen: Map<string, File>, run: { uploads: Set<Upload>; stopped: boolean }) {
    const { where, channel, set } = publication;
    const todo = publication.files.filter((f) => !f.up);
    let next = 0;
    let failed: unknown;
    const one = async () => {
      while (next < todo.length && !failed && !run.stopped) {
        const f = todo[next++];
        try {
          const u = await this.put(where, channel, set, chosen.get(f.name)!, false, run);
          f.up = { blob: u.blob!, key: u.key, secret: u.secret, paddedSize: paddedSize(u.size), sha256: u.sha256! };
          await this.keep(publication);
        } catch (e) {
          failed ??= e;
        }
        hub.push();
      }
    };
    await Promise.all(Array.from({ length: AT_ONCE }, one));
    if (run.stopped) throw new Problem("It was given up.");
    if (failed) throw failed;
  }

  /// Sends the one message that publishes `publication`.
  private async send(publication: KeptPublication, root: ChatMessage, version: ChatMessage | null, run: { uploads: Set<Upload>; stopped: boolean }) {
    const { where, channel, set } = publication;
    const files = publication.files.map(({ name, size, type, up }) => ({ name, type, size, paddedSize: up!.paddedSize, blob: up!.blob, readSecret: up!.secret, key: up!.key, sha256: up!.sha256 }));
    const bytes = library_list(JSON.stringify(files));
    let listed: object = { files };
    if (bytes.length > MOST_INLINE_LIST) {
      if (bytes.length > MOST_LIST) throw new Problem("That is too many files for one version.");
      const u = await this.put(where, channel, set, new File([bytes.slice()], "list"), true, run);
      listed = { list: { blob: u.blob, readSecret: u.secret, key: u.key, size: u.size, paddedSize: paddedSize(u.size) } };
    }
    const { name: title, notes: text, number, preRelease, madeFrom } = publication;
    const said = version
      ? { addsTo: { version: version.id, ref: version.ref! } }
      : { version: { number, preRelease, madeFrom, withdrawn: null } };
    const content = {
      kind: "text",
      text,
      title,
      thread: { id: root.id, hash: root.hash },
      library: { ...said, ...listed },
      set,
      sendId: publication.sendId,
      // Written before: the server may have it.
      again: !!publication.ref,
    };
    await this.write(where, channel, content, async (ref) => {
      publication.ref = ref;
      await this.keep(publication);
    });
  }

  // -- What is begun and not finished ------------------------------------------

  private async keep(publication: KeptPublication) {
    this.kept.set(publication.set, publication);
    await this.stored((all) => void (all[publication.set] = publication));
  }

  private async forget(set: string) {
    this.kept.delete(set);
    await this.stored((all) => void delete all[set]);
  }

  /// Changes what this device keeps of publications, where it keeps anything.
  private async stored(change: (all: Record<string, KeptPublication>) => void) {
    if (!store || !me) return;
    try {
      await store.changeUnsent(me.identity, (_unsent, _drafts, _gone, _waits, publishing) => change(publishing));
    } catch (error) {
      console.warn(`moose: a publication wasn't kept: ${error instanceof Error ? error.name : typeof error}`);
    }
  }

  /// Those of `where` this device began, of this run or an earlier one.
  private async mine(where: string): Promise<Map<string, KeptPublication>> {
    const written = store && me ? await store.written(me.identity).catch(() => null) : null;
    const all = new Map([...Object.entries(written?.publishing ?? {}), ...this.kept]);
    for (const [set, p] of all) if (p.where !== where) all.delete(set);
    return all;
  }

  /// Has the server give up what an earlier try left of `publication`: files
  /// cut off as the app closed, which keep a set from being published, and the
  /// list, which goes up again. A file the server lacks is no longer up.
  private async tidy(publication: KeptPublication) {
    const { where, channel, set, files } = publication;
    const held = (await this.sets(where, channel)).find((s) => s.set === set)?.files;
    if (!held) {
      await this.forget(set);
      throw new Problem("It was published already, or cleared by the server.");
    }
    const whole = new Set(held.filter((f) => f.complete).map((f) => f.blob));
    for (const f of files) if (f.up && !whole.has(f.up.blob)) delete f.up;
    const ours = new Set(files.map((f) => f.up?.blob));
    const left = held.map((f) => f.blob).filter((blob) => !ours.has(blob));
    if (left.length > 0) await this.giveUp(where, channel, set, left);
  }

  private async begun(where: string, set: string): Promise<KeptPublication> {
    const publication = (await this.mine(where)).get(set);
    if (!publication) throw new Problem("It was begun on another device: it can only be deleted here.");
    return publication;
  }

  /// This member's unfinished sets in `channel`, as the server has them.
  private sets(where: string, channel: number): Promise<SetsRead> {
    const target = this.session(where);
    const key = `${where}#${channel}`;
    return new Promise<SetsRead>((resolve, reject) => {
      const late = setTimeout(() => reject(new Problem("The server didn't answer. Try again.")), ANSWER_MS);
      this.listing.set(key, [
        ...(this.listing.get(key) ?? []),
        (read) => {
          clearTimeout(late);
          resolve(read);
        },
      ]);
      target.session.load_sets(channel, Date.now());
      target.flush();
    });
  }

  private async unfinished(where: string, channel: number): Promise<Unfinished[]> {
    // Before the server is asked: one begun meanwhile isn't gone.
    const mine = await this.mine(where);
    const sets = await this.sets(where, channel);
    // Published, deleted or cleared since.
    for (const [set, p] of mine) if (p.channel === channel && !this.running.has(set) && !sets.some((s) => s.set === set)) await this.forget(set);
    return sets.map((s) => {
      const p = mine.get(s.set);
      const held = new Map(s.files.map((f) => [f.blob, f]));
      return {
        set: s.set,
        item: s.thread,
        addsTo: s.addsTo || null,
        files: p
          ? p.files.map((f) => ({ name: f.name, size: f.size, complete: !!f.up && held.get(f.up.blob)?.complete === true }))
          : s.files.map((f) => ({ name: null, size: f.size, complete: f.complete })),
        here: !!p,
      };
    });
  }

  private async drop(where: string, channel: number, set: string): Promise<null> {
    const run = this.running.get(set);
    if (run) {
      run.stopped = true;
      for (const u of run.uploads) u.put?.();
    }
    await this.giveUp(where, channel, set, []);
    await this.forget(set);
    return null;
  }

  /// Has the server give up `set`, or the files `blobs` of it alone, and waits
  /// until it did: what is asked next may reach it first.
  private giveUp(where: string, channel: number, set: string, blobs: string[]): Promise<void> {
    const target = this.session(where);
    return new Promise<void>((resolve) => {
      const late = setTimeout(resolve, ANSWER_MS);
      const done = () => {
        clearTimeout(late);
        resolve();
      };
      this.dropping.set(set, [...(this.dropping.get(set) ?? []), done]);
      target.session.drop_set(channel, set, blobs, Date.now());
      target.flush();
    });
  }

  // -- Reading -----------------------------------------------------------------

  /// A version's files, its additions' too, reading the lists that came in
  /// files of their own.
  private async versionFiles(where: string, channel: number, id: number): Promise<LibraryFile[]> {
    const version = this.version(where, channel, id);
    const sources = () => [version.id, ...this.messages(where, channel).filter((m) => addsTo(m, version) && !m.deleted).map((m) => m.id)];
    const noted = new Map<number, LibraryNote>();
    for (const at of sources()) {
      const m = this.messages(where, channel).find((x) => x.id === at);
      if (!m?.library?.list || m.library.files) continue;
      const library = await this.openList(where, channel, at, m.library);
      noted.set(at, library);
      this.host.noted(where, channel, at, library);
    }
    return filesOf(sources().flatMap((at) => this.messages(where, channel).find((x) => x.id === at) ?? []).map((m) => ({ id: m.id, library: noted.get(m.id) ?? m.library })));
  }

  /// `note` of message `id` with the files its list names, or that it couldn't
  /// be had or opened.
  private async openList(where: string, channel: number, id: number, note: LibraryNote): Promise<LibraryNote> {
    const { list: _, unopened: _u, ...said } = note;
    try {
      const size = this.host.files.getSecret(where, channel, id, LIST)?.size;
      if (size === undefined || size > MOST_LIST) throw new Problem("That list can't be opened.");
      const opened = await this.host.files.fetchFile(where, channel, id, LIST);
      const files = JSON.parse(read_library_list(new Uint8Array(await opened.arrayBuffer()))) as FullFile[];
      return this.seen(where, { id, channel, library: { ...said, files } }).library!;
    } catch (error) {
      console.warn(`moose: a list of files wasn't opened: ${error instanceof Error ? error.name : typeof error}`);
      // The list stays: it is tried again when asked again.
      return { ...note, unopened: true };
    }
  }
}

/// Held while a set is filled and published, by whichever tab does.
const lockOf = (set: string) => `moose-publishing-${set}`;

const randomId = () => b64(crypto.getRandomValues(new Uint8Array(16)));
