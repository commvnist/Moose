// The search index of the kept messages (store.ts).

import { changes, isDue } from "../expiry";
import { plain } from "../markdown";
import { matches, terms, words } from "../search";
import { SEARCH_DB, Connection, dropDatabase, SIGN_IN, request, transaction, readAll } from "./connection";
import { type Sealed, seal, openEither } from "./seal";
import { type KeptMessage, type Place, type Row, type Key, MESSAGES, META, BYTES, GENERATION, openRows, openKeyed } from "./rows";

/// A place to search, and the channels of it whose messages may be shown
/// (those still there that this member may view).
export interface SearchPlace extends Place {
  channels: number[];
}

/// A kept message that matched a search: what the results list shows.
export interface SearchHit {
  where: string;
  channel: number;
  id: number;
  sender: string;
  serverTime: number;
  text: string;
  /// A forum post's title; empty for none. Automod judges it too.
  title: string;
  /// The names of the files it carries.
  files: string[];
  /// The webhook it is a relayed post of, shown under that name.
  webhook?: number | null;
  /// Of a webhook that is none here (`ChatMessage.webhookGone`).
  webhookGone?: boolean;
  /// One's own message still on its way, or not sent, by its key
  /// (`PendingMessage.key`): shown, and so found, though not kept yet.
  pending?: { key: string; failed: boolean };
}

export interface SearchResult {
  /// The newest matches first, at most the limit asked for.
  hits: SearchHit[];
  /// As many matched as the limit: older ones may be left out.
  capped: boolean;
  /// Messages kept before the index was made are still being added to
  /// it, so some of them may be missing.
  partial: boolean;
}

const CHUNKS = "chunks";
const STATE = "state";
/// In `STATE`: how far the index covers the kept messages.
const PROGRESS = "progress";
/// In `STATE`: the bytes the kept messages took (`BYTES`) when the index
/// last took a change of them. Any other figure at the start means a
/// change the index missed: the app closed between the two writes.
const SEEN = "seen";
/// The messages a chunk of the index is made of when it is rebuilt; one
/// added to grows to twice this before it is rebuilt in pieces.
const CHUNK = 256;
/// Kept messages added to a new index per step while catching up.
const CATCH_UP_BATCH = 500;
/// Held, across this browser's tabs, while the index is read and changed.
const SEARCH_LOCK = "moose-search-index";

/// A chunk's key: its messages' place and channel, and the first id it
/// covers. It covers every kept message of that channel from that id to
/// the next chunk's first id.
type ChunkKey = Key;

/// A chunk as stored, sealed (`Chunk`) under the same key as the messages,
/// bound to its key.
interface ChunkRow extends Sealed {
  k: ChunkKey;
}

/// The words of the messages a chunk covers, the number of them and the
/// latest server time among them. A chunk may hold
/// words of messages since edited or dropped until it is next rebuilt;
/// every candidate message is matched again once opened.
interface Chunk {
  words: string[];
  count: number;
  last: number;
}

/// How far the index covers the kept messages: every one up to `after`
/// (by key; null for none), or all of them once `done`.
interface Progress {
  after: Key | null;
  done: boolean;
}

/// The words a kept message is found by: those of its title and text as shown
/// (edited, and without its formatting marks) and of its files' names.
/// Reactions and edits have none: an edit's words are its message's.
export function messageWords(m: KeptMessage): string[] {
  if (changes(m) !== undefined) return [];
  return [...new Set([shownTitle(m), shownText(m), ...m.attachments.map((a) => a.name)].flatMap(words))];
}

/// `m`, kept of `where`, as search finds it.
export function hitOf(where: string, m: KeptMessage): SearchHit {
  return {
    where,
    channel: m.channel,
    id: m.id,
    sender: m.sender,
    serverTime: m.serverTime,
    text: shownText(m),
    title: shownTitle(m),
    files: m.attachments.map((a) => a.name),
    ...(m.webhook != null ? { webhook: m.webhook } : {}),
    ...(m.webhookGone ? { webhookGone: true } : {}),
  };
}

