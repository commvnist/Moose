// What the list of a channel or thread is made of, from the messages held of
// the channel to the rows drawn, kept from one change to the next: a message
// that arrives costs the same however many are held.

import { Folding } from "../folding";
import type { ChatMessage, Span } from "../shared/protocol";
import { numberOf, type Shown } from "../shared/rich";
import { Made, patched } from "../shared/sorted";
import { apart, known } from "../shared/threads";
import { Rows } from "./rows";

const idOf = (s: Shown) => s.message.id;

export class Listing<E extends { shown: Shown }> {
  readonly folding = new Folding();
  /// Every message known, by id.
  all: ChatMessage[] = [];
  /// Those fetched by id alone.
  private fetched: ChatMessage[] = [];
  private messages = new Made<Shown, Shown>(idOf, idOf);
  private drawn = new Rows<E>();

  /// All of a channel's messages as shown: its `pages`, and those `loaded`
  /// by id.
  shown(pages: ChatMessage[], loaded: ChatMessage[], me: string | undefined, online: boolean, blocked: ReadonlySet<string>): Shown[] {
    this.fetched = patched(this.fetched, [{ from: 0, to: this.fetched.length, by: apart(pages, loaded) }]);
    this.all = known(pages, this.fetched);
    return this.folding.take(this.all, me, online, blocked);
  }

  /// Of those `shown`, the ones listed: the thread under `root`, else the
  /// channel's own; `threaded` where some are in threads. What `span` leaves
  /// out stays held, as for a thread, and isn't listed.
  listed(shown: Shown[], root: ChatMessage | null, threaded: boolean, span: Span | null): Shown[] {
    const byItself = new Set(this.fetched.map((m) => m.id));
    const from = span?.from ?? -Infinity;
    const gap = span?.gap;
    const here = (m: ChatMessage) => {
      if (root) return !!root.hash && m.thread?.id === numberOf(root) && m.thread.hash === root.hash && !m.deleted;
      return !threaded || (!m.thread && !byItself.has(m.id));
    };
    return this.messages.take(shown, [root?.id, root?.hash, threaded, this.fetched, from, gap?.after, gap?.before, this.order()], (part) =>
      part.filter(({ message: m }) => m.id === root?.id || (here(m) && m.id >= from && (!gap || m.id <= gap.after || m.id >= gap.before))),
    );
  }

  /// The rows of those `listed`, each made by `entry`, which goes by `by`.
  /// As `Rows.take`.
  rows(listed: Shown[], by: readonly unknown[], entry: (shown: Shown) => E, hidden: (m: ChatMessage) => boolean, gap: Span["gap"], rooted: boolean, breaks: readonly number[]): (E & { blocked?: number[] })[] {
    return this.drawn.take(listed, [...by, this.order()], entry, hidden, gap, rooted, breaks);
  }

  /// Never the same where the list isn't by id: all is made anew.
  private order() {
    return this.folding.ordered || {};
  }
}
