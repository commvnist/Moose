// What someone who moderates does about a member: a timeout, or taking them
// out, with what they leave behind chosen in the same place.

import { useEffect, useState } from "react";
import { time } from "./dates";
import { Client } from "./client";
import { act, can, type Community } from "./Manage";
import { P } from "./permissions";
import { FormEnd } from "./ui/FormEnd";
import { Dialog } from "./ui/Dialog";
import { Notice, Told, say } from "./ui/Notice";
import { DAY, HOUR, WEEK } from "./removal";
import type { Invite, Member, RecentMessages, Removal, Screen } from "./protocol";

/// Says who reads a reason.
const READ_BY = "Optional. Shown in the audit log, to those who can open it.";

function ReasonField({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  return (
    <label>
      <span>Reason</span>
      <input value={value} onChange={(e) => onChange(e.target.value)} maxLength={512} dir="auto" />
      <small className="muted">{READ_BY}</small>
    </label>
  );
}

/// Asks before deleting someone's message.
export const deleting = (sender: string) => ({
  title: `Delete this message from ${sender}?`,
  about: "It goes for everyone, and can't be brought back.",
  act: "Delete",
});

const people = (n: number) => `${n} ${n === 1 ? "person" : "people"}`;

/// "Ann", "Ann and Bo", "Ann, Bo and 3 others".
export function listed(names: string[], most = 3): string {
  const shown = names.slice(0, names.length > most + 1 ? most : names.length);
  const rest = names.length - shown.length;
  const all = rest > 0 ? [...shown, `${rest} others`] : shown;
  return all.length > 1 ? `${all.slice(0, -1).join(", ")} and ${all[all.length - 1]}` : (all[0] ?? "");
}

const TIMEOUTS: [string, number][] = [
  ["5 minutes", 5 * 60],
  ["1 hour", HOUR],
  ["1 day", DAY],
  ["1 week", WEEK],
];

export function TimeoutDialog({
  client,
  member,
  name,
  about = "",
  onClose,
}: {
  client: Client;
  member: Member;
  name: string;
  /// What the reason starts as.
  about?: string;
  onClose: () => void;
}) {
  const [length, setLength] = useState(TIMEOUTS[0][1]);
  const [reason, setReason] = useState(about);
  return (
    <Dialog title={`Time out ${name}`} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          const until = Math.floor(Date.now() / 1000) + length;
          void act(client, { kind: "timeout", member: member.id, until, reason: reason.trim() || undefined }).then((taken) => {
            if (taken) say(`${name} is timed out until ${time(until)}.`);
          });
          onClose();
        }}
      >
        <p>Until it ends, they can read but not send or speak.</p>
        <label>
          <span>For how long</span>
          <select value={length} onChange={(e) => setLength(Number(e.target.value))}>
            {TIMEOUTS.map(([text, seconds]) => (
              <option key={seconds} value={seconds}>
                {text}
              </option>
            ))}
          </select>
        </label>
        <ReasonField value={reason} onChange={setReason} />
        <FormEnd action="Time out" onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// Removes or bans `member`, and what they leave: invite links, webhooks
/// and recent messages, each said and chosen here. `ban` starts it at a
/// ban, where this member may.
export function RemoveDialog({
  client,
  screen,
  community,
  member,
  name,
  ban: startBan = false,
  about = "",
  report,
  onClose,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  member: Member;
  name: string;
  ban?: boolean;
  /// What the reason starts as.
  about?: string;
  /// Closes the report this answers, offered with the rest.
  report?: () => Promise<unknown>;
  onClose: () => void;
}) {
  const p = community.permissions;
  const mayBan = can(p, P.banMembers);
  const mayRemove = can(p, P.kickMembers);
  const mayCancel = can(p, P.manageServer);
  const [ban, setBan] = useState(mayBan && (startBan || !mayRemove));
  const [reason, setReason] = useState(about);
  // What was picked against what each starts at: ticked for a ban, as
  // what could bring them back or go on for them.
  const [picked, setPicked] = useState<{ made?: boolean; cameBy?: boolean; webhooks?: boolean }>({});
  const on = { made: picked.made ?? ban, cameBy: picked.cameBy ?? ban, webhooks: picked.webhooks ?? ban };
  const [since, setSince] = useState(0);
  const [left, setLeft] = useState<{ invites: Invite[]; recent: RecentMessages } | null>(null);
  const [closing, setClosing] = useState(!!report);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    void Promise.all([
      client.request<Invite[]>({ op: "invites" }).catch(() => []),
      client.request<RecentMessages>({ op: "recentOf", member: member.id }).catch(() => ({ hour: 0, day: 0, week: 0 })),
    ]).then(([invites, recent]) => {
      if (!gone) setLeft({ invites, recent });
    });
    return () => {
      gone = true;
    };
  }, [client, member.id]);
  // Read from this device in an instant; opened before, it would grow.
  if (!left) return null;

  const open = left.invites.filter((i) => i.state === "open" && !i.invitee);
  const made = open.filter((i) => i.maker === member.id);
  const cameBy = open.filter((i) => i.maker !== member.id && i.joined.some((j) => j.member === member.id));
  const brought = left.invites
    .filter((i) => i.maker === member.id)
    .flatMap((i) => i.joined)
    .flatMap((j) => {
      const m = community.members.find((x) => x.id === j.member);
      return m && m.id !== member.id ? [m.nickname || m.name] : [];
    });
  const others = cameBy.reduce((n, i) => n + i.joined.length - 1, 0);
  const webhooks = can(p, P.manageChannels) ? community.webhooks.filter((w) => w.maker === member.id) : [];
  const leaves = made.length > 0 || cameBy.length > 0 || webhooks.length > 0 || left.recent.week > 0;
  const now = () => Math.floor(Date.now() / 1000);
  const messages = (n: number) => `${n} ${n === 1 ? "message" : "messages"}`;

  async function go() {
    setBusy(true);
    setError(null);
    const removal: Removal = {
      member: member.id,
      ban,
      reason: reason.trim() || undefined,
      invites: mayCancel && made.length > 0 && on.made,
      cameBy: mayCancel && cameBy.length > 0 && on.cameBy,
      webhooks: webhooks.length > 0 && on.webhooks,
      since: since ? now() - since : null,
    };
    try {
      const deleted = await client.request<number>({ op: "remove", removal });
      say(`${name} was ${ban ? "banned" : "removed"}${deleted ? `, and ${messages(deleted)} deleted` : ""}.`);
      if (closing) void report?.();
      onClose();
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  }

  return (
    <Dialog title={mayBan && mayRemove ? `Remove or ban ${name}` : `${mayBan ? "Ban" : "Remove"} ${name}`} onClose={onClose} start="dialog">
      <form
        className="stack removal"
        onSubmit={(e) => {
          e.preventDefault();
          void go();
        }}
      >
        {mayBan && mayRemove ? (
          <fieldset className="choice stack">
            <legend className="visually-hidden">What to do</legend>
            <label>
              <input type="radio" name="removal" checked={!ban} onChange={() => setBan(false)} />
              <span>
                <strong>Remove</strong>
                <small className="muted">They can come back with an invite.</small>
              </span>
            </label>
            <label>
              <input type="radio" name="removal" checked={ban} onChange={() => setBan(true)} />
              <span>
                <strong>Ban</strong>
                <small className="muted">No invite lets this account in until someone unbans it. With a new account they could try again.</small>
              </span>
            </label>
          </fieldset>
        ) : (
          <p>{mayBan ? "No invite lets this account in until someone unbans it. With a new account they could try again." : "They can come back with an invite."}</p>
        )}
        <ReasonField value={reason} onChange={setReason} />
        {leaves && (
          <section className="stack" aria-labelledby="leaves-title">
            <h3 id="leaves-title" className="dialog-section">
              What they leave behind
            </h3>
            {(made.length > 0 || cameBy.length > 0 || webhooks.length > 0) && (
              <fieldset className="choice stack">
                <legend className="visually-hidden">What else to do</legend>
                {made.length > 0 && (
                  <label>
                    <input
                      type="checkbox"
                      checked={mayCancel && on.made}
                      disabled={!mayCancel}
                      onChange={(e) => setPicked({ ...picked, made: e.target.checked })}
                    />
                    <span>
                      <strong>{made.length === 1 ? "Cancel the invite link they made" : `Cancel the ${made.length} invite links they made`}</strong>
                      <small className="muted">
                        {ban
                          ? `Nobody can join by ${made.length === 1 ? "it" : "them"} while they are banned. This keeps it so if they are unbanned.`
                          : `Otherwise anyone who has ${made.length === 1 ? "it" : "them"} can still join, them included.`}
                        {!mayCancel && " Cancelling needs the “Manage community” permission."}
                      </small>
                    </span>
                  </label>
                )}
                {cameBy.length > 0 && (
                  <label>
                    <input
                      type="checkbox"
                      checked={mayCancel && on.cameBy}
                      disabled={!mayCancel}
                      onChange={(e) => setPicked({ ...picked, cameBy: e.target.checked })}
                    />
                    <span>
                      <strong>Cancel the link they came in by</strong>
                      <small className="muted">
                        They know it, so they could use it again{ban ? " with a new account" : ""}.
                        {others > 0 && ` ${people(others)} who joined by it stay. To invite others, make a new link.`}
                        {!mayCancel && " Cancelling needs the “Manage community” permission."}
                      </small>
                    </span>
                  </label>
                )}
                {webhooks.length > 0 && (
                  <label>
                    <input type="checkbox" checked={on.webhooks} onChange={(e) => setPicked({ ...picked, webhooks: e.target.checked })} />
                    <span>
                      <strong>
                        {webhooks.length === 1 ? `Delete their webhook ${webhooks[0].name}` : `Delete their webhooks ${listed(webhooks.map((w) => w.name))}`}
                      </strong>
                      <small className="muted">They know {webhooks.length === 1 ? "its URL" : "the URLs"}, so they could go on posting through {webhooks.length === 1 ? "it" : "them"}.</small>
                    </span>
                  </label>
                )}
              </fieldset>
            )}
            {left.recent.week > 0 && (
              <label>
                <span>Their messages</span>
                <select value={since} onChange={(e) => setSince(Number(e.target.value))}>
                  <option value={0}>Keep them</option>
                  {left.recent.hour > 0 && <option value={HOUR}>Delete the last hour ({messages(left.recent.hour)})</option>}
                  {left.recent.day > 0 && <option value={DAY}>Delete the last day ({messages(left.recent.day)})</option>}
                  <option value={WEEK}>Delete the last 7 days ({messages(left.recent.week)})</option>
                </select>
                <small className="muted">
                  Deletes what this device has, in channels where you can delete: the server can't tell who wrote what. Replies in a thread they
                  started go too.
                </small>
              </label>
            )}
          </section>
        )}
        {brought.length > 0 && <Notice kind="info" still>{`${listed(brought)} joined by their links, and ${brought.length === 1 ? "stays" : "stay"}.`}</Notice>}
        {report && (
          <fieldset className="choice stack">
            <legend className="visually-hidden">The report</legend>
            <label>
              <input type="checkbox" checked={closing} onChange={(e) => setClosing(e.target.checked)} />
              <span>
                <strong>Close the report</strong>
              </span>
            </label>
          </fieldset>
        )}
        {error ? <Notice kind="error">{error}</Notice> : <Told fresh notice={screen.notice} />}
        <FormEnd action={ban ? "Ban" : "Remove"} danger busy={busy && (ban ? "Banning…" : "Removing…")} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
