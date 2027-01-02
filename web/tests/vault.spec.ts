// Keeping the lists in the vault, between devices of one account that save
// at once or stop halfway, and a home that gives back what it had before. The
// seal and the merging are the app's own; the home is one in memory.

import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { changedVault, readPieces, replaceItem, type GivenVault, type OpenedVault, type Piece, type PieceHome, type Vault, type VaultChange } from "../src/shared/pieces";
import { counterOf, indexOf, lacksAll, listingOf, lostFrom, olderIn, VaultSync, withCounter, wholeVault, type VaultSeen } from "../src/shared/vault";
import { watchConsole } from "./console";

watchConsole();

interface Core {
  initSync(input: { module: Buffer }): unknown;
  vault_key(): string;
  vault_cut(key: string, items: string): string;
  vault_join(key: string, pieces: string): string;
  merge_entries(a: string, b: string, key: string): string;
  mark_entry(list: string, key: string, id: string, present: boolean, now: number, extra: string): string;
}
let wasm: Core;
let KEY: string;
test.beforeAll(async () => {
  wasm = (await import(pathToFileURL(`${process.cwd()}/src/wasm/moose_wasm.js`).href)) as Core;
  wasm.initSync({ module: readFileSync(`${process.cwd()}/src/wasm/moose_wasm_bg.wasm`) });
  KEY = wasm.vault_key();
});

const seal = (item: string, text: string, key = KEY) => (JSON.parse(wasm.vault_cut(key, JSON.stringify([{ item, n: counterOf(text), text }]))) as Piece[][])[0];
const open = (pieces: Piece[]) => JSON.parse(wasm.vault_join(KEY, JSON.stringify(pieces))) as OpenedVault;
const named = (bytes = crypto.getRandomValues(new Uint8Array(16))) => Buffer.from(bytes).toString("base64url");
/// A piece that doesn't open, in place of an item's.
const junk = (): Piece[] => [{ name: named(), sealed: Buffer.alloc(16_424, 7).toString("base64url") }];

type List = "members" | "friends" | "blocked";
const LISTS: List[] = ["members", "friends", "blocked"];
const merge = (a: string, b: string) => wasm.merge_entries(a, b, "id");
const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));

/// Thrown where a device stops.
class Stops extends Error {
  stack = undefined;
}

class Home {
  /// The pieces of each item, which a home can't tell apart; those that don't
  /// open and that no save dropped stay by their own names.
  items = new Map<string, Piece[]>();
  version = 1;
  /// Of the vault.
  changes = 1;
  devices: string[] = [];
  /// How long an answer may take, each way.
  slow = 0;
  /// Told of each item saved.
  saved: (() => void)[] = [];

  private lag = () => (this.slow ? wait(Math.random() * this.slow) : Promise.resolve());
  async list(): Promise<OpenedVault> {
    return open((await this.vault()).pieces);
  }
  async vault(): Promise<Vault> {
    await this.lag();
    const vault = { version: this.changes, pieces: [...this.items.values()].flat(), wraps: {} };
    await this.lag();
    return vault;
  }
  private async change(item: string, { base, put, drop }: VaultChange): Promise<number | null> {
    await this.lag();
    const taken = base === this.changes;
    if (taken) {
      for (const [other, pieces] of [...this.items]) {
        this.items.delete(other);
        const left = pieces.filter((p) => !drop.includes(p.name));
        if (left.length > 0) this.items.set(other === item ? `no longer ${left[0].name}` : other, left);
      }
      this.items.set(item, put);
      this.changes += 1;
      for (const tell of this.saved) tell();
    }
    const version = this.changes;
    await this.lag();
    return taken ? version : null;
  }
  put(item: string, text: string, over: string[], clear?: string[]) {
    const home: PieceHome = { vault: () => this.vault(), read: () => this.vault(), open: (v) => open(v.pieces), key: () => KEY, seal, change: (change) => this.change(item, change) };
    return replaceItem(home, item, text, over, clear);
  }
  join(device: string) {
    this.devices = [...this.devices, device];
    this.version += 1;
  }
  leave(device: string) {
    this.devices = this.devices.filter((d) => d !== device);
    this.version += 1;
  }
  text = (item: string) => open(this.items.get(item)!).items[0].text!;
  ids = (item: string) => (JSON.parse(this.text(item)) as { id?: string }[]).flatMap((e) => e.id ?? []).sort();
  index = () => indexOf(this.text("index"))!;
  copy = () => new Map(this.items);
  /// What changes with each save.
  names = () => [...this.items.values()].flat().map((p) => p.name);
}

const SEED = "the account's seed";
/// What a device keeps when it is closed.
interface Kept {
  lists: Record<List, string>;
  seen: VaultSeen;
  profileKey: string | null;
}
const fresh = (seen?: VaultSeen): Kept => ({ lists: { members: "[]", friends: "[]", blocked: "[]" }, seen: seen ?? { of: "", n: 0, items: {} }, profileKey: null });

class Device {
  /// Each time the person would be told, and whether the newest came back.
  told: boolean[] = [];
  /// Each time all it knows of was found there.
  whole = 0;
  /// Whether the vault key is still the account's.
  current = true;
  /// Whether the person went on without what the home left out.
  anyway = false;
  /// What it says is missing, and what it gave up by itself.
  missing: string[] = [];
  alone: string[] = [];
  /// How many more items it saves before it stops, and whether the last one
  /// still arrives.
  stops: { after: number; arrives: boolean } | null = null;
  sync: VaultSync<List>;
  private reading: Promise<void> | null = null;
  private again = false;

