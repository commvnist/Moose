// The worker's window over an open thread: its replies, read as a channel's
// messages are (reading.ts), from what this device keeps, and at the end of
// that from the server.
//
// The server is asked too for what is shown of the kept ones, once each time
// this device connects: it has replies that never came here. It gives them by
// number, the newest first, a page at a time. What it gave is noted by those
// numbers (ranges.ts), and that alone says where some may be missing: after a
// lost connection they are asked for from the newest again, down to where all
// was given before.
//
// What the server gave shows at once, whatever is still looked for on this
// device.

import { Given, holesIn, NEWEST } from "./shared/ranges";
import type { Asking, ChatMessage, Span, ThreadRef, ThreadSpan } from "./shared/protocol";
import { Reading, type Around, type Shelf } from "./shared/reading";
import type { KeptMessage, KeptReplies } from "./shared/store";

/// What the server says of a page of a thread: from where to go on (0: that
/// was the last), its messages, and those among them that this session gave
/// before, which don't come again.
export interface ThreadAnswer {
  next: number;
  ids: number[];
  had: number[];
}

export interface ThreadShelf extends Omit<Shelf, "history" | "changed" | "replies"> {
  root: ThreadRef;
  /// Null where this device keeps no messages.
  history: KeptReplies | null;
  /// Asks the server for the messages of the thread before message `before`
  /// (0: the newest). They have arrived once it answers; null where it can't
  /// be asked, or doesn't answer.
  ask(before: number): Promise<ThreadAnswer | null>;
  /// Has the server give messages `ids` again, which arrive.
  again(ids: number[]): void;
  changed(span: ThreadSpan): void;
}

/// How long after the server didn't answer it is asked again, where it isn't
/// for being connected anew.
const AGAIN_MS = 30_000;
/// Pages in a row of which this device can open nothing, after which no more
/// are asked for until someone wants them.
const PAGES = 10;

const EVERYTHING: Around = { from: Infinity, to: Infinity };

export class ThreadReading {
  /// Null where nothing is kept: the list holds all that came.
  private reading: Reading | null;
  private span: Span | null = null;
  private given = new Given();
  private state: Asking = null;
  /// Someone waits at the start of the list for older replies, or for one.
  private wanted = false;
  private target = Infinity;
  private asking: Promise<void> | null = null;
  /// More was wanted while it ran, or this device connected anew.
  private again = false;
  private anew = false;
  private waits: ReturnType<typeof setTimeout> | undefined;
  /// What the page was told last beside the span.
  private told = "";
  /// What was drawn when more was last asked for.
  private around = EVERYTHING;

  constructor(readonly shelf: ThreadShelf) {
    const { history } = shelf;
    this.reading = history && new Reading({ ...shelf, history, replies: (m) => this.replies(m), changed: (span) => this.tell(span) }, Infinity);
  }

  /// Reads the newest.
  async start(): Promise<void> {
    if (!this.reading) this.tell({ from: 0, before: 0, gap: null });
    void this.read();
    if (this.reading) await this.older(EVERYTHING);
  }

  /// This device is connected again: replies may have come meanwhile.
  connected() {
    this.given.close();
    this.anew = true;
    this.say(null);
    void this.read();
  }

  /// Adds older replies: once all that are kept show, those of the server.
  /// Around none ("Try again"), the server is asked for what is missing.
  async up(around: Around): Promise<void> {
    const { span } = this;
    if (around.to > 0) {
      this.around = around;
      if (this.reading && (!span || span.before > 0 || (span.gap && around.from >= span.gap.before))) {
        await this.older(around);
        return void this.read();
      }
    }
    // Whether some may be missing before the first that is listed.
    this.wanted = holesIn(this.given.ranges, this.shelf.root.id).some((h) => h.from < this.first());
    await this.read();
  }

  /// Shows older ones that are kept. While a channel is still looked through
  /// for them, a part each time, the server may be the quicker.
  private async older(around: Around): Promise<void> {
    const reading = this.reading!;
    const first = this.span ? this.first() : 0;
    while (this.shelf.live() && !(await reading.up(around))) {
      const { span } = this;
      if (!span?.before || this.first() < first) return;
      if (this.wanted || this.state === "failed") continue;
      this.wanted = true;
      void this.read();
    }
  }

  /// Adds newer ones, on this side of the hole.
  async down(around: Around): Promise<void> {
    this.around = around;
    await this.reading?.down(around);
  }

  /// Shows the replies around `at`, as `Reading.jump`. The thread's first
  /// message is always listed.
  async jump(at: { id: number } | { rank: number }): Promise<number | null> {
    const found = await this.find(at);
    if (found !== null && found !== this.shelf.root.id) this.around = { from: found, to: found };
    return found;
  }

