// When a community's view is made again. It is made whole from the engine,
// every member and channel anew, which in a large community costs more than
// everything else a message brings.

/// What this reads of a view.
interface Shown {
  community: { channels: { slowmode: number }[] } | null;
}

/// Events that change nothing a view shows.
const BESIDE = new Set(["message", "deleted", "historyRead", "pins", "reports"]);

/// How old a view may get while only such events come: some of what it shows
/// ends with time (a timeout, a newcomer's wait).
const AGE_MS = 30_000;

export class Views<S extends object, V extends Shown> {
  private made = new WeakMap<S, number>();

  constructor(
    private readonly make: (session: S) => V,
    /// Whether `session` changed since it last gave events, and `gave` hasn't
    /// heard of it yet: a view is asked for after events of another session.
    private readonly pending: (session: S) => boolean,
    private readonly now: () => number = Date.now,
  ) {}

  /// `session` gave `events`, and says whether what it shows `moved`
  /// with none to tell. Heard whether or not they are shown next: a view is
  /// also asked for after some later message.
  gave(session: S, events: { type: string }[], moved: boolean) {
    if (moved || !events.every((e) => BESIDE.has(e.type))) this.made.delete(session);
  }

  /// What `session` shows: `shown` itself, made for it before, where
  /// nothing it gave since changed anything in it.
  after(session: S, shown: V | null): V {
    const made = this.made.get(session);
    if (
      shown &&
      made !== undefined &&
      !this.pending(session) &&
      this.now() - made < AGE_MS &&
      // A message of one's own starts the wait for the next.
      !shown.community?.channels.some((c) => c.slowmode > 0)
    ) {
      return shown;
    }
    this.made.set(session, this.now());
    return this.make(session);
  }
}