/// A post's title as shown; empty for anything else.
function shownTitle(m: KeptMessage): string {
  return (m.title && m.shown?.title) || (m.title ?? "");
}

function shownText(m: KeptMessage): string {
  return plain(m.shown?.text ?? m.text);
}

/// Opens the index's database. One that doesn't open is made anew: all it
/// holds comes from the kept messages, which it mustn't hold back.
export async function openSearch(): Promise<Connection> {
  const open = () =>
    Connection.open(SEARCH_DB, (db) => {
      db.createObjectStore(CHUNKS, { keyPath: "k" });
      db.createObjectStore(STATE);
    });
  try {
    return await open();
  } catch (error) {
    console.warn("moose: the search index doesn't open and is made anew:", error);
    await dropDatabase(SEARCH_DB);
    return open();
  }
}

/// The search index of the kept messages: per channel, chunks of a few
/// hundred messages, each a sealed list of the words they hold. A search
/// opens every chunk of the places searched, then only the messages of
/// chunks holding every word. At rest the index shows what the kept
/// messages' own keys show (place, channel, ids) and the size of each
/// chunk's sealed words, never a word.
///
/// Changes are made under a lock every tab of this browser takes, with
/// the messages they follow already written: a change that fails leaves
/// the index to be made again from the kept messages at the next start.
export class SearchIndex {
  constructor(
    private db: Connection,
    private history: Connection,
    private key: CryptoKey,
    /// The lock's generation `key` goes with (null: no lock).
    private generation: string | null,
    /// As `History`'s: no write here needs the check in its own transaction,
    /// since whoever changes it empties the index next, under the same lock.
    private signIn: string | undefined,
    /// As in `History`.
    private older: CryptoKey | null,
  ) {}

  /// Messages kept or kept again under `k`; `replaced` where one was kept
  /// there before (edited or marked since).
  added(items: { k: Key; message: KeptMessage; replaced: boolean }[]): Promise<void> {
    return this.change("index messages", async (progress) => {
      await this.insert(items.filter((i) => covers(progress, i.k)), progress, null);
    });
  }

  /// Messages no longer kept: the chunks that covered them are made again
  /// from what is left, so their words go with them.
  removed(keys: Key[]): Promise<void> {
    if (keys.length === 0) return Promise.resolve();
    return this.change("unindex messages", async (progress) => {
      const ops: Ops = { put: [], drop: [] };
      const done = new Set<string>();
      const channels = new Map<string, ChunkKey[]>();
      for (const k of keys.filter((k) => covers(progress, k))) {
        const channel = JSON.stringify(k.slice(0, 3));
        const chunks = channels.get(channel) ?? (await this.chunkKeys(k));
        channels.set(channel, chunks);
        const at = chunks.findLastIndex((c) => c[3] <= k[3]);
        if (at < 0 || done.has(JSON.stringify(chunks[at]))) continue;
        done.add(JSON.stringify(chunks[at]));
        await this.rebuild(chunks[at], chunks[at][3], chunks[at + 1]?.[3] ?? null, progress, ops, [chunks[at]]);
      }
      await this.apply(ops, null);
    });
  }

  /// Drops the index of every message kept for `where`.
  forget(where: string): Promise<void> {
    return this.change("forget indexed messages", (_) =>
      this.apply({ put: [], drop: [IDBKeyRange.bound([where], [where, []])] }, null),
    );
  }

  /// Drops the index of every message, and goes on under `signIn`.
  clear(signIn: string | undefined): Promise<void> {
    this.signIn = signIn;
    return this.change("forget indexed messages", (_) => this.apply({ put: [], drop: [IDBKeyRange.lowerBound([])] }, null));
  }

  /// Goes on under `key`, what is there still opening with `older`.
  join(key: CryptoKey, generation: string, older: CryptoKey): Promise<void> {
    return navigator.locks.request(SEARCH_LOCK, async () => {
      this.key = key;
      this.generation = generation;
      this.older = older;
    });
  }