  constructor(
    readonly home: Home,
    readonly name: string,
    public kept = fresh(),
  ) {
    this.sync = this.started();
  }

  private started() {
    return new VaultSync<List>({
      names: LISTS,
      read: () => this.home.list(),
      save: async (item, text, over, clear) => {
        if (this.stops) {
          if (this.stops.after === 0) throw new Stops();
          this.stops.after -= 1;
          if (this.stops.after === 0) {
            if (this.stops.arrives) await this.home.put(item, text, over, clear);
            throw new Stops();
          }
        }
        return this.home.put(item, text, over, clear);
      },
      merge: (_, a, b) => merge(a, b),
      own: (item) => this.kept.lists[item],
      take: async (item, merged) => void (this.kept.lists[item] = merged),
      kept: {
        identity: (held) => (held && held.identitySeed !== SEED ? null : { document: "", ...held, identitySeed: SEED }),
        profile: (held) => held ?? (this.kept.profileKey ? { key: this.kept.profileKey } : null),
      },
      me: () => ({ device: this.name, version: this.home.version, devices: this.home.devices }),
      seen: async () => this.kept.seen,
      keepSeen: async () => undefined,
      older: async (back) => void this.told.push(back),
      whole: async () => void (this.whole += 1),
      current: async () => this.current,
      anyway: () => this.anyway,
      changed: () => undefined,
      missing: (items) => void (this.missing = items),
      alone: async (item) => void this.alone.push(item),
      made: (item) => JSON.stringify(item === "profile" ? { key: "made anew" } : { v: 1, gone: true }),
    });
  }

  /// Closed and opened again with what it kept.
  restart() {
    this.stops = null;
    this.kept = JSON.parse(JSON.stringify(this.kept)) as Kept;
    this.sync = this.started();
  }
  /// As the app's: one at a time, and once more where asked meanwhile.
  read(): Promise<void> {
    if (this.reading) {
      this.again = true;
      return this.reading;
    }
    const reading = this.sync.readAll().then(() => undefined);
    this.reading = reading.finally(() => {
      this.reading = null;
      if (this.again) {
        this.again = false;
        void this.read();
      }
    });
    return this.reading;
  }
  async quiet() {
    while (this.reading) await this.reading;
    await this.sync.idle;
  }
  mark(item: List, id: string, present = true) {
    this.kept.lists[item] = wasm.mark_entry(this.kept.lists[item], "id", id, present, Date.now(), "{}");
    return this.sync.sync(item);
  }
  ids = (item: List) => (JSON.parse(this.kept.lists[item]) as { id: string }[]).map((e) => e.id).sort();
}

/// What a new device finds missing or older as it signs in: with `seen`,
/// linked by one that saw that.
async function missing(home: Home, seen?: VaultSeen): Promise<string[]> {
  const since = seen ?? { of: "", n: 0, items: {} };
  return olderIn(listingOf(await home.list(), since, { device: "new", version: home.version, devices: home.devices }));
}

/// An account whose vault has no counters and no index, as where its home
/// took none: it holds a friend, a blocked person, a member key and a profile.
function uncounted(...devices: string[]): Home {
  const home = new Home();
  home.devices = devices;
  const put = (item: string, value: unknown) => home.items.set(item, seal(item, JSON.stringify(value)));
  put("identity", { identitySeed: SEED, document: "the first", later: { kept: true } });
  put("profile", { key: "the profile's" });
  put("friends", [{ id: "fay", addedAt: 1 }]);
  put("blocked", [{ id: "mallory", addedAt: 1 }]);
  put("members", [{ id: "club", addedAt: 1, seed: "a member key" }]);
  return home;
}

/// A home with one device up to date, which has seen everything there.
async function settled(): Promise<{ home: Home; one: Device }> {
  const home = uncounted("one");
  const one = new Device(home, "one");
  await one.read();
  return { home, one };
}

test("a vault without counters gets one in each item and an index, says nothing, and a new device signs in", async () => {
  const { home, one } = await settled();
  for (const item of ["identity", "profile", ...LISTS]) {
    expect(counterOf(home.text(item)), item).toBeGreaterThan(0);
    expect(home.index().items[item], item).toBe(counterOf(home.text(item)));
  }
  expect(home.index().document).toBe(home.version);
  expect(JSON.parse(home.text("identity"))).toMatchObject({ identitySeed: SEED, document: "the first", later: { kept: true } });
  expect(one.told).toEqual([]);
  expect(await missing(home)).toEqual([]);
  // Nothing is left to do: the next reading saves nothing.
  const before = home.names();
  one.restart();
  await one.read();
  expect(home.names()).toEqual(before);
});

for (const arrives of [false, true]) {
  test(`a first run stopped after any of its saves (the last ${arrives ? "arrives" : "is lost"}) loses nothing, and the next start ends it without a word`, async () => {
    let stopped = 0;
    for (let after = 1; after < 20; after++) {
      const home = uncounted("one");
      const one = new Device(home, "one");
      one.stops = { after, arrives };
      await one.read();
      await one.quiet();
      if (one.stops.after === 0) stopped += 1;
      // As it is left, the seed opens and a new device can sign in.
      expect(JSON.parse(home.text("identity"))).toMatchObject({ identitySeed: SEED, document: "the first", later: { kept: true } });
      expect(await missing(home), `after ${after}`).toEqual([]);
      one.restart();
      await one.read();
      await one.quiet();
      expect(JSON.parse(home.text("identity"))).toMatchObject({ identitySeed: SEED, document: "the first", later: { kept: true } });
      expect(await missing(home)).toEqual([]);
      expect(one.told).toEqual([]);
      expect([one.ids("friends"), one.ids("blocked"), one.ids("members")]).toEqual([["fay"], ["mallory"], ["club"]]);
    }
    // Each save of a first run was the last one in turn.
    expect(stopped).toBeGreaterThanOrEqual(6);
  });
}

