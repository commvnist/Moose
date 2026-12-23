// Keeping the lists in the vault, between devices of one account that save
// at once, stop halfway, or run an app that knows no counters, and a home
// that gives back what it had before. The seal and the merging are the app's
// own; the home is one in memory.

import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { counterOf, indexOf, lacksAll, listingOf, lostFrom, olderIn, VaultSync, withCounter, wholeVault, type VaultItem, type VaultSeen } from "../src/vault";
import { watchConsole } from "./console";

watchConsole();

interface Core {
  initSync(input: { module: Buffer }): unknown;
  vault_key(): string;
  vault_seal(key: string, item: string, text: Uint8Array): string;
  vault_open(key: string, item: string, sealed: string): Uint8Array;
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

const seal = (item: string, text: string) => wasm.vault_seal(KEY, item, new TextEncoder().encode(text));
const open = (item: string, sealed: string) => new TextDecoder().decode(wasm.vault_open(KEY, item, sealed));

type List = "members" | "friends" | "blocked";
const LISTS: List[] = ["members", "friends", "blocked"];
const merge = (a: string, b: string) => wasm.merge_entries(a, b, "id");
const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));

/// Thrown where a device stops.
class Stops extends Error {
  stack = undefined;
}

class Home {
  items = new Map<string, VaultItem>();
  version = 1;
  devices: string[] = [];
  /// How long an answer may take, each way.
  slow = 0;
  /// Told of each item saved.
  saved: (() => void)[] = [];

