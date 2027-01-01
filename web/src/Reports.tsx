// Reporting a message to a community's moderators, and what they do with
// the reports. The engine sealed each to their devices and checked the
// message it carries; the server keeps a report from who wrote the message.

import { useEffect, useRef, useState } from "react";
import { client } from "./session";
import { full, time } from "./shared/dates";
import { act, can, memberWith, type Community } from "./community";
import { P } from "./shared/permissions";
import { nameOf } from "./unnamed";
import { ReportedLibrary, reportedName } from "./library/Reported";
import { RemoveDialog, TimeoutDialog, deleting } from "./Moderate";
import { ask } from "./ui/ask";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, orSay, Told, wordsOf } from "./ui/Notice";
import type { ChatMessage, Member, Report, ReportReason, Screen } from "./shared/protocol";

const REASONS: [ReportReason, string][] = [
  ["spam", "Spam"],
  ["harassment", "Harassment"],
  ["harmful", "Harmful or illegal"],
  ["other", "Something else"],
];
const reasonOf = (r: Report) => REASONS.find(([v]) => v === r.reason)?.[1] ?? "Something else";

export function ReportDialog({ message, name, what, onClose }: { message: ChatMessage; name: string; what?: string; onClose: () => void }) {
  const [reason, setReason] = useState<ReportReason>("spam");
  const [comment, setComment] = useState("");
  const [sending, setSending] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const form = useRef<HTMLFormElement>(null);
  const noun = what ? (what === "item" ? "item" : "version") : "message";
  async function send() {
    setSending(true);
    setProblem(null);
    try {
      await client.request({ op: "report", channel: message.channel, id: message.id, reason, comment: comment.trim() });
      // Closed meanwhile, another dialog may be open now.
      if (form.current) onClose();
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e));
      setSending(false);
    }
  }
  return (
    <Dialog title={`Report ${what ?? "message"}`} onClose={onClose}>
      <form
        ref={form}
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void send();
        }}
      >
        <blockquote className="reported">
          <strong>{name}</strong>
          {message.title && (
            <p className="report-title" dir="auto">
              {message.title}
            </p>
          )}
          <p dir="auto">{message.text || (what ? "" : "(files only)")}</p>
        </blockquote>
        <p className="muted">
          Moderators will see this {noun} and your reason, but not who reported it. If a moderator {what ? "made" : "wrote"} it,
          they don't get the report. Whoever runs this server sees that you reported something, but not what.
        </p>
        <fieldset className="choice stack">
          <legend>Reason</legend>
          {REASONS.map(([value, text]) => (
            <label key={value}>
              <input type="radio" name="report-reason" checked={reason === value} onChange={() => setReason(value)} /> {text}
            </label>
          ))}
        </fieldset>
        <label>
          <span>Anything moderators should know (optional)</span>
          <textarea value={comment} onChange={(e) => setComment(e.target.value)} rows={3} maxLength={1000} />
        </label>
        {problem && <Notice kind="error">{problem}</Notice>}
        <FormEnd action="Send report" busy={sending && "Sending…"} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// The message a reported edit changes, where this device has it and its
/// sender sent the edit too (as `editsMessage` checks); null when it
/// doesn't, undefined when the report isn't of an edit.
function editedBy(r: Report, screen: Screen): ChatMessage | null | undefined {
  if (!r.edits || r.sender === null) return undefined;
  const { id, ref } = r.edits;
  const list = [...(screen.messages[r.channel] ?? []), ...(screen.loaded[r.channel] ?? [])];
  return list.find((m) => m.id === id && m.ref === ref && m.sender === r.sender && id < r.message) ?? null;
}

/// The `ref` of the message a report is about, where this device has it: its
/// number may be another's after a failover.
const refOf = (r: Report, screen: Screen) =>
  [...(screen.messages[r.channel] ?? []), ...(screen.loaded[r.channel] ?? [])].find((m) => m.id === r.message && m.sender === r.sender && m.sentAt === r.sentAt)?.ref;

/// Who a report is about, as they are named now, or were.
function senderOf(r: Report, community: Community): string {
  const m = memberWith(community, r.sender);
  return m ? nameOf(m) : (r.senderName ?? "Someone");
}

/// The reports this moderator holds: those open, with what can be done
/// about each, then those closed and by whom.
export function ReportsDialog({
  screen,
  community,
  onMember,
  onOpen,
  onClose,
}: {
  screen: Screen;
  community: Community;
  onMember: (id: string) => void;
  /// Shows a library's item, at the message `message` of it.
  onOpen: (channel: number, root: number, message: number) => void;
  onClose: () => void;
}) {
  const [failed, setFailed] = useState<string | null>(null);
  // Again once the server is back.
  useEffect(() => {
    client.request({ op: "fetchReports" }).then(
      () => setFailed(null),
      (e: unknown) => setFailed(wordsOf(e)),
    );
  }, [screen.connection]);
  const { reports, closedReports } = screen;
  const channelOf = (r: Report) => community.channels.find((c) => c.id === r.channel)?.name ?? "a deleted channel";
  return (
    <Dialog title="Reports" onClose={onClose} wide>
      <div className="stack">
        {reports === null && failed ? (
          <Notice kind="error">{failed}</Notice>
        ) : reports === null ? (
          <p className="muted">Loading reports…</p>
        ) : reports.length === 0 ? (
          <p className="muted">No open reports. When someone reports a message, it shows here, unless you wrote it.</p>
        ) : (
          <ul className="reports">
            {reports.map((r) => (
              <ReportItem
                key={r.id}
                screen={screen}
                community={community}
                report={r}
                channel={channelOf(r)}
                who={senderOf(r, community)}
                sender={memberWith(community, r.sender)}
                edited={editedBy(r, screen)}
                onMember={onMember}
                onOpen={community.channels.some((c) => c.id === r.channel && c.library && c.canView) ? onOpen : undefined}
              />
            ))}
          </ul>
        )}
        <Told notice={screen.notice} />
        {closedReports.length > 0 && (
          <section className="stack" aria-labelledby="closed-reports">
            <h3 id="closed-reports" className="dialog-section">
              Closed
            </h3>
            <ul className="plain closed-reports">
              {closedReports.map((r) => {
                const by = memberWith(community, r.closedBy);
                return (
                  <li key={r.id}>
                    <p>
                      <strong dir="auto">{senderOf(r, community)}</strong>{" "}
                      <span dir="auto">{r.library ? `${reportedName(r)}${"item" in r.library ? `: ${r.title}` : ""}` : r.text || r.title || "(files only)"}</span>
                    </p>
                    <small className="muted">
                      {reasonOf(r)} in #{channelOf(r)} · closed by {by ? nameOf(by) : (r.closedByName ?? "a moderator")},{" "}
                      <time title={full(r.closedAt!)}>{time(r.closedAt!)}</time>
                    </small>
                  </li>
                );
              })}
            </ul>
            <p className="muted">A report is kept for 30 days from when it was sent.</p>
          </section>
        )}
      </div>
    </Dialog>
  );
}

