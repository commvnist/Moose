// Who sees a channel, and what each may do in it.

import { memo, useEffect, useMemo, useState } from "react";
import { Client } from "./client";
import { act, can, roleName, useLocal, type Community } from "./Manage";
import { P, PERMISSIONS, rank, rankOf, roleBelow } from "./permissions";
import { whenQuiet } from "./quiet";
import { ask } from "./ui/ask";
import { Told } from "./ui/Notice";
import type { Channel, Member, Overwrite, Screen } from "./protocol";
import { nameInList } from "./unnamed";

type Answer = "allow" | "inherit" | "deny";
type Subject = { role: number } | { member: string };

const subjectOf = (o: Overwrite): Subject => (o.role !== undefined ? { role: o.role } : { member: o.member! });
const keyOf = (o: Subject) => ("role" in o ? `r${o.role}` : `m${o.member}`);

/// By name, as people read names; one for all, since making one takes long.
const byName = new Intl.Collator();

/// How many members' choices are made with the dialog, and in each step after.
const AT_FIRST = 50;
const AT_A_TIME = 6;

/// The members to choose from, maybe thousands. A browser takes long to make
/// each, so the dialog doesn't wait for them: they come a few at a time while
/// it is quiet, and the rest at once when somebody goes to the list (`all`).
const Choices = memo(function Choices({ members, all }: { members: Member[]; all: boolean }) {
  const [made, setMade] = useState(AT_FIRST);
  const upTo = all ? members.length : made;
  useEffect(() => {
    if (upTo >= members.length) return;
    return whenQuiet(() => setMade(upTo + AT_A_TIME));
  }, [upTo, members.length]);
  const parts = [];
  for (let at = 0; at < Math.min(upTo, members.length); at += AT_A_TIME) parts.push(<Some key={at} members={members} from={at} />);
  return parts;
});

const Some = memo(function Some({ members, from }: { members: Member[]; from: number }) {
  return members.slice(from, from + AT_A_TIME).map((m) => (
    <option key={m.id} value={`m${m.id}`}>
      {nameInList(m)}
      {!m.memberKey && m.address ? ` (${m.address})` : ""}
    </option>
  ));
});