test("an identity of another seed is never written over", async () => {
  const home = uncounted("one");
  home.items.set("identity", seal("identity", JSON.stringify({ identitySeed: "another" })));
  const one = new Device(home, "one");
  await one.read();
  expect(JSON.parse(home.text("identity"))).toEqual({ identitySeed: "another" });
});

for (const restarted of [false, true]) {
  test(`a device in use given an older list puts the newer one back and says so once${restarted ? ", after a restart too" : ""}`, async () => {
    const { home, one } = await settled();
    const before = home.items.get("blocked")!;
    await one.mark("blocked", "trudy");
    await one.quiet();
    const newer = counterOf(home.text("blocked"));
    if (restarted) one.restart();
    home.items.set("blocked", before);
    await one.read();
    expect(home.ids("blocked")).toEqual(["mallory", "trudy"]);
    expect(counterOf(home.text("blocked"))).toBeGreaterThan(newer);
    expect(one.told).toEqual([true]);
    await one.read();
    expect(one.told).toEqual([true]);
  });
}

test("a list, the profile or the identity left out is put back by a device that has it", async () => {
  for (const item of ["members", "identity", "profile"]) {
    const { home, one } = await settled();
    one.kept.profileKey = "the profile's";
    const had = home.text(item);
    home.items.delete(item);
    expect(await missing(home)).toEqual([item]);
    one.restart();
    await one.read();
    expect(one.told, item).toEqual([true]);
    expect(await missing(home)).toEqual([]);
    if (item === "identity") expect(JSON.parse(home.text(item)).identitySeed).toBe(SEED);
    else expect(home.text(item).replace(/"n":\d+/, "")).toBe(had.replace(/"n":\d+/, ""));
  }
});

test("a home that gives an older list and takes no newer one is told of", async () => {
  const { home, one } = await settled();
  const before = home.items.get("blocked")!;
  await one.mark("blocked", "trudy");
  await one.quiet();
  home.items.set("blocked", before);
  const { put } = home;
  home.put = async (item, ...rest) => (item === "blocked" ? null : put.call(home, item, ...rest));
  await one.read();
  expect(one.told).toEqual([false]);
  expect(one.ids("blocked")).toEqual(["mallory", "trudy"]);
});

test("a list the home goes on giving as it was, though another device saved it since, is told of", async () => {
  const { home, one } = await settled();
  home.join("two");
  const two = new Device(home, "two");
  await two.read();
  await one.read();
  const before = home.items.get("blocked")!;
  await two.mark("blocked", "trudy");
  await two.quiet();
  // The same copy this device already has, beside an index that names a later.
  home.items.set("blocked", before);
  await one.read();
  expect(one.told).toEqual([false]);
  await two.read();
  expect(home.ids("blocked")).toEqual(["mallory", "trudy"]);
});

test("a new device finds what is older, left out, or without a counter, and the index left out", async () => {
  const { home, one } = await settled();
  const unmarked = seal("blocked", JSON.stringify([{ id: "mallory", addedAt: 1 }]));
  const before = home.copy();
  await one.mark("blocked", "trudy");
  await one.quiet();
  const newest = home.copy();
  const linked = JSON.parse(JSON.stringify(one.kept.seen)) as VaultSeen;

  home.items.set("blocked", before.get("blocked")!);
  expect(await missing(home)).toEqual(["blocked"]);
  home.items.set("blocked", unmarked);
  expect(await missing(home)).toEqual(["blocked"]);
  home.items = new Map(newest);
  home.items.delete("members");
  expect(await missing(home)).toEqual(["members"]);
  home.items = new Map(newest);
  home.items.delete("index");
  expect(await missing(home)).toEqual(["index"]);
  // A whole older vault is found by a device that another one linked.
  home.items = new Map(before);
  expect(await missing(home)).toEqual([]);
  expect(await missing(home, linked)).toEqual(["blocked"]);
  home.items = uncounted().items;
  expect(await missing(home, linked)).toEqual(["index"]);
});

test("after a restore each device in use puts the newer lists back, says so, and a new one signs in", async () => {
  const { home, one } = await settled();
  home.join("two");
  const two = new Device(home, "two");
  await two.read();
  await one.read();
  const backup = home.copy();
  await one.mark("friends", "gus");
  await two.mark("blocked", "trudy");
  await one.read();
  await two.read();
  await one.quiet();
  await two.quiet();
  home.items = new Map(backup);
  one.restart();
  expect(await missing(home)).toEqual([]);
  await one.read();
  await two.read();
  await one.quiet();
  expect(home.ids("friends")).toEqual(["fay", "gus"]);
  expect(home.ids("blocked")).toEqual(["mallory", "trudy"]);
  expect(one.told.length).toBeGreaterThan(0);
  expect(await missing(home)).toEqual([]);
});