  private lag = () => (this.slow ? wait(Math.random() * this.slow) : Promise.resolve());
  async list(): Promise<VaultItem[]> {
    await this.lag();
    const items = [...this.items.values()];
    await this.lag();
    return items;
  }
  async put(item: string, ciphertext: string, over: number): Promise<VaultItem | null> {
    await this.lag();
    const taken = (this.items.get(item)?.version ?? 0) === over;
    const next = { item, ciphertext, version: over + 1 };
    if (taken) {
      this.items.set(item, next);
      for (const tell of this.saved) tell();
    }
    await this.lag();
    return taken ? next : null;
  }
  join(device: string) {
    this.devices = [...this.devices, device];
    this.version += 1;
  }
  leave(device: string) {
    this.devices = this.devices.filter((d) => d !== device);
    this.version += 1;
  }
  text = (item: string) => open(item, this.items.get(item)!.ciphertext);
  ids = (item: string) => (JSON.parse(this.text(item)) as { id?: string }[]).flatMap((e) => e.id ?? []).sort();
  index = () => indexOf(this.text("index"))!;
  copy = () => new Map(this.items);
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
      save: async (item, text, over) => {
        if (this.stops) {
          if (this.stops.after === 0) throw new Stops();
          this.stops.after -= 1;
          if (this.stops.after === 0) {
            if (this.stops.arrives) await this.home.put(item, seal(item, text), over);
            throw new Stops();
          }
        }
        return this.home.put(item, seal(item, text), over);
      },
      open,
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

/// An app up to 0.9.x: it merges and saves, and knows no counters.
class OldDevice {
  lists: Record<List, string> = { members: "[]", friends: "[]", blocked: "[]" };
  constructor(readonly home: Home) {}
  async sync(item: List) {
    for (let attempt = 0; attempt < 3; attempt++) {
      const current = (await this.home.list()).find((i) => i.item === item);
      const remote = current ? open(item, current.ciphertext) : "[]";
      this.lists[item] = merge(this.lists[item], remote);
      if (this.lists[item] === merge(remote, "[]")) return;
      if (await this.home.put(item, seal(item, this.lists[item]), current?.version ?? 0)) return;
    }
  }
  mark(item: List, id: string) {
    this.lists[item] = wasm.mark_entry(this.lists[item], "id", id, true, Date.now(), "{}");
    return this.sync(item);
  }
}

/// What a new device finds missing or older as it signs in: with `seen`,
/// linked by one that saw that.
async function missing(home: Home, seen?: VaultSeen): Promise<string[]> {
  const since = seen ?? { of: "", n: 0, items: {} };
  return olderIn(listingOf(await home.list(), open, since, { device: "new", version: home.version, devices: home.devices }));
}

/// An account made with an app up to 0.9.x, whose vault holds a friend, a
/// blocked person, a member key and a profile.
function oldHome(...devices: string[]): Home {
  const home = new Home();
  home.devices = devices;
  const put = (item: string, value: unknown) => home.items.set(item, { item, ciphertext: seal(item, JSON.stringify(value)), version: 3 });
  put("identity", { identitySeed: SEED, document: "the first", changedAt: 5, later: { kept: true } });
  put("profile", { key: "the profile's" });
  put("friends", [{ id: "fay", addedAt: 1 }]);
  put("blocked", [{ id: "mallory", addedAt: 1 }]);
  put("members", [{ id: "club", addedAt: 1, seed: "a member key" }]);
  put("wrap/password", "not to be opened");
  return home;
}

/// A home with one device up to date, which has seen everything there.
async function settled(): Promise<{ home: Home; one: Device }> {
  const home = oldHome("one");
  const one = new Device(home, "one");
  await one.read();
  return { home, one };
}

test("an account from an earlier app gets a counter in each item and an index, says nothing, and a new device signs in", async () => {
  const { home, one } = await settled();
  for (const item of ["identity", "profile", ...LISTS]) {
    expect(counterOf(home.text(item)), item).toBeGreaterThan(0);
    expect(home.index().items[item], item).toBe(counterOf(home.text(item)));
  }
  expect(home.index().apps).toEqual({ one: 1 });
  expect(JSON.parse(home.text("identity"))).toMatchObject({ identitySeed: SEED, document: "the first", changedAt: 5, later: { kept: true } });
  expect(one.told).toEqual([]);
  expect(await missing(home)).toEqual([]);
  // Nothing is left to do: the next reading saves nothing.
  const before = [...home.items.values()].map((i) => i.version);
  one.restart();
  await one.read();
  expect([...home.items.values()].map((i) => i.version)).toEqual(before);
});

for (const arrives of [false, true]) {
  test(`a first run stopped after any of its saves (the last ${arrives ? "arrives" : "is lost"}) loses nothing, and the next start ends it without a word`, async () => {
    let stopped = 0;
    for (let after = 1; after < 20; after++) {
      const home = oldHome("one");
      const one = new Device(home, "one");
      one.stops = { after, arrives };
      await one.read();
      await one.quiet();
      if (one.stops.after === 0) stopped += 1;
      // As it is left, the seed opens and a new device can sign in.
      expect(JSON.parse(home.text("identity"))).toMatchObject({ identitySeed: SEED, document: "the first", changedAt: 5, later: { kept: true } });
      expect(await missing(home), `after ${after}`).toEqual([]);
      one.restart();
      await one.read();
      await one.quiet();
      expect(JSON.parse(home.text("identity"))).toMatchObject({ identitySeed: SEED, document: "the first", changedAt: 5, later: { kept: true } });
      expect(home.index().apps).toEqual({ one: 1 });
      expect(await missing(home)).toEqual([]);
      expect(one.told).toEqual([]);
      expect([one.ids("friends"), one.ids("blocked"), one.ids("members")]).toEqual([["fay"], ["mallory"], ["club"]]);
    }
    // Each save of a first run was the last one in turn.
    expect(stopped).toBeGreaterThanOrEqual(6);
  });
}

test("an identity of another seed is never written over", async () => {
  const home = oldHome("one");
  home.items.set("identity", { item: "identity", ciphertext: seal("identity", JSON.stringify({ identitySeed: "another" })), version: 4 });
  const one = new Device(home, "one");
  await one.read();
  expect(JSON.parse(home.text("identity"))).toEqual({ identitySeed: "another" });
  // It isn't on the list of those that write counters, as not all have one.
  expect(home.index().apps).toEqual({});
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

test("keys changed by an earlier app, which leaves out member keys where there are none, warn no one", async () => {
  const { home, one } = await settled();
  home.join("old");
  await one.read();
  const listed = home.index().items.members;
  expect(listed).toBeGreaterThan(0);
  const all = home.copy();
  // Every other device is signed out, and the identity made anew.
  home.devices = ["old"];
  home.version += 1;
  home.items.delete("members");
  home.items.set("identity", { item: "identity", ciphertext: seal("identity", JSON.stringify({ identitySeed: SEED })), version: 1 });
  expect(await missing(home)).toEqual([]);
  // The one that changed them, updated, has no memory of this vault.
  const updated = new Device(home, "old");
  await updated.read();
  await updated.quiet();
  expect(updated.told).toEqual([]);
  expect(await missing(home)).toEqual([]);
  expect(home.index().apps).toEqual({ old: 1 });

  // Where every device counts, neither the old identity nor its lack of a
  // counter hides that member keys are missing.
  home.items = all;
  home.devices = ["one"];
  home.items.delete("members");
  home.items.set("identity", { item: "identity", ciphertext: seal("identity", JSON.stringify({ identitySeed: SEED })), version: 1 });
  home.version = home.index().document;
  expect(await missing(home)).toContain("members");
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

test("a new device finds what is older, left out, or without a counter where every device writes them, and the index left out", async () => {
  const { home, one } = await settled();
  const unmarked = seal("blocked", JSON.stringify([{ id: "mallory", addedAt: 1 }]));
  const before = home.copy();
  await one.mark("blocked", "trudy");
  await one.quiet();
  const newest = home.copy();
  const linked = JSON.parse(JSON.stringify(one.kept.seen)) as VaultSeen;

  home.items.set("blocked", before.get("blocked")!);
  expect(await missing(home)).toEqual(["blocked"]);
  home.items.set("blocked", { item: "blocked", ciphertext: unmarked, version: 9 });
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
  home.items = oldHome().items;
  expect(await missing(home, linked)).toEqual(["index"]);
});

test("a copy without a counter is no sign of anything while a device may be on an earlier app, or was since", async () => {
  const { home, one } = await settled();
  home.join("old");
  const old = new OldDevice(home);
  await one.read();
  await old.mark("blocked", "trudy");
  expect(counterOf(home.text("blocked"))).toBe(0);
  expect(await missing(home)).toEqual([]);
  // The one with the earlier app is signed out before another device looks.
  home.leave("old");
  expect(await missing(home)).toEqual([]);
  await one.read();
  await one.quiet();
  expect(home.ids("blocked")).toEqual(["mallory", "trudy"]);
  expect(home.index().document).toBe(home.version);
  expect(await missing(home)).toEqual([]);
  expect(one.told).toEqual([]);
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
  home.items.set(item, { item, ciphertext: seal(item, withCounter(JSON.stringify({ key: "sealed" }), 4)), version: 1 });
  await one.read();
  expect(home.index().items[item]).toBe(4);
  const linked = JSON.parse(JSON.stringify(one.kept.seen)) as VaultSeen;
  home.items.delete(item);
  expect(await missing(home)).toEqual([item]);
  expect(await missing(home, linked)).toEqual([item]);
  const listing = listingOf(await home.list(), open, linked, null);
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
async function withheld(): Promise<{ home: Home; one: Device; two: Device; before: VaultItem }> {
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
    for (const junk of ["not sealed", "another item's"]) {
      const { home, one } = await settled();
      one.kept.profileKey = "the profile's";
      const held = home.items.get(item)!;
      const ciphertext = junk === "not sealed" ? junk : home.items.get(item === "blocked" ? "friends" : "blocked")!.ciphertext;
      home.items.set(item, { item, ciphertext, version: held.version + 1 });
      expect(await missing(home), `${item}, ${junk}`).toEqual([item]);
      await one.read();
      await one.quiet();
      expect(one.told, `${item}, ${junk}`).toEqual([true]);
      expect(await missing(home)).toEqual([]);
      expect(home.items.get(item)!.version).toBeGreaterThan(held.version + 1);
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
  home.items.set("friends", { ...held, ciphertext: "not sealed" });
  expect(await two.mark("friends", "gus")).toBe(false);
  await two.read();
  await two.quiet();
  expect(two.told).toContain(false);
  expect(home.items.get("friends")).toEqual({ ...held, ciphertext: "not sealed" });
  expect(await losing(two)).toContain("friends");
  // One bad answer: what was there is merged.
  const good = home.copy().set("friends", held);
  const junk = home.items;
  home.items = good;
  await two.read();
  await two.quiet();
  expect(home.ids("friends")).toEqual(["fay", "gus"]);
  // For good, with no device left that has it.
  home.items = junk;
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
  for (const [item, held] of home.items) {
    const ciphertext = wasm.vault_seal(other, item, new TextEncoder().encode("[]"));
    home.items.set(item, { ...held, ciphertext, version: held.version + 1 });
  }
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
  const put = (value: object) => {
    const held = home.items.get("index")!;
    home.items.set("index", { ...held, ciphertext: seal("index", JSON.stringify({ ...home.index(), ...value })), version: held.version + 1 });
  };
  put({ later: { kept: [1] }, apps: { one: { app: 11 }, two: 1 } });
  await two.read();
  await two.quiet();
  expect(home.index()).toMatchObject({ later: { kept: [1] }, apps: { one: { app: 11 }, two: 1 }, short: { blocked: [[expect.any(Number), expect.any(Number)]] } });
  await one.read();
  await one.mark("friends", "gus");
  await one.quiet();
  expect(home.index()).toMatchObject({ later: { kept: [1] }, apps: { one: { app: 11 }, two: 1 } });
  const made = wholeVault({ blocked: "[]" }, { device: "one", version: 7 }, undefined, {}, home.index());
  expect(indexOf(made.index)).toMatchObject({ later: { kept: [1] }, apps: { one: 1 }, items: { blocked: 1 } });
});

test("a counter at the end of the numbers stays there, and saving ends", async () => {
  const { home, one } = await settled();
  const end = Number.MAX_SAFE_INTEGER;
  home.items.set("index", { item: "index", ciphertext: seal("index", JSON.stringify({ ...home.index(), items: { ...home.index().items, blocked: end } })), version: 90 });
  home.items.set("blocked", { item: "blocked", ciphertext: seal("blocked", JSON.stringify([{ id: "mallory", addedAt: 1 }])), version: 90 });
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
  const given = (me: { device: string; version: number; devices: string[] } | null) => olderIn(listingOf(items, open, seen, me));
  expect(given({ device: "new", version, devices })).toEqual([]);
  expect(given({ device: "new", version: version - 1, devices: [...devices, "removed since"] })).toEqual(["document"]);
  expect(given(null)).toEqual(["document"]);
  // An account of an earlier app has no such count.
  expect(olderIn(listingOf(await oldHome("one").list(), open, seen, null))).toEqual([]);
});

test("a device that went back to an earlier app and was updated again stops no new device", async () => {
  const { home, one } = await settled();
  // The same device, by its key, on the earlier app: every device still counts.
  const old = new OldDevice(home);
  old.lists = { ...one.kept.lists };
  await old.mark("blocked", "trudy");
  await old.sync("friends");
  expect(counterOf(home.text("blocked"))).toBe(0);
  expect(await missing(home)).toEqual([]);
  one.kept.lists = { ...old.lists };
  one.restart();
  await one.read();
  await one.quiet();
  expect(one.told).toEqual([]);
  expect(home.ids("blocked")).toEqual(["mallory", "trudy"]);
  expect(await missing(home)).toEqual([]);
  // One without a counter that lacks something still counts as older.
  home.items.set("blocked", { item: "blocked", ciphertext: seal("blocked", JSON.stringify([{ id: "mallory", addedAt: 1 }])), version: 99 });
  expect(await missing(home)).toEqual(["blocked"]);
});

test("a list that was empty as the device went back to an earlier app, and got its first entry there, stops no new device", async () => {
  for (const item of LISTS) {
    const home = oldHome("one");
    home.items.set(item, { item, ciphertext: seal(item, "[]"), version: 3 });
    const one = new Device(home, "one");
    await one.read();
    await one.quiet();
    expect(home.index().items[item]).toBeGreaterThan(0);
    const old = new OldDevice(home);
    old.lists = { ...one.kept.lists };
    await old.mark(item, "trudy");
    expect(counterOf(home.text(item)), item).toBe(0);
    expect(await missing(home), item).toEqual([]);
    one.kept.lists = { ...old.lists };
    one.restart();
    await one.read();
    await one.quiet();
    expect(one.told, item).toEqual([]);
    expect(home.ids(item)).toEqual(["trudy"]);
    expect(await missing(home), item).toEqual([]);
  }
});

for (const how of ["left out", "that doesn't open", "given older"] as const) {
  test(`a list ${how} that no device has any more is given up on a device in use, and one that turns up with it later adds it`, async () => {
    const { home, one, two } = await withheld();
    const held = home.items.get("blocked")!;
    if (how === "left out") home.items.delete("blocked");
    if (how === "that doesn't open") home.items.set("blocked", { ...held, ciphertext: "not sealed" });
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
  home.items.set(later, { item: later, ciphertext: seal(later, withCounter("{}", 4)), version: 1 });
  await one.read();
  await one.quiet();
  home.join("two");
  await one.read();
  await one.quiet();
  home.items.delete("profile");
  home.items.set(later, { item: later, ciphertext: "not sealed", version: 2 });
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
  home.items.set(later, { item: later, ciphertext: seal(later, withCounter("{}", 4)), version: 1 });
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
  home.items.set("blocked", { ...home.items.get("blocked")!, ciphertext: "not sealed" });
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
  const held = home.items.get("blocked")!;
  const index = home.index();
  const noted = { ...index, shut: { blocked: { n: index.items.blocked - 1, lacks: [[1, 1]] } } };
  home.items.set("index", { ...home.items.get("index")!, ciphertext: seal("index", JSON.stringify(noted)) });
  home.items.set("blocked", { ...held, ciphertext: "not sealed" });
  await three.read();
  await three.quiet();
  expect(home.items.get("blocked")!.ciphertext).toBe("not sealed");
  expect(await losing(three)).toEqual(["blocked"]);
});

test("a vault made anew goes on from the counters seen", async () => {
  const made = wholeVault({ blocked: "[]", identity: "{}" }, { device: "one", version: 7 }, { n: 9, items: { blocked: 5 } }, { "device-key/a": 3 });
  expect(counterOf(made.blocked)).toBe(6);
  expect(counterOf(made.identity)).toBe(1);
  expect(indexOf(made.index)).toMatchObject({ n: 10, items: { blocked: 6, identity: 1, "device-key/a": 3 }, apps: { one: 1 }, document: 7 });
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
    const now = [...home.items.values()].map((i) => i.version).join();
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

test("whatever devices on either app do, one after another, nothing is lost and no one is warned or stopped", async () => {
  test.setTimeout(30_000 + RUNS * 500);
  for (let run = 0; run < RUNS; run++) {
    const roll = dice(run);
    const { home, one } = await settled();
    const devices = [one];
    /// Those that went back to the earlier app, by their names.
    const back = new Map<string, OldDevice>();
    const marked = new Set(["fay", "mallory"]);
    for (let step = 0; step < 40; step++) {
      const device = devices[roll(devices.length)];
      const old = back.get(device.name);
      const id = `${run}-${step}`;
      const item = (["blocked", "friends"] as const)[roll(2)];
      const what = roll(10);
      if (what < 4) {
        await (old ?? device).mark(item, id);
        marked.add(id);
      } else if (what < 7) await (old ? old.sync(item) : device.read());
      else if (what === 7 && devices.length < 4) {
        home.join(`new${step}`);
        devices.push(new Device(home, `new${step}`));
        await devices[devices.length - 1].read();
      } else if (what === 8 && !old) {
        back.set(device.name, new OldDevice(home));
        back.get(device.name)!.lists = { ...device.kept.lists };
      } else if (old) {
        device.kept.lists = { ...old.lists };
        back.delete(device.name);
        device.restart();
        await device.read();
      } else device.restart();
      await device.quiet();
      expect(await missing(home), `run ${run}, step ${step}`).toEqual([]);
    }
    for (const again of [1, 2]) {
      for (const device of devices) {
        const old = back.get(device.name);
        for (const item of LISTS) await old?.sync(item);
        if (!old) await device.read();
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
    const before: VaultItem[] = [];
    /// What was ever in the home: one a device couldn't save there yet is
    /// known to it alone.
    const there = { blocked: new Set(["mallory"]), friends: new Set(["fay"]) };
    const opens = (item: string) => home.items.has(item) && home.items.get(item)!.ciphertext !== "not sealed";
    home.saved.push(() => {
      before.push(...home.items.values());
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
        const copies = before.filter((i) => i.item === item);
        if (copies.length > 0) home.items.set(item, copies[roll(copies.length)]);
      } else if (what === 9 && home.items.has(item)) {
        home.items.set(item, { ...home.items.get(item)!, ciphertext: "not sealed" });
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
  expect(Object.keys(home.index().apps).sort()).toEqual(["one", "two"]);
});

test("a counter lost to an earlier app before the index had it warns no one, however far it had come", async () => {
  const { home, one } = await settled();
  home.join("old");
  const [old, two] = [new OldDevice(home), new Device(home, "two", JSON.parse(JSON.stringify(one.kept)) as Kept)];
  // Closed in the moment after a save, before the index had its counter.
  const { put } = home;
  home.put = async (item, ...rest) => (item === "index" ? Promise.reject(new Stops()) : put.call(home, item, ...rest));
  for (const id of names("a", 5)) await one.mark("blocked", id);
  await one.quiet();
  home.put = put;
  await old.mark("blocked", "trudy");
  await two.read();
  home.leave("old");
  await two.read();
  await two.quiet();
  expect(await missing(home)).toEqual([]);
  expect(await missing(home, one.kept.seen)).toEqual([]);
  one.restart();
  await one.read();
  await one.quiet();
  expect([...one.told, ...two.told]).toEqual([]);
  expect(home.ids("blocked")).toEqual(["mallory", "trudy", ...names("a", 5)].sort());
});

test("two devices saving at once with one on an earlier app say nothing and lose nothing", async () => {
  const { home, one } = await settled();
  home.join("two");
  home.join("old");
  const [two, old] = [new Device(home, "two"), new OldDevice(home)];
  await atOnce(
    home,
    [one, two],
    [saving((i, id) => one.mark(i, id), "a", 12), saving((i, id) => two.mark(i, id), "b", 12), saving((i, id) => old.mark(i, id), "c", 12)],
  );
  for (const list of ["blocked", "friends"] as const) await old.sync(list);
  await one.read();
  await one.quiet();
  expect(all(home)).toEqual(["fay", "mallory", ...names("a", 12), ...names("b", 12), ...names("c", 12)].sort());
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