export function Access({ client, screen, community, channel }: { client: Client; screen: Screen; community: Community; channel: Channel }) {
  const [shown, setShown] = useLocal(channel.overwrites, screen.failures);
  const [adding, setAdding] = useState("");
  /// Somebody went to the list of whom to add.
  const [choosing, setChoosing] = useState(false);
  const [open, setOpen] = useState<string | null>(null);
  const me = screen.view!.me;
  const everyone = community.roles.find((r) => r.everyone)!;
  const base = shown.find((o) => o.role === everyone.id);
  const isPrivate = (BigInt(base?.deny ?? 0) & P.viewChannel) !== 0n;
  const subjects = shown.filter((o) => o.role !== everyone.id);
  const permissions = PERMISSIONS.filter((p) => p.channels.includes(channel.kind));

  // Only those below oneself can be given or refused anything.
  const height = rank(community, me);
  const inReach = (s: Subject) =>
    "role" in s ? s.role === everyone.id || roleBelow(community, s.role, height) : s.member === me || rank(community, s.member) < height;
  const listed = new Set(shown.map((o) => keyOf(subjectOf(o))));
  const free = (s: Subject) => !listed.has(keyOf(s)) && inReach(s);
  const roles = community.roles.filter((r) => free({ role: r.id }));
  const sorted = useMemo(
    () => community.members.filter((m) => !m.bot && !m.owner).sort((a, b) => byName.compare(a.nickname || a.name, b.nickname || b.name)),
    [community.members],
  );
  const members = useMemo(
    () => sorted.filter((m) => !listed.has(`m${m.id}`) && (m.id === me || rankOf(community, m) < height)),
    [sorted, community.roles, height, me, [...listed].join()],
  );

  function nameOf(s: Subject): string {
    if ("role" in s) return roleName(community.roles.find((r) => r.id === s.role));
    const m = community.members.find((x) => x.id === s.member);
    return m ? nameInList(m) : "A former member";
  }

  /// Sets all of `s`'s answers here; none of them leaves it unlisted.
  function put(s: Subject, allow: bigint, deny: bigint) {
    const next = { ...s, allow: Number(allow), deny: Number(deny) };
    const others = shown.filter((o) => keyOf(subjectOf(o)) !== keyOf(s));
    const known = others.length < shown.length;
    setShown(
      allow === 0n && deny === 0n ? others : known ? shown.map((o) => (keyOf(subjectOf(o)) === keyOf(s) ? next : o)) : [...shown, next],
    );
    return act(client, { kind: "setOverwrite", channel: channel.id, ...s, allow: next.allow, deny: next.deny });
  }

  async function setPrivate(on: boolean) {
    // Whoever makes a channel private keeps seeing it, unless they could
    // anyway: allowed first, while they still may.
    const mine = shown.find((o) => o.member === me);
    const self = on && !can(community.permissions, P.administrator);
    const allow = BigInt(mine?.allow ?? 0) | P.viewChannel;
    const deny = BigInt(mine?.deny ?? 0) & ~P.viewChannel;
    const closed = {
      role: everyone.id,
      allow: Number(BigInt(base?.allow ?? 0) & ~P.viewChannel),
      deny: Number(on ? BigInt(base?.deny ?? 0) | P.viewChannel : BigInt(base?.deny ?? 0) & ~P.viewChannel),
    };
    setShown([
      ...shown.filter((o) => o.role !== everyone.id && !(self && o.member === me)),
      closed,
      ...(self ? [{ member: me, allow: Number(allow), deny: Number(deny) }] : []),
    ]);
    if (self && !(await act(client, { kind: "setOverwrite", channel: channel.id, member: me, allow: Number(allow), deny: Number(deny) }))) return;
    await act(client, { kind: "setOverwrite", channel: channel.id, ...closed });
  }

  function add() {
    const s: Subject = adding.startsWith("r") ? { role: Number(adding.slice(1)) } : { member: adding.slice(1) };
    setAdding("");
    void put(s, P.viewChannel, 0n);
  }

  async function remove(s: Subject) {
    if ("member" in s && s.member === me && isPrivate && !can(community.permissions, P.administrator)) {
      const yes = await ask({
        title: `Remove yourself from ${channel.kind === "voice" ? "" : "#"}${channel.name}?`,
        about: "You may stop seeing it, and then only someone else can add you again.",
        act: "Remove",
      });
      if (!yes) return;
    }
    void put(s, 0n, 0n);
  }

  const row = (s: Subject, o: Overwrite | undefined, removable: boolean) => {
    const key = keyOf(s);
    const name = nameOf(s);
    const allow = BigInt(o?.allow ?? 0);
    const deny = BigInt(o?.deny ?? 0);
    const reach = inReach(s);
    const sees = (allow & P.viewChannel) !== 0n ? "Can see it" : (deny & P.viewChannel) !== 0n ? "Can't see it" : null;
    return (
      <li key={key} className="stack">
        <div className="row spread">
          <span>
            <strong dir="auto">{name}</strong>
            <small className="muted line">
              {"role" in s ? "Role" : "Member"}
              {sees && ` · ${sees}`}
              {!reach && " · above you, so you can't change it"}
            </small>
          </span>
          {reach && (
            <span className="row">
              <button aria-expanded={open === key} aria-label={`Permissions of ${name}`} onClick={() => setOpen(open === key ? null : key)}>
                Permissions
              </button>
              {removable && (
                <button aria-label={`Remove ${name}`} onClick={() => void remove(s)}>
                  Remove
                </button>
              )}
            </span>
          )}
        </div>
        {reach && open === key && (
          <table className="tristate">
            <tbody>
              {permissions.map((p) => {
                const now: Answer = (allow & p.bit) !== 0n ? "allow" : (deny & p.bit) !== 0n ? "deny" : "inherit";
                return (
                  <tr key={p.name}>
                    <th scope="row">{p.name}</th>
                    <td>
                      <div role="radiogroup" aria-label={`${p.name} for ${name}`} className="segmented">
                        {(["deny", "inherit", "allow"] as Answer[]).map((a) => (
                          <label key={a} className={now === a ? `on ${a}` : a}>
                            <input
                              type="radio"
                              name={`${key}-${p.bit}`}
                              checked={now === a}
                              onChange={() =>
                                void put(s, a === "allow" ? allow | p.bit : allow & ~p.bit, a === "deny" ? deny | p.bit : deny & ~p.bit)
                              }
                            />
                            {a === "allow" ? "Allow" : a === "deny" ? "Deny" : "Default"}
                          </label>
                        ))}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </li>
    );
  };

  return (
    <div className="stack">
      {/* A category has permissions only where another app set them. */}
      {channel.synced && channel.overwrites.length > 0 && (
        <p className="muted">
          This channel follows its category's permissions. Changing them here gives it its own, starting from the category's.
        </p>
      )}
      <label className="toggle">
        <input type="checkbox" checked={isPrivate} onChange={(e) => void setPrivate(e.target.checked)} />
        <span>
          <strong>Private channel</strong>
          <small className="muted">
            Only the roles, members and bots below that are allowed to can see it, and the owner and administrators, who always can.
          </small>
        </span>
      </label>
      <Told fresh notice={screen.notice} failures={screen.failures} />
      <h3 className="dialog-section">Roles and members with permissions of their own</h3>
      <form
        className="field-row"
        onSubmit={(e) => {
          e.preventDefault();
          if (adding) add();
        }}
      >
        <label>
          <span>Add a role or member</span>
          <select value={adding} onChange={(e) => setAdding(e.target.value)} onFocus={() => setChoosing(true)} onPointerDown={() => setChoosing(true)}>
            <option value="">Choose…</option>
            {roles.length > 0 && (
              <optgroup label="Roles">
                {roles.map((r) => (
                  <option key={r.id} value={`r${r.id}`}>
                    {r.name}
                  </option>
                ))}
              </optgroup>
            )}
            {members.length > 0 && (
              <optgroup label="Members">
                <Choices members={members} all={choosing} />
              </optgroup>
            )}
          </select>
        </label>
        <button disabled={!adding}>Add</button>
      </form>
      {isPrivate && channel.kind === "text" && (
        <p className="muted">
          Whoever you add can also read what was written before, unless “Read message history” is denied. Whoever you remove keeps what
          their device already has.
        </p>
      )}
      <ul className="plain links">
        {subjects.map((o) => row(subjectOf(o), o, true))}
        {row({ role: everyone.id }, base, false)}
      </ul>
    </div>
  );
}