test("an item this app doesn't know is counted in the index, and one the home left out is found by a new device alone", async () => {
  const { home, one } = await settled();
  const item = "device-key/00ff";
  home.items.set(item, seal(item, withCounter(JSON.stringify({ key: "sealed" }), 4)));
  await one.read();
  expect(home.index().items[item]).toBe(4);
  const linked = JSON.parse(JSON.stringify(one.kept.seen)) as VaultSeen;
  home.items.delete(item);
  expect(await missing(home)).toEqual([item]);
  expect(await missing(home, linked)).toEqual([item]);
  const listing = listingOf(await home.list(), linked, null);
  expect(lostFrom(listing, (i) => i !== item, () => false)).toEqual([item]);
  await one.read();
  // This device can't put it back, so it says nothing of having done so.
  expect(one.told).toEqual([]);
});

/// What a device that holds everything but the vault's keys to it would lose
/// if it changed the account's keys now, going by the vault as it is.
const losing = async (device: Device) => lostFrom((await device.sync.list())!, () => true, (i) => (LISTS as string[]).includes(i));

/// Two devices, of which `two` knows that a newer copy of the blocked people
/// exists than the one it holds and the home gives.
async function withheld(): Promise<{ home: Home; one: Device; two: Device; before: Piece[] }> {
  const { home, one } = await settled();
  home.join("two");
  const two = new Device(home, "two");
  await two.read();
  await one.read();
  const before = home.items.get("blocked")!;
  await one.mark("blocked", "trudy");
  await one.quiet();
  home.items.set("blocked", before);
  return { home, one, two, before };
}

test("a device that saves a list without the newest copy says so in the index, and that copy counts as lost until a device that has it is back", async () => {
  const { home, one, two } = await withheld();
  expect(await losing(two)).toEqual(["blocked"]);
  // It gives its own copy a counter past the one it couldn't get.
  await two.read();
  await two.quiet();
  expect(two.told).toEqual([false]);
  expect(home.ids("blocked")).toEqual(["mallory"]);
  for (let again = 0; again < 2; again++) {
    expect(await losing(two)).toEqual(["blocked"]);
    expect(two.sync.hasNewest("blocked")).toBe(false);
    expect(await missing(home)).toEqual(["blocked"]);
    two.restart();
    await two.read();
    await two.quiet();
  }
  expect(two.whole).toBe(1);

  await one.read();
  await one.quiet();
  expect(home.ids("blocked")).toEqual(["mallory", "trudy"]);
  expect(await missing(home)).toEqual([]);
  await two.read();
  await two.quiet();
  expect(two.ids("blocked")).toEqual(["mallory", "trudy"]);
  expect(await losing(two)).toEqual([]);
  expect(two.sync.hasNewest("blocked")).toBe(true);
  expect(two.whole).toBeGreaterThan(1);
});

test("a device doesn't take a list for the newest while it can't read the vault", async () => {
  const { home, one } = await settled();
  const two = new Device(home, "two");
  const { list } = home;
  home.list = async () => Promise.reject(new Stops());
  await two.sync.sync("members");
  expect(two.sync.hasNewest("members")).toBe(false);
  home.list = list;
  await two.read();
  expect(two.sync.hasNewest("members")).toBe(true);
  home.list = async () => Promise.reject(new Stops());
  await one.sync.sync("members");
  expect(one.sync.hasNewest("members")).toBe(false);
});

test("with the index left out too, what a device knows to be missing stays known", async () => {
  const { home, one, two, before } = await withheld();
  const index = home.items.get("index")!;
  // It learns of the newer copy from the index, and is given neither again.
  home.put = async () => null;
  await two.read();
  delete (home as Partial<Home>).put;
  home.items.delete("index");
  home.items.set("blocked", before);
  expect(await losing(two)).toEqual(["blocked", "index"]);
  await two.read();
  await two.quiet();
  expect(await losing(two)).toEqual(["blocked"]);
  expect(await missing(home)).toEqual(["blocked"]);
  await one.read();
  await one.quiet();
  await two.read();
  await two.quiet();
  expect(await losing(two)).toEqual([]);
  expect(await missing(home)).toEqual([]);
  // An index from before the last it saw is one left out.
  home.items.set("index", index);
  expect(await losing(two)).toContain("index");
});

test("a list left out that this device never got counts as lost, whatever it saves in its place", async () => {
  const { home, one } = await settled();
  const linked = JSON.parse(JSON.stringify(one.kept.seen)) as VaultSeen;
  home.items.delete("members");
  // Linked by one that saw the list, which it doesn't hold yet.
  const two = new Device(home, "two", fresh({ ...linked, lacks: lacksAll(linked) }));
  home.join("two");
  await two.read();
  await two.quiet();
  expect(await losing(two)).toEqual(["members"]);
  expect(two.sync.hasNewest("members")).toBe(false);
  expect(two.sync.hasNewest("friends")).toBe(true);
  await one.read();
  await one.quiet();
  await two.read();
  await two.quiet();
  expect(two.ids("members")).toEqual(["club"]);
  expect(await losing(two)).toEqual([]);
});

