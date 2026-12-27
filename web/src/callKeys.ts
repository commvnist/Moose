// When a call's frame keys go into LiveKit's keyring, and when they are
// overwritten. Kept apart from LiveKit so its timing can be tested alone.
//
// Every change runs on one queue, in arrival order, and each timed step
// looks at what came since when it starts: so a step of an older epoch never
// puts back a key a newer one took away.

/// LiveKit's per-participant keyring: 16 slots per device.
export interface Keyring {
  put(device: string, slot: number, key: Uint8Array): Promise<void>;
}

/// Runs `job` after `ms`; returns a function that cancels it.
export type Timer = (job: () => void, ms: number) => () => void;

export const SLOTS = 16;
/// A sender moves to a new epoch's key this long after a commit that
/// removes no one, so receivers that apply it a moment later still hear it.
export const OWN_KEY_DELAY_MS = 1_000;
/// Receivers keep the previous epoch's keys this long after a commit that
/// removes no one.
export const OLD_KEYS_KEPT_MS = 5_000;
/// And this long after a commit that removes someone: every sender moves
/// to the new key at once then, so the old keys are needed only for frames
/// already in flight, while the removed device, which knows them, could
/// forge any remaining member's frames under them.
export const OLD_KEYS_KEPT_AFTER_REMOVAL_MS = OWN_KEY_DELAY_MS;

export interface EpochKeys {
  keys: { identity: string; device: string; keyIndex: number; key: string }[];
  removed: string[];
}

function unb64(text: string): Uint8Array {
  const plain = text.replace(/-/g, "+").replace(/_/g, "/");
  return Uint8Array.from(atob(plain + "=".repeat((4 - (plain.length % 4)) % 4)), (c) => c.charCodeAt(0));
}

export class KeySchedule {
  /// The latest epoch's keys by device.
  current = new Map<string, { slot: number; key: Uint8Array; identity: string }>();
  private epoch = 0;
  /// The epoch this device sends by.
  private sends = 0;
  /// Each epoch's slot by device, from the oldest a pending timer may
  /// still need to the latest.
  private slots = new Map<number, Map<string, number>>();
  /// Devices the call's group still holds that the log no longer entitles:
  /// no key of theirs is held, and this device's own isn't set, until the
  /// group drops them.
  private unentitled = new Set<string>();
  private queue: Promise<void> = Promise.resolve();
  private cancels: (() => void)[] = [];
  private stopped = false;

  /// `me` is this device's LiveKit identity, once the room is joined.
  /// `failed` hears of a key change that couldn't be made: the schedule
  /// stops, since a key it couldn't overwrite may still be held, and the
  /// call should end.
  constructor(
    private ring: Keyring,
    private me: () => string | null,
    private failed: (error: unknown) => void,
    private timer: Timer = (job, ms) => {
      const t = setTimeout(job, ms);
      return () => clearTimeout(t);
    },
  ) {}

  /// Resolves once every change asked for so far is in the keyring.
  idle(): Promise<void> {
    return this.queue;
  }

  stop() {
    this.stopped = true;
    for (const cancel of this.cancels) cancel();
    this.cancels = [];
  }

  private run(job: () => Promise<void>): Promise<void> {
    this.queue = this.queue.then(async () => {
      if (this.stopped) return;
      try {
        await job();
      } catch (error) {
        this.stop();
        this.failed(error);
      }
    });
    return this.queue;
  }

  private later(ms: number, job: () => Promise<void>) {
    this.cancels.push(this.timer(() => void this.run(job), ms));
  }

  private async scrub(device: string, keep: ReadonlySet<number> = new Set()) {
    for (let slot = 0; slot < SLOTS; slot++) {
      if (!keep.has(slot)) await this.ring.put(device, slot, crypto.getRandomValues(new Uint8Array(16)));
    }
  }

  /// The call's group moved to a new epoch.
  keys(event: EpochKeys): Promise<void> {
    return this.run(async () => {
      const epoch = ++this.epoch;
      const previous = this.current;
      this.current = new Map(
        event.keys.map((k) => [k.device, { slot: k.keyIndex, key: unb64(k.key), identity: k.identity }]),
      );
      for (const device of [...this.unentitled]) if (!this.current.has(device)) this.unentitled.delete(device);
      const me = this.me();
      this.slots.set(epoch, new Map(event.keys.map((k) => [k.device, k.keyIndex])));
      for (const device of event.removed) await this.scrub(device);
      if (event.keys.length === 0) {
        // No group here now: hold no one's key, this device's own included.
        this.sends = epoch;
        for (const device of previous.keys()) await this.scrub(device);
        return;
      }
      for (const [device, k] of this.current) {
        if (device !== me && !this.unentitled.has(device)) await this.ring.put(device, k.slot, k.key);
      }
      if (me && this.current.has(me)) {
        const own = this.current.get(me)!;
        // By then commits may have followed. Whoever came with this one has
        // no key from before it, so its second isn't started again by those:
        // while people come one after another, they would hear nobody.
        const setOwn = async () => {
          if (this.sends >= epoch || this.unentitled.size > 0) return;
          this.sends = epoch;
          await this.ring.put(me, own.slot, own.key);
        };
        if (event.removed.length > 0 || !previous.has(me)) await setOwn();
        else this.later(OWN_KEY_DELAY_MS, setOwn);
      }
      const removal = event.removed.length > 0;
      this.later(removal ? OLD_KEYS_KEPT_AFTER_REMOVAL_MS : OLD_KEYS_KEPT_MS, async () => {
        for (const older of this.slots.keys()) if (older < epoch) this.slots.delete(older);
        // A later commit's own timer overwrites this epoch's keys, except
        // after a removal: the removed device knows the keys of every
        // epoch before this one, which must go now, not five seconds after
        // a commit that removes no one. Senders may still use this epoch's
        // key and those since, so those are kept.
        if (this.epoch !== epoch && !removal) return;
        const me = this.me();
        for (const [device, k] of this.current) {
          if (device === me || this.unentitled.has(device)) continue;
          const kept = [...this.slots.values()].flatMap((held) => held.get(device) ?? []);
          await this.scrub(device, new Set(kept));
          // The live key is set last, so LiveKit's current slot names it.
          await this.ring.put(device, k.slot, k.key);
        }
      });
    });
  }

  /// The group holds `device`, but the log no longer entitles it.
  isUnentitled(device: string): boolean {
    return this.unentitled.has(device);
  }

  /// The group holds `devices`, which the log no longer entitles: hear
  /// nothing more from them, and send nothing anyone can read under the
  /// current key, until the group drops them.
  unentitledDevices(devices: string[]): Promise<void> {
    return this.run(async () => {
      for (const device of devices) {
        this.unentitled.add(device);
        await this.scrub(device);
      }
      const me = this.me();
      if (me) await this.scrub(me);
    });
  }

  /// LiveKit's room is joined: put the keys that came before it, this
  /// device's own among them.
  connected(): Promise<void> {
    return this.run(async () => {
      const me = this.me();
      for (const [device, k] of this.current) {
        if (this.unentitled.has(device)) continue;
        if (device === me && this.unentitled.size > 0) continue;
        if (device === me) this.sends = this.epoch;
        await this.ring.put(device, k.slot, k.key);
      }
    });
  }
}
