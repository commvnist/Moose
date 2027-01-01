// Views: what each engine shows, when that is made anew, and the changes the
// page is sent. It owns the view cache, the session set whose names no key
// opens, the screen diff and the pending push flag. It may depend on the pure
// view helpers, the shared protocol and the worker's features, never on the
// page.

import { cleaned, visible } from "../shared/clean";
import { readable } from "../shared/names";
import { isEmoji, oneLine, type MemberStatus } from "../shared/status";
import type { Push, Screen, View } from "../shared/protocol";
import type { Session } from "../wasm/moose_wasm.js";
import { Views } from "../views";
import { Sent } from "../shared/changes";
import { learnBlocked } from "./blocking";
import { learnChanged, settleDoubts, withKeysTold } from "./verifying";

/// What the views service asks of the worker around it: when the screen may
/// be shown and what it is, which only the worker knows.
export interface ViewsHost {
  onDisk(): Promise<void> | null;
  skipPush(): boolean;
  screen(): Screen;
}

export class ViewsService {
  private readonly views: Views<Session, View>;
  private readonly sentToPage = new Sent();
  private pushing = false;
  /// The sessions of communities whose names no key on this device opens
  /// (`openNames`).
  private readonly namesClosedIn = new WeakSet<Session>();

  constructor(private readonly host: ViewsHost) {
    this.views = new Views((session) => this.viewOf(session), (session) => session.view_pending());
  }

  /// `session` gave `events`, and says whether what it shows moved with none
  /// to tell.
  gave(session: Session, events: { type: string }[], moved: boolean) {
    this.views.gave(session, events, moved);
  }

  /// What `session` shows, made for it before where nothing it gave since
  /// changed anything in it.
  after(session: Session, shown: View | null): View {
    return this.views.after(session, shown);
  }

  /// Every name of the session can be read: the next that can't is looked
  /// for anew.
  namesFound(session: Session) {
    this.namesClosedIn.delete(session);
  }

  /// A session whose names no key here opens.
  closeNames(session: Session) {
    this.namesClosedIn.add(session);
  }

  /// `view` with what `session`'s members say of themselves, as it may be shown.
  private withStatuses(view: View, session: Session): View {
    const said = JSON.parse(session.statuses()) as Record<string, MemberStatus>;
    for (const m of view.community?.members ?? []) {
      const status = said[m.id];
      if (status) m.status = { ...status, text: visible(oneLine(status.text)), emoji: isEmoji(status.emoji) ? status.emoji : "" };
    }
    return view;
  }

  /// What `session` shows, its names as they may be shown.
  viewOf(session: Session): View {
    const view = withKeysTold(this.withStatuses(cleaned(readable(JSON.parse(session.view(Date.now())) as View, this.namesClosedIn.has(session))), session));
    learnBlocked(view);
    learnChanged(view);
    settleDoubts(session, view);
    return view;
  }

  /// Tells the page what changed, once for all that happens in one go.
  push() {
    if (this.pushing) return;
    this.pushing = true;
    queueMicrotask(() => {
      const writing = this.host.onDisk();
      if (writing) void writing.then(() => this.pushNow());
      else this.pushNow();
    });
  }

  /// Sends what changed of the screen, if a push was asked for.
  pushNow() {
    if (!this.pushing) return;
    this.pushing = false;
    // The page that asked for it still shows how signing out or deleting went.
    if (this.host.skipPush()) return;
    const changed = this.sentToPage.change(this.host.screen());
    if (changed) postMessage({ type: "screen", change: changed } satisfies Push);
  }
}