test("an item that doesn't open is as one left out, and a device that has it saves over it", async () => {
  for (const item of ["blocked", "profile", "identity", "index"]) {
    for (const what of ["not sealed", "another piece's"]) {
      const { home, one } = await settled();
      one.kept.profileKey = "the profile's";
      const bad = what === "not sealed" ? junk() : [{ name: home.items.get(item)![0].name, sealed: home.items.get(item === "blocked" ? "friends" : "blocked")![0].sealed }];
      home.items.set(item, bad);
      expect(await missing(home), `${item}, ${what}`).toEqual([item]);
      await one.read();
      await one.quiet();
      expect(one.told, `${item}, ${what}`).toEqual([true]);
      expect(await missing(home)).toEqual([]);
      // With all there again, what doesn't open goes.
      await one.read();
      await one.quiet();
      expect((await home.list()).unopened).toEqual([]);
      if (item === "blocked") expect(home.ids("blocked")).toEqual(["mallory"]);
      if (item === "identity") expect(JSON.parse(home.text("identity")).identitySeed).toBe(SEED);
    }
  }
});

test("a list that doesn't open is saved over by a device without the newest copy only once the person goes on without it", async () => {
  const { home, one } = await settled();
  const linked = JSON.parse(JSON.stringify(one.kept.seen)) as VaultSeen;
  home.join("two");
  const two = new Device(home, "two", fresh({ ...linked, lacks: lacksAll(linked) }));
  const held = home.items.get("friends")!;
  const bad = junk();
  home.items.set("friends", bad);
  expect(await two.mark("friends", "gus")).toBe(false);
  await two.read();
  await two.quiet();
  expect(two.told).toContain(false);
  expect(home.items.get("friends")).toEqual(bad);
  expect(await losing(two)).toContain("friends");
  // One bad answer: what was there is merged.
  const good = home.copy().set("friends", held);
  const without = home.items;
  home.items = good;
  await two.read();
  await two.quiet();
  expect(home.ids("friends")).toEqual(["fay", "gus"]);
  // For good, with no device left that has it.
  home.items = without;
  const three = new Device(home, "three", fresh({ ...linked, lacks: lacksAll(linked) }));
  three.anyway = true;
  await three.mark("friends", "hal");
  await three.quiet();
  expect(home.ids("friends")).toEqual(["hal"]);
  expect(await missing(home)).toContain("friends");
});

test("a device whose vault key is no longer the account's writes nothing", async () => {
  const { home, one } = await settled();
  const other = wasm.vault_key();
  for (const item of home.items.keys()) home.items.set(item, seal(item, "[]", other));
  const before = home.copy();
  one.current = false;
  await one.mark("blocked", "trudy");
  await one.read();
  await one.quiet();
  expect(home.items).toEqual(before);
  expect(one.told).toEqual([]);
});

test("what a later app adds to the index stays through every save", async () => {
  const { home, one, two } = await withheld();
  const put = (value: object) => home.items.set("index", seal("index", JSON.stringify({ ...home.index(), ...value })));
  // `apps` and `times`, which 0.17.2 writes there, go.
  put({ later: { kept: [1] }, apps: { one: 1, two: 1 }, times: { blocked: 5 } });
  await two.read();
  await two.quiet();
  expect(home.index()).toMatchObject({ later: { kept: [1] }, short: { blocked: [[expect.any(Number), expect.any(Number)]] } });
  await one.read();
  await one.mark("friends", "gus");
  await one.quiet();
  expect(home.index()).toMatchObject({ later: { kept: [1] } });
  expect(JSON.parse(home.text("index"))).not.toHaveProperty("apps");
  expect(JSON.parse(home.text("index"))).not.toHaveProperty("times");
  const made = wholeVault({ blocked: "[]" }, { version: 7 }, undefined, {}, home.index());
  expect(indexOf(made.index)).toMatchObject({ later: { kept: [1] }, items: { blocked: 1 } });
});

test("a counter at the end of the numbers stays there, and saving ends", async () => {
  const { home, one } = await settled();
  const end = Number.MAX_SAFE_INTEGER;
  home.items.set("index", seal("index", JSON.stringify({ ...home.index(), items: { ...home.index().items, blocked: end } })));
  home.items.set("blocked", seal("blocked", JSON.stringify([{ id: "mallory", addedAt: 1 }])));
  await one.read();
  await one.quiet();
  expect(counterOf(home.text("blocked"))).toBe(end);
  const before = home.copy();
  await one.read();
  await one.quiet();
  expect(home.items).toEqual(before);
});

test("without the account's document as it was when the lists were counted, a new device goes on with nothing", async () => {
  const { home } = await settled();
  const [items, { version, devices }] = [await home.list(), home];
  const seen = { of: "", n: 0, items: {} };
  const given = (me: { device: string; version: number; devices: string[] } | null) => olderIn(listingOf(items, seen, me));
  expect(given({ device: "new", version, devices })).toEqual([]);
  expect(given({ device: "new", version: version - 1, devices: [...devices, "removed since"] })).toEqual(["document"]);
  expect(given(null)).toEqual(["document"]);
  // A vault without an index has no such count.
  expect(olderIn(listingOf(await uncounted("one").list(), seen, null))).toEqual([]);
});