  /// Drops the whole index, to be made again under `key` from the kept
  /// messages (all sealed under it now) when `catchUp` next runs.
  reset(key: CryptoKey, generation: string): Promise<void> {
    return navigator.locks.request(SEARCH_LOCK, async () => {
      this.key = key;
      this.generation = generation;
      this.older = null;
      await transaction(this.db, "readwrite", async (tx) => {
        tx.objectStore(CHUNKS).clear();
        tx.objectStore(STATE).clear();
      });
    });
  }

  close() {
    this.db.close();
  }

  /// Adds the messages kept before the index covered them, a batch at a
  /// time, until it covers them all. A new index starts empty, and so does
  /// one that missed a change (`SEEN`) when the app starts.
  catchUp(starting = true) {
    void navigator.locks
      .request(SEARCH_LOCK, async () => {
        if (await this.stale()) return true;
        let progress = await this.progress();
        if (progress && starting && (await this.seen()) !== (await this.bytes())) progress = undefined;
        if (!progress) {
          progress = { after: null, done: false };
          await this.apply({ put: [], drop: [IDBKeyRange.lowerBound([])] }, progress);
          await this.see();
        }
        if (progress.done) return true;
        const from = progress.after
          ? IDBKeyRange.lowerBound(progress.after, true)
          : IDBKeyRange.lowerBound([]);
        const rows = await readAll<Row>(this.history, MESSAGES, from, CATCH_UP_BATCH);
        const next: Progress = {
          after: rows.length > 0 ? rows[rows.length - 1].k : progress.after,
          done: rows.length < CATCH_UP_BATCH,
        };
        const keyed = (await openKeyed(this.key, rows, this.older)).map((r) => ({ ...r, replaced: false }));
        await this.insert(keyed, next, next);
        if (next.done) await this.see();
        return next.done;
      })
      .then(
        (done) => {
          if (!done) setTimeout(() => this.catchUp(false), 0);
        },
        (error: unknown) => console.error("moose: couldn't index the messages kept on this device:", error),
      );
  }

  /// The kept messages of `places`' channels holding a word that begins
  /// with each word of `query` that `shows`, newest first, at most
  /// `limit`. Messages kept of other channels (deleted, or no longer
  /// viewable) are never opened.
  async search(
    /// Each with the time up to which its messages are over.
    places: Map<SearchPlace, number>,
    query: string,
    limit: number,
    shows: (hit: SearchHit, m: KeptMessage) => boolean,
  ): Promise<SearchResult> {
    const wanted = terms(query);
    const progress = await this.progress();
    const partial = !progress?.done;
    if (wanted.length === 0) return { hits: [], capped: false, partial };
    const candidates: { k: ChunkKey; next: number | null; last: number; over: number }[] = [];
    for (const [place, over] of places) {
      const rows = await readAll<ChunkRow>(this.db, CHUNKS, IDBKeyRange.bound([place.where, place.root], [place.where, place.root, []]));
      const chunks = await Promise.all(rows.map((row) => openEither<Chunk>(this.key, this.older, row, chunkPlace(row.k)).catch(() => null)));
      chunks.forEach((chunk, i) => {
        const k = rows[i].k;
        if (!chunk || !place.channels.includes(k[2]) || !matches(wanted, chunk.words)) return;
        const after = rows[i + 1]?.k;
        candidates.push({ k, next: after && after[2] === k[2] ? after[3] : null, last: chunk.last, over });
      });
      if (chunks.includes(null)) console.warn("moose: some of the search index didn't open; searching without it");
    }
    candidates.sort((a, b) => b.last - a.last);
    const hits: SearchHit[] = [];
    for (const c of candidates) {
      if (hits.length >= limit && c.last < hits[limit - 1].serverTime) break;
      const [where, root, channel, start] = c.k;
      const range = IDBKeyRange.bound([where, root, channel, start], [where, root, channel, c.next ?? Infinity], false, c.next !== null);
      for (const m of await openRows(this.key, await readAll<Row>(this.history, MESSAGES, range), this.older)) {
        if (isDue(m, c.over) || !matches(wanted, messageWords(m))) continue;
        const hit = hitOf(where, m);
        if (shows(hit, m)) hits.push(hit);
      }
      hits.sort((a, b) => b.serverTime - a.serverTime || b.id - a.id);
    }
    return { hits: hits.slice(0, limit), capped: hits.length >= limit, partial };
  }