function ReportItem({
  screen,
  community,
  report,
  channel,
  who,
  sender,
  edited,
  onMember,
  onOpen,
}: {
  screen: Screen;
  community: Community;
  report: Report;
  channel: string;
  who: string;
  /// Who wrote the message, while they are a member.
  sender: Member | undefined;
  /// The message a reported edit changes: deleted with it.
  edited: ChatMessage | null | undefined;
  onMember: (id: string) => void;
  /// Set where the report's channel is a library this member views.
  onOpen?: (channel: number, root: number, message: number) => void;
}) {
  const p = community.permissions;
  const [timing, setTiming] = useState(false);
  // Kept, as they leave the members before all of it is done.
  const [removing, setRemoving] = useState<Member | null>(null);
  const other = sender && !sender.owner && sender.id !== screen.view?.me;
  const mayRemove = other && (can(p, P.kickMembers) || can(p, P.banMembers));
  const mayTimeout = other && can(p, P.timeoutMembers);
  const timedOut = sender && sender.timeoutUntil * 1000 > Date.now();
  const close = () => orSay(client.request({ op: "closeReport", id: report.id }));
  const note = report.library;
  // An item with versions can't be deleted, and they aren't all known here:
  // its own page offers it once it has none.
  const item = !!note && "item" in note;
  const remove = async () => {
    const version = note && !item ? reportedName(report) : null;
    const asks = version ? { title: `Delete ${version}?`, about: "Its files go with it, for good. You can't undo this.", act: "Delete" } : deleting(who);
    if (!(await ask(asks))) return;
    void act(client, { kind: "deleteMessage", channel: report.channel, id: report.message, ref: refOf(report, screen) ?? undefined });
    if (edited) void act(client, { kind: "deleteMessage", channel: report.channel, id: edited.id, ref: edited.ref });
  };
  return (
    <li className="report">
      <p className="muted">
        {reasonOf(report)} in #{channel} · <time title={full(report.createdAt)}>{time(report.createdAt)}</time>
      </p>
      {report.problem ? (
        <Notice kind="warning" still>This report's message couldn't be checked, so it isn't shown: {report.problem}.</Notice>
      ) : (
        <blockquote className="reported">
          {sender ? (
            <button type="button" className="link" aria-label={`Open profile of ${who}`} onClick={() => onMember(sender.id)}>
              <strong dir="auto">{who}</strong>
            </button>
          ) : (
            <>
              <strong dir="auto">{who}</strong> <small className="muted">no longer here</small>
            </>
          )}
          {note ? (
            <ReportedLibrary report={report} />
          ) : (
            <>
              {report.title && <p className="report-title">{report.title}</p>}
              <p dir="auto">{report.text || "(files only)"}</p>
            </>
          )}
        </blockquote>
      )}
      {edited !== undefined && (
        <p className="muted">
          {edited
            ? "This is an edit: deleting it deletes the message it changed too."
            : "This is an edit of a message not loaded on this device: deleting it leaves that message. Open the channel or thread it was sent in to delete that too."}
        </p>
      )}
      {report.comment && <p dir="auto">“{report.comment}”</p>}
      {item && <p className="muted">An item with versions can't be deleted. Open it to delete one that has none.</p>}
      {timedOut && <p className="muted">Timed out until {time(sender.timeoutUntil)}.</p>}
      <div className="actions">
        {note && onOpen && <button onClick={() => onOpen(report.channel, "version" in note ? note.version.item : report.message, report.message)}>Open item</button>}
        {!report.problem && !item && <button onClick={() => void remove()}>{note ? "Delete version" : "Delete message"}</button>}
        {mayTimeout && !timedOut && <button onClick={() => setTiming(true)}>Time out…</button>}
        {mayRemove && <button onClick={() => setRemoving(sender)}>{can(p, P.kickMembers) ? "Remove…" : "Ban…"}</button>}
        <button onClick={() => close()}>Close report</button>
      </div>
      {timing && sender && <TimeoutDialog client={client} member={sender} name={who} about={reasonOf(report)} onClose={() => setTiming(false)} />}
      {removing && (
        <RemoveDialog
          client={client}
          screen={screen}
          community={community}
          member={removing}
          name={who}
          about={reasonOf(report)}
          report={close}
          onClose={() => setRemoving(null)}
        />
      )}
    </li>
  );
}