for (const how of ["left out", "that doesn't open", "given older"] as const) {
  test(`a list ${how} that no device has any more is given up on a device in use, and one that turns up with it later adds it`, async () => {
    const { home, one, two } = await withheld();
    if (how === "left out") home.items.delete("blocked");
    if (how === "that doesn't open") home.items.set("blocked", junk());
    await two.read();
    await two.quiet();
    expect(two.missing).toEqual(["blocked"]);
    expect(await missing(home)).toEqual(["blocked"]);
    const told = two.told.length;

    // One that doesn't open stays missing where the home doesn't take the
    // save, as one that has the newer copy wouldn't. The others were saved, as
    // the device has them, by the reading.
    const saves = how === "that doesn't open";
    const { put } = home;
    for (const refuses of [async () => null, async () => Promise.reject(new Stops())]) {
      home.put = refuses;
      expect(await two.sync.settle("blocked")).toBe(!saves);
      await two.quiet();
    }
    home.put = put;
    if (saves) expect(await losing(two)).toEqual(["blocked"]);

    expect(await two.sync.settle("blocked")).toBe(true);
    await two.quiet();
    expect(two.missing).toEqual([]);
    expect(two.told.length).toBe(told);
    expect(two.sync.hasNewest("blocked")).toBe(true);
    expect(await losing(two)).toEqual([]);
    expect(await missing(home)).toEqual([]);
    expect(home.ids("blocked")).toEqual(["mallory"]);
    // Also after a restart, and for a device that comes to the account now.
    two.restart();
    home.join("three");
    const three = new Device(home, "three");
    for (const device of [two, three]) {
      await device.read();
      await device.quiet();
      expect(device.missing).toEqual([]);
    }

    await one.read();
    await one.quiet();
    expect(home.ids("blocked")).toEqual(["mallory", "trudy"]);
    await two.read();
    expect(two.ids("blocked")).toEqual(["mallory", "trudy"]);
    expect(await missing(home)).toEqual([]);
  });
}

test("an item that is no list and that no device has any more is given up too", async () => {
  const { home, one } = await settled();
  const later = "from-a-later-app";
  home.items.set(later, seal(later, withCounter("{}", 4)));
  await one.read();
  await one.quiet();
  home.join("two");
  await one.read();
  await one.quiet();
  home.items.delete("profile");
  home.items.set(later, junk());
  await one.read();
  await one.quiet();
  expect(one.missing.sort()).toEqual([later, "profile"]);
  expect((await missing(home)).sort()).toEqual([later, "profile"]);
  for (const item of one.missing.slice()) expect(await one.sync.settle(item)).toBe(true);
  await one.quiet();
  expect(one.missing).toEqual([]);
  expect(await missing(home)).toEqual([]);
  expect(JSON.parse(home.text("profile"))).toMatchObject({ key: "made anew" });
  expect(JSON.parse(home.text(later))).toMatchObject({ v: 1, gone: true });
});

test("what is missing is given up without a word from the person only where no other device is on the account", async () => {
  for (const alone of [false, true]) {
    const { home, two } = await withheld();
    if (alone) home.leave("one");
    await two.read();
    await two.quiet();
    expect(two.missing).toEqual(alone ? [] : ["blocked"]);
    expect(two.alone).toEqual(alone ? ["blocked"] : []);
    expect(await missing(home)).toEqual(alone ? [] : ["blocked"]);
  }
  // A home that takes nothing isn't asked again and again.
  const { home, one } = await settled();
  const later = "from-a-later-app";
  home.items.set(later, seal(later, withCounter("{}", 4)));
  await one.read();
  await one.quiet();
  home.items.delete(later);
  const { put } = home;
  let tries = 0;
  home.put = async (item, ...rest) => {
    if (item !== later) return put.call(home, item, ...rest);
    tries += 1;
    if (tries > 50) throw new Stops();
    return null;
  };
  for (let again = 0; again < 5; again++) {
    await one.read();
    await one.quiet();
  }
  expect(one.alone).toEqual([]);
  expect(one.missing).toEqual([later]);
  expect(tries).toBeLessThan(10);
});

test("devices that each hold a part of a list that doesn't open put it back between them", async () => {
  const { home, one } = await settled();
  home.join("two");
  const two = new Device(home, "two");
  await two.read();
  await one.read();
  // Each saves over a copy the home then takes back.
  const before = home.items.get("blocked")!;
  await one.mark("blocked", "trudy");
  await one.quiet();
  home.items.set("blocked", before);
  await two.mark("blocked", "oscar");
  await two.quiet();
  home.items.set("blocked", junk());
  expect(home.index().short).toMatchObject({ blocked: expect.any(Array) });
  for (const device of [one, two, one]) {
    await device.read();
    await device.quiet();
  }
  expect(home.ids("blocked")).toEqual(["mallory", "oscar", "trudy"]);
  expect(await missing(home)).toEqual([]);
  expect(home.index().shut).toEqual({});

  // What was noted of an earlier copy says nothing of the next.
  await two.read();
  home.join("three");
  const three = new Device(home, "three");
  await three.read();
  await three.quiet();
  await one.mark("blocked", "ivan");
  await one.quiet();
  const index = home.index();
  const noted = { ...index, shut: { blocked: { n: index.items.blocked - 1, lacks: [[1, 1]] } } };
  home.items.set("index", seal("index", JSON.stringify(noted)));
  const bad = junk();
  home.items.set("blocked", bad);
  await three.read();
  await three.quiet();
  expect(home.items.get("blocked")).toEqual(bad);
  expect(await losing(three)).toEqual(["blocked"]);
});

test("a vault made anew goes on from the counters seen", async () => {
  const made = wholeVault({ blocked: "[]", identity: "{}" }, { version: 7 }, { n: 9, items: { blocked: 5 } }, { "device-key/a": 3 });
  expect(counterOf(made.blocked)).toBe(6);
  expect(counterOf(made.identity)).toBe(1);
  expect(indexOf(made.index)).toMatchObject({ n: 10, items: { blocked: 6, identity: 1, "device-key/a": 3 }, document: 7 });
});