  /// Runs `job` under the lock with the index's progress. A failure is
  /// reported, and the index is made again from the kept messages at the
  /// next start.
  private change(what: string, job: (progress: Progress) => Promise<void>): Promise<void> {
    return navigator.locks
      .request(SEARCH_LOCK, async () => {
        if (await this.stale()) return;
        const progress = await this.progress();
        // Not yet begun (or failed): the next start makes it from scratch.
        if (!progress) return;
        await job(progress);
        await this.see();
      })
      .catch(async (error: unknown) => {
        console.error(`moose: couldn't ${what} for search; the index is made again at the next start:`, error);
        await transaction(this.db, "readwrite", async (tx) => tx.objectStore(STATE).delete(PROGRESS)).catch(() => {});
      });
  }

  /// Whether another tab sealed the kept messages under a key this one
  /// lacks, which it would take for none and index as done, or signed out or
  /// in.
  private async stale(): Promise<boolean> {
    const [kept, signIn] = await transaction(this.history, "readonly", (tx) => {
      const meta = tx.objectStore(META);
      return Promise.all([request<string | undefined>(meta.get(GENERATION)), request<string | undefined>(meta.get(SIGN_IN))]);
    });
    return (kept !== undefined && kept !== this.generation) || (signIn !== undefined && signIn !== this.signIn);
  }

  /// The bytes the kept messages take now.
  private async bytes(): Promise<number> {
    return (await transaction(this.history, "readonly", (tx) => request<number | undefined>(tx.objectStore(META).get(BYTES)))) ?? 0;
  }

  private seen(): Promise<number | undefined> {
    return transaction(this.db, "readonly", (tx) => request<number | undefined>(tx.objectStore(STATE).get(SEEN)));
  }

  /// Records that the index took every change of the kept messages so far.
  private async see() {
    const bytes = await this.bytes();
    await transaction(this.db, "readwrite", async (tx) => tx.objectStore(STATE).put(bytes, SEEN));
  }

  private progress(): Promise<Progress | undefined> {
    return transaction(this.db, "readonly", (tx) => request<Progress | undefined>(tx.objectStore(STATE).get(PROGRESS)));
  }

  /// The keys of the chunks of `k`'s channel, in order.
  private chunkKeys(k: Key): Promise<ChunkKey[]> {
    const [where, root, channel] = k;
    return transaction(this.db, "readonly", (tx) =>
      request<ChunkKey[]>(tx.objectStore(CHUNKS).getAllKeys(IDBKeyRange.bound([where, root, channel], [where, root, channel, []]))),
    );
  }

