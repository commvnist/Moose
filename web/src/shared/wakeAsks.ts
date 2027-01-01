// When the worker gives a server the list of places a device chose anew:
// it changes with what is written, and several changes of a moment are one.

/// How long changes are gathered before they are asked for.
export const WAKE_GATHER_MS = 1000;
/// The shortest time between two asks of one server for a changed list.
export const WAKE_EVERY_MS = 10_000;

export class WakeAsks<K extends object> {
  private readonly last = new WeakMap<K, number>();
  private readonly waiting = new WeakSet<K>();

  constructor(
    private readonly now: () => number = () => Date.now(),
    private readonly later: (run: () => void, ms: number) => unknown = (run, ms) => setTimeout(run, ms),
  ) {}

  /// `of`'s server was just asked.
  asked(of: K) {
    this.last.set(of, this.now());
  }

  /// Has `ask` run for `of` once it may, unless one waits already: it then
  /// finds the list as it is by then.
  soon(of: K, ask: () => void) {
    if (this.waiting.has(of)) return;
    this.waiting.add(of);
    const rest = (this.last.get(of) ?? -Infinity) + WAKE_EVERY_MS - this.now();
    this.later(
      () => {
        this.waiting.delete(of);
        ask();
      },
      Math.max(WAKE_GATHER_MS, rest),
    );
  }
}