/// Has devices save `each` times at once in a slow home, each reading again
/// whenever it is told, and waits until none has anything left to do.
async function atOnce(home: Home, devices: Device[], work: (() => Promise<unknown>)[]) {
  home.slow = 3;
  home.saved = devices.map((d) => () => void d.read());
  await Promise.all(work.map((w) => w()));
  for (let quiet = 0, before = ""; quiet < 3; ) {
    for (const d of devices) await d.quiet();
    await wait(8);
    const now = home.names().join();
    quiet = now === before ? quiet + 1 : 0;
    before = now;
  }
  home.slow = 0;
  home.saved = [];
  for (const d of devices) {
    await d.read();
    await d.quiet();
  }
}
const names = (who: string, n: number) => Array.from({ length: n }, (_, i) => `${who}${i}`);
const saving = (mark: (item: List, id: string) => Promise<unknown>, who: string, n: number) => async () => {
  for (const id of names(who, n)) {
    await wait(Math.random() * 6);
    // Not waited for, as the app doesn't.
    void mark(Math.random() < 0.5 ? "blocked" : "friends", id);
  }
  await wait(10);
};
const all = (home: Home) => [...home.ids("blocked"), ...home.ids("friends")].sort();

/// Whole numbers below `n`, the same for the same seed.
function dice(seed: number) {
  let at = seed + 1;
  return (n: number) => {
    at = (at * 48271) % 2147483647;
    return at % n;
  };
}
const RUNS = Number(process.env.VAULT_RUNS ?? 40);

test("whatever devices do, one after another, nothing is lost and no one is warned or stopped", async () => {
  test.setTimeout(30_000 + RUNS * 500);
  for (let run = 0; run < RUNS; run++) {
    const roll = dice(run);
    const { home, one } = await settled();
    const devices = [one];
    const marked = new Set(["fay", "mallory"]);
    for (let step = 0; step < 40; step++) {
      const device = devices[roll(devices.length)];
      const id = `${run}-${step}`;
      const item = (["blocked", "friends"] as const)[roll(2)];
      const what = roll(10);
      if (what < 4) {
        await device.mark(item, id);
        marked.add(id);
      } else if (what < 7) await device.read();
      else if (what === 7 && devices.length < 4) {
        home.join(`new${step}`);
        devices.push(new Device(home, `new${step}`));
        await devices[devices.length - 1].read();
      } else device.restart();
      await device.quiet();
      expect(await missing(home), `run ${run}, step ${step}`).toEqual([]);
    }
    for (const again of [1, 2]) {
      for (const device of devices) {
        await device.read();
        await device.quiet();
        expect(device.told, `run ${run}, ${device.name}, reading ${again}`).toEqual([]);
      }
    }
    expect(all(home), `run ${run}`).toEqual([...marked].sort());
  }
});

test("whatever a home holds back while devices save, each knows what it lacks, and all is whole once the home gives everything", async () => {
  test.setTimeout(30_000 + RUNS * 500);
  let lacking = 0;
  for (let run = 0; run < RUNS; run++) {
    const roll = dice(run);
    const { home, one } = await settled();
    const devices = [one];
    const marked = { blocked: new Set(["mallory"]), friends: new Set(["fay"]) };
    const before: [string, Piece[]][] = [];
    /// What was ever in the home: one a device couldn't save there yet is
    /// known to it alone.
    const there = { blocked: new Set(["mallory"]), friends: new Set(["fay"]) };
    const opens = (item: string) => open(home.items.get(item) ?? []).items.length > 0;
    home.saved.push(() => {
      before.push(...home.items);
      for (const list of ["blocked", "friends"] as const) if (opens(list)) for (const id of home.ids(list)) there[list].add(id);
    });
    for (let step = 0; step < 40; step++) {
      const device = devices[roll(devices.length)];
      const id = `${run}-${step}`;
      const item = (["blocked", "friends"] as const)[roll(2)];
      const what = roll(11);
      if (what < 3) {
        await device.mark(item, id);
        marked[item].add(id);
      } else if (what < 6) await device.read();
      else if (what === 6 && devices.length < 4) {
        home.join(`new${step}`);
        devices.push(new Device(home, `new${step}`));
      } else if (what === 7) home.items.delete(item);
      else if (what === 8) {
        const copies = before.filter(([of]) => of === item);
        if (copies.length > 0) home.items.set(item, copies[roll(copies.length)][1]);
      } else if (what === 9 && home.items.has(item)) {
        home.items.set(item, junk());
      } else device.restart();
      await device.quiet();
      for (const d of devices) {
        const lost = await losing(d);
        for (const list of ["blocked", "friends"] as const) {
          const held = new Set([...d.ids(list), ...(opens(list) ? home.ids(list) : [])]);
          if ([...there[list]].every((i) => held.has(i))) continue;
          lacking += 1;
          expect(lost, `run ${run}, step ${step}, ${d.name}`).toContain(list);
        }
      }
    }
    for (let again = 0; again < 2; again++) {
      for (const device of devices) {
        await device.read();
        await device.quiet();
      }
    }
    for (const list of ["blocked", "friends"] as const) expect(home.ids(list), `run ${run}`).toEqual([...marked[list]].sort());
    expect(await missing(home), `run ${run}`).toEqual([]);
    for (const device of devices) expect(await losing(device), `run ${run}, ${device.name}`).toEqual([]);
  }
  expect(lacking).toBeGreaterThan(RUNS);
});

