// When the worker works out anew what wakes this device, and when it leaves
// that with the server: it changes with what is written and said, and several
// changes of a moment are one.

/// How long changes are gathered.
export const WAKE_GATHER_MS = 1000;
/// The shortest time between two turns for the same.
export const WAKE_EVERY_MS = 10_000;

export class WakeAsks<K extends object> {
  private readonly last = new WeakMap<K, number>();
  private readonly waiting = new WeakSet<K>();

  constructor(
    private readonly now: () => number = () => Date.now(),
    private readonly later: (run: () => void, ms: number) => unknown = (run, ms) => setTimeout(run, ms),
  ) {}

  /// Has `ask` run for `of` once it may, unless one waits already: it then
  /// finds all as it is by then.
  soon(of: K, ask: () => void) {
    if (this.waiting.has(of)) return;
    this.waiting.add(of);
    const rest = (this.last.get(of) ?? -Infinity) + WAKE_EVERY_MS - this.now();
    this.later(
      () => {
        this.waiting.delete(of);
        this.last.set(of, this.now());
        ask();
      },
      Math.max(WAKE_GATHER_MS, rest),
    );
  }
}