  private async find(at: { id: number } | { rank: number }): Promise<number | null> {
    const { root, history } = this.shelf;
    if ("rank" in at) {
      await history?.through(0);
      return this.shows(at);
    }
    if (at.id === root.id) return root.id;
    let found = await this.shows(at);
    if (found !== null) {
      void this.read();
      return found;
    }
    // The server is asked back to it, while this device looks further back
    // among what it keeps: one of them may be long.
    this.target = at.id;
    const asked = this.read();
    if (history) {
      const looked = history.through(at.id);
      looked.catch(() => undefined);
      await Promise.race([asked, looked]);
      found = await this.shows(at);
      if (found === null) {
        await Promise.all([asked, looked]);
        await this.reading!.refresh();
      }
    } else await asked;
    this.target = Infinity;
    return found ?? this.shows(at);
  }

  private async shows(at: { id: number } | { rank: number }): Promise<number | null> {
    if (this.reading) return this.reading.jump(at);
    return "id" in at && this.shelf.list().some((m) => m.id === at.id) ? at.id : null;
  }

  /// Leaves what was read: only the newest stay.
  async rest(): Promise<void> {
    this.wanted = false;
    if (this.state === "unopened") this.say(null);
    this.around = EVERYTHING;
    await this.reading?.rest();
  }

  async refresh(): Promise<void> {
    await this.reading?.refresh();
  }

  /// A message that arrived in the channel.
  arrived(m: ChatMessage) {
    this.reading?.arrived(m);
  }

  forget(id: number) {
    this.reading?.forget(id);
  }

  replies(m: ChatMessage): boolean {
    const { id, hash } = this.shelf.root;
    return m.thread?.id === id && m.thread.hash === hash && !m.deleted;
  }

  private tell(span: Span) {
    this.span = span;
    const { channel, root } = this.shelf;
    const news = this.news();
    this.told = JSON.stringify(news);
    this.shelf.changed({ ...span, channel, root: root.id, ...news });
  }

  private news(): Pick<ThreadSpan, "given" | "asking"> {
    return { given: this.given.ranges, asking: this.state };
  }

  /// The first reply here.
  private first(): number {
    return this.shelf.list().find((m) => this.replies(m))?.id ?? NEWEST;
  }

  /// Tells the page where it wasn't told yet.
  private tellNews() {
    if (this.span && JSON.stringify(this.news()) !== this.told) this.tell(this.span);
  }

  private say(state: Asking) {
    this.state = state;
    this.tellNews();
  }

  /// Has the server give what is shown of the thread, and further back what is
  /// waited for. One that runs goes on as far as is wanted now.
  private read(): Promise<void> {
    if (this.asking) this.again = true;
    return (this.asking ??= (async () => {
      try {
        do this.again = false;
        while (((await this.pages()) || this.anew) && this.again);
      } finally {
        // Not a turn later: what is wanted in between would be forgotten.
        this.asking = null;
      }
    })());
  }

  /// Answers whether the server did.
  private async pages(): Promise<boolean> {
    const { shelf, given } = this;
    clearTimeout(this.waits);
    this.anew = false;
    const listed = () => (this.reading ? (this.span?.from ?? NEWEST) : this.first());
    let bare = 0;
    for (;;) {
      const before = given.next();
      if (!shelf.live()) return false;
      if (before === null || !(before === 0 || this.wanted || before > this.target || before > listed())) break;
      this.say("asking");
      const [had, turn] = [this.first(), given.turn];
      const answer = await shelf.ask(before);
      if (!shelf.live()) return false;
      if (!answer) {
        // Connected anew, it is asked again at once.
        if (this.anew) return false;
        this.wanted = false;
        this.say("failed");
        this.waits = setTimeout(() => shelf.live() && void this.read(), AGAIN_MS);
        return false;
      }
      // Connected anew meanwhile: the newest are asked for first.
      if (given.turn !== turn) continue;
      given.take(before, answer.next, Math.max(shelf.root.id, ...answer.ids));
      if (answer.ids.length > 0) await this.reading?.reach(Math.min(...answer.ids), before || Infinity);
      const its = new Set(answer.ids);
      bare = shelf.list().some((m) => its.has(m.id)) ? 0 : bare + 1;
      this.tellNews();
      await this.lost(answer);
      await this.reading?.tidy(this.around);
      if (this.first() < had) this.wanted = false;
      if (bare < PAGES || this.target < Infinity || given.next() === null) continue;
      this.wanted = false;
      this.say("unopened");
      return true;
    }
    this.wanted = false;
    this.say(null);
    return true;
  }

  /// Those the server gave before may be here no more, as where the disk had
  /// no room for them; and one another tab kept may not be shown yet.
  private async lost({ had }: ThreadAnswer) {
    const { history, place, channel, list, live, again } = this.shelf;
    const have = new Set(list().map((m) => m.id));
    const missing = had.filter((id) => !have.has(id));
    if (missing.length === 0) return;
    const kept: KeptMessage[] = history ? await history.some(place, channel, missing) : [];
    if (!live()) return;
    const there = new Set(kept.map((m) => m.id));
    const gone = missing.filter((id) => !there.has(id));
    if (gone.length > 0) again(gone);
    await this.reading?.put(kept);
  }
}