test("two devices saving 20 times each at once say nothing and lose nothing", async () => {
  const { home, one } = await settled();
  home.join("two");
  const two = new Device(home, "two");
  await atOnce(home, [one, two], [saving((i, id) => one.mark(i, id), "a", 20), saving((i, id) => two.mark(i, id), "b", 20)]);
  expect(all(home)).toEqual(["fay", "mallory", ...names("a", 20), ...names("b", 20)].sort());
  expect([...one.told, ...two.told]).toEqual([]);
  expect(await missing(home, one.kept.seen)).toEqual([]);
  expect(await missing(home, two.kept.seen)).toEqual([]);
});

for (const failure of ["gone", "conflict"] as const) {
  test(`a list that couldn't be saved (${failure}) is saved at the next reading, though the vault didn't change`, async () => {
    const { home, one } = await settled();
    const { put } = home;
    home.put = failure === "gone" ? () => Promise.reject(new TypeError("fetch failed")) : async () => null;
    expect(await one.mark("blocked", "trudy")).toBe(false);
    home.put = put;
    await one.read();
    await one.quiet();
    expect(home.ids("blocked")).toEqual(["mallory", "trudy"]);
    expect(one.told).toEqual([]);
  });
}

test("vault pieces are all of one size, and a list of which one is missing, old, or in another's place counts as one that doesn't open", async () => {
  const long = (of: string) => JSON.stringify(Array.from({ length: 1400 }, (_, i) => ({ id: `${of}${String(i).padStart(4, "0")}`, addedAt: 1 })));
  const older = seal("friends", withCounter(long("o"), 90));
  for (const [what, spoil] of [
    ["missing", (p: Piece[]) => p.slice(1)],
    ["of the copy before", (p: Piece[]) => [older[0], ...p.slice(1)]],
    ["under another's name", (p: Piece[]) => [{ ...p[0], sealed: p[1].sealed }, ...p.slice(1)]],
    ["of another account", (p: Piece[]) => [...seal("friends", withCounter(long("n"), 91), wasm.vault_key()).slice(0, 1), ...p.slice(1)]],
  ] as [string, (p: Piece[]) => Piece[]][]) {
    const { home, one } = await settled();
    const whole = seal("friends", withCounter(long("n"), 91));
    expect(whole.length).toBeGreaterThan(2);
    home.items.set("friends", whole);
    await one.read();
    await one.quiet();
    expect(new Set([...home.items.values()].flat().map((p) => p.sealed.length)).size).toBe(1);
    expect(await missing(home)).toEqual([]);
    home.items.set("friends", spoil(home.items.get("friends")!));
    expect(await missing(home), what).toEqual(["friends"]);
    for (let again = 0; again < 2; again++) {
      await one.read();
      await one.quiet();
    }
    expect(one.told, what).toEqual([true]);
    expect(home.ids("friends").length, what).toBe(1401);
    expect(await missing(home), what).toEqual([]);
    expect((await home.list()).unopened, what).toEqual([]);
  }
});

test("vault pieces a device has aren't asked for again, unless the home no longer goes by the same versions", async () => {
  const [a, b, c] = [seal("friends", "[]")[0], seal("blocked", "[]")[0], seal("members", "[]")[0]];
  const asked: number[] = [];
  let pieces: GivenVault["pieces"] = [a, b];
  const ask = async (after: number): Promise<GivenVault> => {
    asked.push(after);
    return { version: after + 1, pieces: after ? pieces : pieces.map((p) => [a, b, c].find((o) => o.name === p.name)!), wraps: {} };
  };
  const first = (await readPieces(ask, null))!;
  pieces = [{ name: b.name }, c];
  const next = (await readPieces(ask, first))!;
  expect(next.pieces).toEqual([b, c]);
  expect(asked).toEqual([0, 1]);
  // One it is said to have, and hasn't.
  pieces = [{ name: a.name }, { name: c.name }];
  expect((await readPieces(ask, next))!.pieces).toEqual([a, c]);
  expect(asked).toEqual([0, 1, 2, 0]);

  const change = { base: 2, put: [a], drop: [b.name] };
  expect(changedVault(next, change, 3)).toMatchObject({ version: 3, pieces: [c, a] });
  // Another change came between.
  expect(changedVault(next, change, 4)).toBe(null);
});

test("a change of vault pieces is made again with the same ones after another item's, and not after the same item's", async () => {
  const home = new Home();
  home.items.set("friends", seal("friends", "[]"));
  const over = home.names();
  const sent: string[][] = [];
  let key = KEY;
  const from: PieceHome = {
    vault: async () => ({ version: 0, pieces: home.items.get("friends")!, wraps: {} }),
    read: () => home.vault(),
    open: (v) => open(v.pieces),
    key: () => key,
    seal,
    change: async ({ base, put }) => (sent.push(put.map((p) => p.name)), base === 0 ? null : 2),
  };
  const saved = await replaceItem(from, "friends", '[{"n":1}]', over);
  expect(saved?.text).toBe('[{"n":1}]');
  expect(sent).toEqual([saved!.pieces, saved!.pieces]);
  // Sealed anew where the reading brought another vault key.
  sent.length = 0;
  from.read = () => ((key = "another"), home.vault());
  const anew = await replaceItem(from, "friends", '[{"n":1}]', over);
  expect(sent[1]).toEqual(anew!.pieces);
  expect(sent[0]).not.toEqual(sent[1]);
  from.read = async () => ({ version: 1, pieces: seal("friends", '[{"n":5}]'), wraps: {} });
  expect(await replaceItem(from, "friends", '[{"n":1}]', over)).toBe(null);
});