  /// Adds `items` to the chunks covering them, then stores `progress` when
  /// given, in one write. A chunk grown past twice `CHUNK`, or holding a
  /// message kept again, is made again from the kept messages.
  private async insert(items: { k: Key; message: KeptMessage; replaced: boolean }[], progress: Progress, store: Progress | null) {
    const ops: Ops = { put: [], drop: [] };
    const channels = new Map<string, typeof items>();
    for (const item of items) {
      const channel = JSON.stringify(item.k.slice(0, 3));
      channels.set(channel, [...(channels.get(channel) ?? []), item]);
    }
    for (const group of channels.values()) {
      group.sort((a, b) => a.k[3] - b.k[3]);
      const chunks = await this.chunkKeys(group[0].k);
      if (chunks.length === 0) {
        for (let i = 0; i < group.length; i += CHUNK) {
          const piece = group.slice(i, i + CHUNK);
          ops.put.push([piece[0].k, chunkOf(piece.map((p) => p.message))]);
        }
        continue;
      }
      // Each item goes to the last chunk starting at or before it, else
      // the first.
      const into = new Map<number, typeof items>();
      for (const item of group) {
        const at = Math.max(0, chunks.findLastIndex((c) => c[3] <= item.k[3]));
        into.set(at, [...(into.get(at) ?? []), item]);
      }
      for (const [at, added] of into) {
        const k = chunks[at];
        const next = chunks[at + 1]?.[3] ?? null;
        const lowest = Math.min(k[3], added[0].k[3]);
        const row = (await readAll<ChunkRow>(this.db, CHUNKS, IDBKeyRange.only(k)))[0];
        const old = row ? await openEither<Chunk>(this.key, this.older, row, chunkPlace(k)).catch(() => null) : null;
        if (!old || added.some((a) => a.replaced) || old.count + added.length > 2 * CHUNK) {
          await this.rebuild(k, lowest, next, progress, ops, [k]);
          continue;
        }
        const merged = chunkOf(added.map((a) => a.message));
        const chunk: Chunk = {
          words: [...new Set([...old.words, ...merged.words])],
          count: old.count + merged.count,
          last: Math.max(old.last, merged.last),
        };
        if (lowest !== k[3]) ops.drop.push(IDBKeyRange.only(k));
        ops.put.push([[k[0], k[1], k[2], lowest], chunk]);
      }
    }
    await this.apply(ops, store);
  }

  /// Makes the chunks of `k`'s channel from id `from` to `to` (exclusive;
  /// null for all after) again from the kept messages the index covers,
  /// in place of the chunks `old`.
  private async rebuild(k: Key, from: number, to: number | null, progress: Progress, ops: Ops, old: ChunkKey[]) {
    const [where, root, channel] = k;
    const range = IDBKeyRange.bound([where, root, channel, from], [where, root, channel, to ?? Infinity], false, to !== null);
    const rows = (await readAll<Row>(this.history, MESSAGES, range)).filter((r) => covers(progress, r.k));
    const messages = (await openRows(this.key, rows, this.older)).sort((a, b) => a.id - b.id);
    for (const c of old) ops.drop.push(IDBKeyRange.only(c));
    for (let i = 0; i < messages.length; i += CHUNK) {
      const piece = messages.slice(i, i + CHUNK);
      // The first piece keeps the start it had, so it still covers ids
      // below its first message that a later one may take.
      ops.put.push([[where, root, channel, i === 0 ? from : piece[0].id], chunkOf(piece)]);
    }
  }

  /// Seals and writes `ops.put` after deleting `ops.drop`, with `progress`
  /// when given, in one transaction.
  private async apply(ops: Ops, progress: Progress | null) {
    const sealed = await Promise.all(
      ops.put.map(async ([k, chunk]) => ({ k, ...(await seal(this.key, chunk, chunkPlace(k))) }) as ChunkRow),
    );
    await transaction(this.db, "readwrite", async (tx) => {
      const chunks = tx.objectStore(CHUNKS);
      for (const range of ops.drop) chunks.delete(range);
      for (const row of sealed) chunks.put(row);
      if (progress) tx.objectStore(STATE).put(progress, PROGRESS);
    });
  }
}

interface Ops {
  put: [ChunkKey, Chunk][];
  drop: IDBKeyRange[];
}

/// What a chunk is sealed under: its key, marked as a chunk's, so a chunk
/// and a message never open in each other's place.
function chunkPlace(k: ChunkKey) {
  return ["search", ...k];
}

function chunkOf(messages: KeptMessage[]): Chunk {
  return {
    words: [...new Set(messages.flatMap(messageWords))],
    count: messages.length,
    last: Math.max(...messages.map((m) => m.serverTime)),
  };
}

/// Whether the index covers the message kept under `k`.
function covers(progress: Progress, k: Key): boolean {
  return progress.done || (progress.after !== null && indexedDB.cmp(k, progress.after) <= 0);
}
