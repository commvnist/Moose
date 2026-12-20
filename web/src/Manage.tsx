// Managing a community: channels and categories, roles, members, channel
// permissions, invites, bans and the audit log. Every change goes to the
// worker as an action; the worker signs it and the community applies it
// only if the member's permissions allow it, so these screens offer what
// the member can do but enforce nothing themselves.

import { useEffect, useId, useState, type FormEvent, type ReactNode } from "react";
import { full, time } from "./dates";
import { Client } from "./client";
import { KeyChangeNotice, VerifiedBadge, VerifyDialog } from "./Verify";
import { Choice } from "./VoiceSettings";
import { P, permissionWords } from "./permissions";
import { Add } from "./ui/Add";
import { ask } from "./ui/ask";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { MoveTo, useMove } from "./ui/MoveTo";
import { SectionEnd, SettingsSurface, type Section } from "./ui/SettingsSurface";
import { Notice, Told } from "./ui/Notice";
import { originOf } from "./links";
import type {
  Action,
  AuditEntry,
  AutomodRule,
  BotCard,
  Category,
  Channel,
  CommunityCopies,
  Member,
  Overwrite,
  Role,
  Screen,
  Verification,
  View,
  Webhook,
} from "./protocol";

export type Community = NonNullable<View["community"]>;

/// What a bot is granted in each channel picked for it: to read, answer
/// and read back.
const BOT_GRANT = Number(P.viewChannel | P.sendMessages | P.readMessageHistory);

/// Whether a permission set holds a permission; administrators hold all.
export function can(permissions: number, bit: bigint): boolean {
  const p = BigInt(permissions);
  return (p & P.administrator) !== 0n || (p & bit) !== 0n;
}

export function act(client: Client, action: Action) {
  return client.request({ op: "act", action });
}

/// A value shown before the change that sets it has come back: starts as
/// `value` and follows it whenever it changes, so that several quick
/// edits each build on the one before instead of on what was last applied.
/// A refused change (`failures` grows) drops what was shown back to
/// `value`.
function useLocal<T>(value: T, failures: number): [T, (next: T) => void] {
  const seen = JSON.stringify([value, failures]);
  const [state, setState] = useState({ value, seen });
  if (state.seen !== seen) {
    setState({ value, seen });
    return [value, (next) => setState({ value: next, seen })];
  }
  return [state.value, (next) => setState({ value: next, seen })];
}

/// A row of a dialog: what it is at the left, and what can be done about
/// it, one or two buttons, at the right.
export function Setting({
  name,
  about,
  mark,
  children,
}: {
  name: string;
  about?: string;
  /// How it stands, as a mark after its name.
  mark?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="setting">
      <span>
        <strong>
          {name}
          {mark}
        </strong>
        {about && <small className="muted">{about}</small>}
      </span>
      {children}
    </div>
  );
}

// -- Ordering -----------------------------------------------------------------

/// Puts `id` at place `to` among `siblings` (sorted as shown, with or
/// without it), as the positions that change.
function placed<T extends { id: number; position: number }>(siblings: T[], id: number, to: number): [number, number][] {
  const order = siblings.map((s) => s.id).filter((s) => s !== id);
  order.splice(to, 0, id);
  return order
    .map((sid, position): [number, number] => [sid, position])
    .filter(([sid, position]) => siblings.find((s) => s.id === sid)?.position !== position);
}

export function byPosition<T extends { id: number; position: number }>(list: T[]): T[] {
  return [...list].sort((a, b) => a.position - b.position || a.id - b.id);
}

/// Where something goes among `others`, its siblings as shown.
function PositionSelect({ others, value, onChange }: { others: { id: number; name: string }[]; value: number; onChange: (to: number) => void }) {
  return (
    <label>
      <span>Position</span>
      <select value={value} onChange={(e) => onChange(Number(e.target.value))}>
        <option value={0}>First</option>
        {others.map((o, i) => (
          <option key={o.id} value={i + 1}>
            After {o.name}
          </option>
        ))}
      </select>
    </label>
  );
}

// -- Channels and categories --------------------------------------------------

/// Text channel names are lower case with dashes for spaces, as people
/// type them after #; voice channel names stay as written.
function channelName(name: string, voice: boolean): string {
  const trimmed = name.trim();
  return voice ? trimmed : trimmed.toLowerCase().replace(/\s+/g, "-");
}

function CategorySelect({
  categories,
  value,
  onChange,
}: {
  categories: Category[];
  value: number | null;
  onChange: (v: number | null) => void;
}) {
  return (
    <label>
      <span>Category</span>
      <select value={value ?? ""} onChange={(e) => onChange(e.target.value ? Number(e.target.value) : null)}>
        <option value="">None</option>
        {byPosition(categories).map((k) => (
          <option key={k.id} value={k.id}>
            {k.name}
          </option>
        ))}
      </select>
    </label>
  );
}

export function CreateChannel({
  client,
  screen,
  community,
  category,
  onClose,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  category: number | null;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  const [kind, setKind] = useState<"text" | "forum" | "voice">("text");
  const voice = kind === "voice";
  const [inside, setInside] = useState<number | null>(category);
  const clean = channelName(name, voice);
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!clean) return;
    await act(client, { kind: "createChannel", name: clean, voice, forum: kind === "forum", category: inside ?? undefined });
    onClose();
  }
  return (
    <Dialog title="Create channel" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <Choice
          label="Type"
          name="kind"
          value={kind}
          options={[
            { value: "text", name: "Text" },
            { value: "forum", name: "Forum" },
            { value: "voice", name: "Voice" },
          ]}
          onChange={setKind}
        />
        <label>
          <span>Channel name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder={voice ? "Lounge" : "new-channel"} maxLength={100} autoFocus data-autofocus />
        </label>
        {community.categories.length > 0 && <CategorySelect categories={community.categories} value={inside} onChange={setInside} />}
        <Told fresh notice={screen.notice} />
        <FormEnd action="Create channel" disabled={!clean} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

export function CreateCategory({ client, screen, onClose }: { client: Client; screen: Screen; onClose: () => void }) {
  const [name, setName] = useState("");
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!name.trim()) return;
    await act(client, { kind: "createCategory", name: name.trim() });
    onClose();
  }
  return (
    <Dialog title="Create category" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <label>
          <span>Category name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="e.g. Projects" maxLength={100} autoFocus data-autofocus />
        </label>
        <Told fresh notice={screen.notice} />
        <FormEnd action="Create category" disabled={!name.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

export function CategorySettings({
  client,
  screen,
  community,
  category,
  onClose,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  category: Category;
  onClose: () => void;
}) {
  // What was typed and not yet saved, as for a channel.
  const [draft, setDraft] = useState<string | null>(null);
  const name = draft ?? category.name;
  const siblings = byPosition(community.categories);
  const at = siblings.findIndex((k) => k.id === category.id);
  const [chosen, setChosen] = useState<number | null>(null);
  const to = chosen ?? at;
  const renamed = name.trim() !== category.name;
  return (
    <Dialog title={`Edit ${category.name}`} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          if (!name.trim()) return;
          if (renamed) void act(client, { kind: "editCategory", category: category.id, name: name.trim() });
          if (to !== at) {
            for (const [id, position] of placed(siblings, category.id, to)) void act(client, { kind: "editCategory", category: id, position });
          }
          onClose();
        }}
      >
        <label>
          <span>Category name</span>
          <input value={name} onChange={(e) => setDraft(e.target.value)} maxLength={100} />
        </label>
        {siblings.length > 1 && (
          <PositionSelect others={siblings.filter((k) => k.id !== category.id)} value={to} onChange={setChosen} />
        )}
        <Told fresh notice={screen.notice} />
        <FormEnd action="Save" disabled={!name.trim() || (!renamed && to === at)} onCancel={onClose} />
      </form>
      <div className="stack apart">
        <Setting name="Delete category" about="Its channels stay.">
          <button
            type="button"
            className="danger"
            aria-label="Delete category"
            onClick={async () => {
              if (!(await ask({ title: `Delete the ${category.name} category?`, about: "Its channels stay.", act: "Delete" }))) return;
              await act(client, { kind: "deleteCategory", category: category.id });
              onClose();
            }}
          >
            Delete
          </button>
        </Setting>
      </div>
    </Dialog>
  );
}

/// Slow mode's choices; the log takes up to 6 hours.
const SLOWMODES: [string, number][] = [
  ["Off", 0],
  ["5 seconds", 5],
  ["10 seconds", 10],
  ["30 seconds", 30],
  ["1 minute", 60],
  ["5 minutes", 300],
  ["15 minutes", 900],
  ["1 hour", 3600],
  ["6 hours", 21600],
];

/// A slow mode's interval in words.
export function slowmodeText(seconds: number): string {
  const listed = SLOWMODES.find(([, s]) => s === seconds);
  if (listed) return listed[0];
  return seconds < 60 ? `${seconds} seconds` : `${Math.round(seconds / 60)} minutes`;
}

export function ChannelSettings({
  client,
  screen,
  community,
  channel,
  onClose,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  channel: Channel;
  onClose: () => void;
}) {
  const voice = channel.kind === "voice";
  // What was changed here and not yet saved; the rest follows the channel,
  // so saving never puts back what someone else changed meanwhile.
  const [draft, setDraft] = useState<Partial<Pick<Channel, "name" | "topic" | "category" | "slowmode">>>({});
  const { name, topic, category, slowmode } = { ...channel, ...draft };
  const everyone = community.roles.find((r) => r.everyone);
  const everyoneOverwrite = channel.overwrites.find((o) => o.role === everyone?.id);
  const [isPrivate, setShownPrivate] = useLocal(
    everyoneOverwrite ? (BigInt(everyoneOverwrite.deny) & P.viewChannel) !== 0n : false,
    screen.failures,
  );
  // Its place among the channels of the category chosen: until one is
  // picked, where its position puts it.
  const siblings = byPosition(community.channels.filter((c) => c.category === category || c.id === channel.id));
  const others = siblings.filter((c) => c.id !== channel.id);
  const at = siblings.findIndex((c) => c.id === channel.id);
  const [chosen, setChosen] = useState<number | null>(null);
  const to = chosen ?? at;

  const clean = channelName(name, voice);
  const changed =
    clean !== channel.name || topic.trim() !== channel.topic || slowmode !== channel.slowmode || category !== channel.category || to !== at;

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!clean || !changed) return;
    await act(client, {
      kind: "editChannel",
      channel: channel.id,
      name: clean !== channel.name ? clean : undefined,
      topic: topic.trim() !== channel.topic ? topic.trim() : undefined,
      slowmode: slowmode !== channel.slowmode ? slowmode : undefined,
      // Out of a category is category 0 in the log's terms.
      category: category !== channel.category ? (category ?? 0) : undefined,
      position: to !== at ? to : undefined,
    });
    if (to !== at) {
      for (const [id, position] of placed(siblings, channel.id, to)) {
        if (id !== channel.id) await act(client, { kind: "editChannel", channel: id, position });
      }
    }
    setDraft({});
    setChosen(null);
  }

  async function setPrivate(on: boolean) {
    if (!everyone) return;
    setShownPrivate(on);
    const allow = BigInt(everyoneOverwrite?.allow ?? 0) & ~P.viewChannel;
    const deny = on
      ? BigInt(everyoneOverwrite?.deny ?? 0) | P.viewChannel
      : BigInt(everyoneOverwrite?.deny ?? 0) & ~P.viewChannel;
    // Whoever makes a channel private keeps seeing it, unless they could
    // anyway.
    if (on && !can(community.permissions, P.administrator)) {
      const mine = channel.overwrites.find((o) => o.member === screen.view?.me);
      await act(client, {
        kind: "setOverwrite",
        channel: channel.id,
        member: screen.view!.me,
        allow: Number(BigInt(mine?.allow ?? 0) | P.viewChannel),
        deny: Number(BigInt(mine?.deny ?? 0) & ~P.viewChannel),
      });
    }
    await act(client, { kind: "setOverwrite", channel: channel.id, role: everyone.id, allow: Number(allow), deny: Number(deny) });
  }

  const form = useId();
  const overview = (
    <>
      <form id={form} className="stack" onSubmit={(e) => void save(e)}>
        <label>
          <span>Channel name</span>
          <input value={name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} maxLength={100} />
        </label>
        {!voice && (
          <label>
            <span>Topic</span>
            <input value={topic} onChange={(e) => setDraft({ ...draft, topic: e.target.value })} maxLength={1024} placeholder="What's this channel about?" />
          </label>
        )}
        {!voice && (
          <label>
            <span>Slow mode</span>
            <select value={slowmode} onChange={(e) => setDraft({ ...draft, slowmode: Number(e.target.value) })}>
              {SLOWMODES.map(([text, seconds]) => (
                <option key={seconds} value={seconds}>
                  {text}
                </option>
              ))}
            </select>
            <small className="muted">How long each member waits between messages here. Moderators are exempt.</small>
          </label>
        )}
        {community.categories.length > 0 && (
          <CategorySelect categories={community.categories} value={category} onChange={(next) => {
              setDraft({ ...draft, category: next });
              setChosen(null);
            }}
          />
        )}
        {others.length > 0 && (
          <PositionSelect
            others={others.map((c) => ({ id: c.id, name: c.kind === "voice" ? c.name : `#${c.name}` }))}
            value={to}
            onChange={setChosen}
          />
        )}
        <Told fresh notice={screen.notice} />
        <SectionEnd
          form={form}
          changed={changed}
          disabled={!clean}
          onUndo={() => {
            setDraft({});
            setChosen(null);
          }}
        />
      </form>
      <div className="apart">
        <Setting name="Delete channel" about={voice ? undefined : "Its messages go with it."}>
          <button
            type="button"
            className="danger"
            aria-label="Delete channel"
            onClick={async () => {
              const yes = await ask({
                title: `Delete ${voice ? "" : "#"}${channel.name}?`,
                about: voice ? "It can't be brought back." : "Its messages go with it, and can't be brought back.",
                act: "Delete",
              });
              if (!yes) return;
              await act(client, { kind: "deleteChannel", channel: channel.id });
              onClose();
            }}
          >
            Delete
          </button>
        </Setting>
      </div>
    </>
  );
  const permissions = (
    <>
      {channel.synced && (
        <p className="muted">
          This channel follows its category's permissions. Changing them here gives it its own, starting from the category's.
        </p>
      )}
      <label className="toggle">
        <input type="checkbox" checked={isPrivate} onChange={(e) => void setPrivate(e.target.checked)} />
        <span>
          <strong>Private channel</strong>
          <small className="muted">Only the roles and members you allow below can see it.</small>
        </span>
      </label>
      <Told fresh notice={screen.notice} />
      <Overwrites client={client} screen={screen} community={community} channel={channel} />
    </>
  );
  const sections: Section[] = [];
  if (can(community.permissions, P.manageChannels)) sections.push({ id: "overview", name: "Overview", body: overview });
  if (can(community.permissions, P.manageRoles)) sections.push({ id: "permissions", name: "Permissions", body: permissions });
  return <SettingsSurface title={`${voice ? "" : "#"}${channel.name}`} sections={sections} onClose={onClose} />;
}

type Setting = "allow" | "inherit" | "deny";

function Overwrites({ client, screen, community, channel }: { client: Client; screen: Screen; community: Community; channel: Channel }) {
  const [subjects, setSubjects] = useLocal(channel.overwrites, screen.failures);
  const [adding, setAdding] = useState("");
  const names = community.permissionNames.filter((p) => p.channel).map((p) => ({ value: p.value, ...permissionWords(p) }));
  const missing = community.roles.filter((r) => !subjects.some((o) => o.role === r.id));
  const [open, setOpen] = useState<string | null>(null);

  function subjectName(o: Overwrite): string {
    if (o.role !== undefined) return roleName(community.roles.find((r) => r.id === o.role));
    const m = community.members.find((x) => x.id === o.member);
    return m ? m.nickname || m.name : "A former member";
  }

  function key(o: Overwrite) {
    return o.role !== undefined ? `r${o.role}` : `m${o.member}`;
  }

  function set(o: Overwrite, bit: bigint, to: Setting) {
    let allow = BigInt(o.allow) & ~bit;
    let deny = BigInt(o.deny) & ~bit;
    if (to === "allow") allow |= bit;
    if (to === "deny") deny |= bit;
    setSubjects(subjects.map((x) => (key(x) === key(o) ? { ...x, allow: Number(allow), deny: Number(deny) } : x)));
    void act(client, {
      kind: "setOverwrite",
      channel: channel.id,
      ...(o.role !== undefined ? { role: o.role } : { member: o.member }),
      allow: Number(allow),
      deny: Number(deny),
    });
  }

  return (
    <section className="overwrites" aria-label="Permissions by role and member">
      <ul className="subjects">
        {subjects.map((o) => (
          <li key={key(o)}>
            <button className="subject" aria-expanded={open === key(o)} onClick={() => setOpen(open === key(o) ? null : key(o))}>
              {subjectName(o)}
            </button>
            {open === key(o) && (
              <table className="tristate">
                <tbody>
                  {names.map(({ value, name, about }) => {
                    const bit = BigInt(value);
                    const current: Setting =
                      (BigInt(o.allow) & bit) !== 0n ? "allow" : (BigInt(o.deny) & bit) !== 0n ? "deny" : "inherit";
                    return (
                      <tr key={value}>
                        <th scope="row">
                          {name}
                          {about && <small className="muted">{about}</small>}
                        </th>
                        <td>
                          <div role="radiogroup" aria-label={`${name} for ${subjectName(o)}`} className="segmented">
                            {(["deny", "inherit", "allow"] as Setting[]).map((s) => (
                              <label key={s} className={current === s ? `on ${s}` : s}>
                                <input
                                  type="radio"
                                  name={`${key(o)}-${value}`}
                                  checked={current === s}
                                  onChange={() => set(o, bit, s)}
                                />
                                {s === "allow" ? "Allow" : s === "deny" ? "Deny" : "Default"}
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
        ))}
      </ul>
      {missing.length > 0 && (
        <Add what="Add role…" empty={subjects.length === 0 && "Everyone has their roles' permissions here."}>
          {(close) => (
            <form
              className="stack"
              onSubmit={(e) => {
                e.preventDefault();
                const role = Number(adding) || missing[0].id;
                setAdding("");
                setOpen(`r${role}`);
                // An overwrite that changes nothing isn't kept, so the role
                // is listed here until one of its settings is chosen.
                setSubjects([...subjects, { role, allow: 0, deny: 0 }]);
                close();
              }}
            >
              <label>
                <span>Role to add</span>
                <select value={adding || missing[0].id} onChange={(e) => setAdding(e.target.value)}>
                  {missing.map((r) => (
                    <option key={r.id} value={r.id}>
                      {roleName(r)}
                    </option>
                  ))}
                </select>
              </label>
              <FormEnd action="Add role" onCancel={close} />
            </form>
          )}
        </Add>
      )}
    </section>
  );
}

function roleName(r: Role | undefined): string {
  if (!r) return "A deleted role";
  return r.everyone ? "@everyone" : r.name;
}

/// A role by its name, with a bar in its colour before it: never a dot,
/// which says that someone is there or something waits.
export function RoleTag({ role }: { role: Role }) {
  return (
    <span className="role-tag">
      <span className="swatch" ref={(el) => el?.style.setProperty("--swatch", colorOf(role.color))} />
      <span>{roleName(role)}</span>
    </span>
  );
}

// -- Community settings -------------------------------------------------------

export function CommunitySettings({
  client,
  screen,
  community,
  onLeave,
  onClose,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  /// Left out for its owner, who can't leave it.
  onLeave?: () => void;
  onClose: () => void;
}) {
  const p = community.permissions;
  const part = { client, screen, community };
  const sections: Section[] = [{ id: "overview", name: "Overview", body: <Overview {...part} onLeave={onLeave} /> }];
  const add = (bit: bigint, id: string, name: string, body: ReactNode) => can(p, bit) && sections.push({ id, name, body });
  add(P.manageServer, "moderation", "Moderation", <Moderation {...part} />);
  add(P.manageRoles, "roles", "Roles", <Roles {...part} />);
  add(P.banMembers, "bans", "Bans", <Bans {...part} />);
  add(P.manageServer, "bots", "Bots", <Bots {...part} />);
  add(P.manageChannels, "webhooks", "Webhooks", <Webhooks {...part} />);
  add(P.viewAuditLog, "audit", "Audit log", <Audit client={client} community={community} />);
  return <SettingsSurface title="Community settings" sections={sections} onClose={onClose} />;
}

/// What the community is, for every member, and the way out of it.
function Overview({
  client,
  screen,
  community,
  onLeave,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  onLeave?: () => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const name = draft ?? community.name;
  const changed = name.trim() !== community.name;
  const form = useId();
  const manages = can(community.permissions, P.manageServer);
  return (
    <>
      {manages ? (
        <form
          id={form}
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            if (name.trim() && changed) void act(client, { kind: "rename", name: name.trim() });
          }}
        >
          <label>
            <span>Community name</span>
            <input value={name} onChange={(e) => setDraft(e.target.value)} maxLength={100} />
          </label>
          <Told fresh notice={screen.notice} />
          <SectionEnd form={form} changed={changed} disabled={!name.trim()} onUndo={() => setDraft(null)} />
        </form>
      ) : (
        <>
          <Setting name="Community name" about={community.name} />
          <Setting name="Members" about={String(community.members.length)} />
        </>
      )}
      {manages && screen.copies && <Copies client={client} place={screen.host} name={community.name} copies={screen.copies} />}
      {onLeave && (
        <div className="apart">
          <Setting name="Leave community" about="The messages your devices kept of it are deleted.">
            <button type="button" className="danger" aria-label={`Leave ${community.name}`} onClick={onLeave}>
              Leave
            </button>
          </Setting>
        </div>
      )}
    </>
  );
}

/// Whether servers in a network with the community's server keep copies of
/// it, so its history and members survive that server: named in its log,
/// once no invite link for anyone would reveal its code to them.
function Copies({
  client,
  place,
  name,
  copies,
}: {
  client: Client;
  /// The community's key and name.
  place: string;
  name: string;
  copies: CommunityCopies;
}) {
  const host = copies.hub;
  const move = useMove(place);
  const [asked, setBusy] = useState(false);
  const busy = asked || (move !== null && move.failed === null);
  const [error, setError] = useState<string | null>(null);
  const run = (
    request:
      | { op: "setCommunityCopies"; on: boolean }
      | { op: "revokeRevealingInvites" },
  ) => {
    setBusy(true);
    setError(null);
    client
      .request(request)
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  return (
    <section className="stack" aria-label="Copies on other servers">
      <h4 className="dialog-section">Copies on other servers</h4>
      {copies.named.length > 0 ? (
        <Setting name="Copies" about={`This community's history is also kept on: ${copies.named.join(", ")}.`}>
          <button type="button" disabled={busy} onClick={() => run({ op: "setCommunityCopies", on: false })}>
            Stop keeping copies
          </button>
        </Setting>
      ) : copies.network.length === 0 ? (
        <Setting name="Copies" about={`Its history depends on ${host} alone: no server in its network keeps copies of communities.`} />
      ) : copies.revealing > 0 ? (
        <Setting
          name="Copies"
          about={`${host} is in a network with ${copies.network.join(", ")}, which can keep copies of its history. First revoke the ${
            copies.revealing === 1 ? "invite link for anyone made before: it" : `${copies.revealing} invite links for anyone made before: they`
          } would show those servers a code that lets anyone join.`}
        >
          <button type="button" disabled={busy} onClick={() => run({ op: "revokeRevealingInvites" })}>
            Revoke {copies.revealing === 1 ? "it" : "them"}
          </button>
        </Setting>
      ) : (
        <Setting name="Copies" about={`${host} is in a network with ${copies.network.join(", ")}, which can keep copies of its history.`}>
          <button
            type="button"
            aria-label={`Keep copies on ${host}'s network`}
            disabled={busy}
            onClick={() => run({ op: "setCommunityCopies", on: true })}
          >
            Keep copies
          </button>
        </Setting>
      )}
      <MoveTo
        place={place}
        name={name}
        what="community"
        servers={copies.moveTo}
        disabled={asked}
        row={(to, button) => (
          <Setting name={`Move to ${to}`} about={`Everyone's app follows it there. ${host} keeps its history, but takes no more messages.`}>
            {button}
          </Setting>
        )}
        run={(to) => client.request({ op: "moveCommunity", to })}
      />
      {error && <Notice kind="error">{error}</Notice>}
    </section>
  );
}

const LEVELS: [Verification, string, string][] = [
  ["none", "None", "New members can send and speak at once."],
  ["wait", "Wait 10 minutes", "New members can read at once, and send or speak 10 minutes after joining."],
  ["approval", "Approval", "New members can read, and send or speak once a moderator approves them. Everyone here now is approved."],
];

/// Verification for new members and the automod rules.
function Moderation({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [level, setLevel] = useLocal(community.verification, screen.failures);
  return (
    <div className="stack">
      <fieldset className="choice stack">
        <legend>Verification for new members</legend>
        <p className="muted">Members holding any role are never held back.</p>
        {LEVELS.map(([value, title, detail]) => (
          <label key={value} className="toggle">
            <input
              type="radio"
              name="verification"
              checked={level === value}
              onChange={() => {
                setLevel(value);
                void act(client, { kind: "setVerification", level: value });
              }}
            />
            <span>
              <strong>{title}</strong>
              <small className="muted">{detail}</small>
            </span>
          </label>
        ))}
      </fieldset>
      <Automod client={client} screen={screen} community={community} />
    </div>
  );
}

/// Splits a list typed one per line or comma-separated.
function listOf(text: string): string[] {
  return text
    .split(/[\n,]/)
    .map((t) => t.trim())
    .filter(Boolean);
}

/// The automod rules: each refuses matching texts on members' devices,
/// and hides any that arrive anyway.
function Automod({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [rules, setRules] = useLocal(community.automod, screen.failures);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<"keywords" | "links">("keywords");
  const [terms, setTerms] = useState("");
  const [allow, setAllow] = useState("");
  const [exemptRoles, setExemptRoles] = useState<number[]>([]);
  const [exemptChannels, setExemptChannels] = useState<number[]>([]);
  const roles = community.roles.filter((r) => !r.everyone);
  const channels = community.channels.filter((c) => c.kind === "text");
  const roleNamed = new Map(community.roles.map((r) => [r.id, roleName(r)]));
  const channelNamed = new Map(community.channels.map((c) => [c.id, `#${c.name}`]));
  const save = (next: AutomodRule[]) => {
    // A rule may only name roles and channels that exist, so ones deleted
    // since a rule was made are dropped from it when the rules are saved.
    const kept = next.map((r) => ({
      ...r,
      exemptRoles: r.exemptRoles.filter((id) => roleNamed.has(id)),
      exemptChannels: r.exemptChannels.filter((id) => channelNamed.has(id)),
    }));
    setRules(kept);
    void act(client, { kind: "setAutomod", rules: kept });
  };
  const toggle = (list: number[], id: number, on: boolean) => (on ? [...list, id] : list.filter((x) => x !== id));
  function add(e: FormEvent) {
    e.preventDefault();
    const rule: AutomodRule =
      kind === "links"
        ? { name: name.trim(), links: { allowedDomains: listOf(allow) }, exemptRoles, exemptChannels }
        : { name: name.trim(), keywords: { terms: listOf(terms), allow: listOf(allow) }, exemptRoles, exemptChannels };
    save([...rules, rule]);
    setName("");
    setTerms("");
    setAllow("");
    setExemptRoles([]);
    setExemptChannels([]);
  }
  const ready = name.trim() && (kind === "links" || listOf(terms).length > 0);
  return (
    <section className="stack" aria-labelledby="automod-title">
      <h4 id="automod-title" className="dialog-section">Automod</h4>
      <p className="muted">
        Every member's app refuses to send a message a rule matches, and hides one that arrives anyway. Members who can manage
        messages are exempt.
      </p>
      {rules.length > 0 && (
        <ul className="plain">
          {rules.map((r, i) => (
            <li key={i} className="setting">
              <span>
                <strong>{r.name}</strong>
                <small className="muted">
                  {r.links
                    ? `Links${r.links.allowedDomains.length ? `, except ${r.links.allowedDomains.join(", ")}` : ""}`
                    : (r.keywords?.terms ?? []).join(", ")}
                </small>
                {(r.exemptRoles.length > 0 || r.exemptChannels.length > 0) && (
                  <small className="muted">
                    Not applied to{" "}
                    {[
                      ...r.exemptRoles.map((id) => roleNamed.get(id)),
                      ...r.exemptChannels.map((id) => channelNamed.get(id)),
                    ]
                      .filter(Boolean)
                      .join(", ")}
                  </small>
                )}
              </span>
              <button
                onClick={async () => {
                  const yes = await ask({
                    title: `Delete the rule ${r.name}?`,
                    about: "New messages are no longer checked against it.",
                    act: "Delete",
                  });
                  if (yes) save(rules.filter((_, j) => j !== i));
                }}
                aria-label={`Delete rule ${r.name}`}
              >
                Delete
              </button>
            </li>
          ))}
        </ul>
      )}
      {rules.length < 10 && (
        <Add what="New rule…" empty={rules.length === 0 && "No rules yet."}>
          {(close) => (
            <form
              className="stack"
              onSubmit={(e) => {
                add(e);
                close();
              }}
            >
              <h4 className="dialog-section">New rule</h4>
              <label>
                <span>Rule name</span>
                <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} placeholder="No spam links" />
              </label>
              <Choice
                label="Matches"
                name="automod-kind"
                value={kind}
                options={[
                  { value: "keywords", name: "Words" },
                  { value: "links", name: "Links" },
                ]}
                onChange={setKind}
              />
              {kind === "keywords" && (
                <label>
                  <span>Words and phrases, one per line</span>
                  <textarea value={terms} onChange={(e) => setTerms(e.target.value)} rows={3} />
                  <small className="muted">
                    Each matches whole words. Put * at its start or end to match more letters there. In languages written without
                    spaces, such as Chinese or Japanese, write *term*.
                  </small>
                </label>
          )}
          <label>
            <span>{kind === "links" ? "Allowed domains, one per line" : "Words never matched, one per line"}</span>
            <textarea value={allow} onChange={(e) => setAllow(e.target.value)} rows={2} placeholder={kind === "links" ? "example.com" : ""} />
          </label>
          {roles.length > 0 && (
            <fieldset className="permissions">
              <legend>Roles the rule doesn't apply to</legend>
              {roles.map((r) => (
                <label key={r.id}>
                  <input
                    type="checkbox"
                    checked={exemptRoles.includes(r.id)}
                    onChange={(e) => setExemptRoles(toggle(exemptRoles, r.id, e.target.checked))}
                  />
                  <span>{roleName(r)}</span>
                </label>
              ))}
            </fieldset>
          )}
          {channels.length > 0 && (
            <fieldset className="permissions">
              <legend>Channels the rule doesn't apply to</legend>
              {channels.map((c) => (
                <label key={c.id}>
                  <input
                    type="checkbox"
                    checked={exemptChannels.includes(c.id)}
                    onChange={(e) => setExemptChannels(toggle(exemptChannels, c.id, e.target.checked))}
                  />
                  <span>#{c.name}</span>
                </label>
              ))}
            </fieldset>
          )}
          <FormEnd action="Create rule" disabled={!ready} onCancel={close} />
        </form>
          )}
        </Add>
      )}
      <Told fresh notice={screen.notice} />
    </section>
  );
}

function Roles({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [selected, setSelected] = useState<number | null>(community.roles[0]?.id ?? null);
  const [newName, setNewName] = useState("");
  // The roles there were when one was asked for: the one that isn't among
  // them is the new one, and is opened.
  const [before, setBefore] = useState<number[] | null>(null);
  const made = before && community.roles.find((r) => !before.includes(r.id));
  if (made) {
    setBefore(null);
    setSelected(made.id);
  }
  const role = community.roles.find((r) => r.id === selected) ?? null;
  return (
    <div className="roles">
      <div className="role-list">
        <ul className="plain">
          {community.roles.map((r) => (
            <li key={r.id}>
              <button className={r.id === selected ? "role-item active" : "role-item"} aria-current={r.id === selected} onClick={() => setSelected(r.id)}>
                <RoleTag role={r} />
              </button>
            </li>
          ))}
        </ul>
        <Add what="New role…">
          {(close) => (
            <form
              className="stack"
              onSubmit={(e) => {
                e.preventDefault();
                const name = newName.trim();
                if (!name) return;
                setNewName("");
                setBefore(community.roles.map((r) => r.id));
                void act(client, { kind: "createRole", name });
                close();
              }}
            >
              <label>
                <span>New role name</span>
                <input value={newName} onChange={(e) => setNewName(e.target.value)} maxLength={100} />
              </label>
              <FormEnd action="Create" disabled={!newName.trim()} onCancel={close} />
            </form>
          )}
        </Add>
      </div>
      <div className="role-editor">
        {role ? <RoleEditor key={role.id} client={client} screen={screen} community={community} role={role} /> : <p className="muted">Pick a role.</p>}
      </div>
    </div>
  );
}

/// A role's colour; grey until one is chosen.
function colorOf(color: number): string {
  return color ? `#${color.toString(16).padStart(6, "0")}` : "#99aab5";
}

function RoleEditor({ client, screen, community, role }: { client: Client; screen: Screen; community: Community; role: Role }) {
  const [permissions, setPermissions] = useLocal(role.permissions, screen.failures);
  const [hoist, setHoist] = useLocal(role.hoist, screen.failures);
  const [mentionable, setMentionable] = useLocal(role.mentionable, screen.failures);
  const form = useId();
  const [draft, setDraft] = useState<{ name?: string; color?: string }>({});
  const before = { name: role.name, color: colorOf(role.color) };
  const { name, color } = { ...before, ...draft };
  const groups: [string, (bit: bigint) => boolean][] = [
    ["General", (b) => b < 1n << 16n],
    ["Text", (b) => b >= 1n << 16n && b < 1n << 32n],
    ["Voice", (b) => b >= 1n << 32n],
  ];
  function toggle(value: number, on: boolean) {
    const bit = BigInt(value);
    const next = Number(on ? BigInt(permissions) | bit : BigInt(permissions) & ~bit);
    setPermissions(next);
    void act(client, { kind: "editRole", role: role.id, permissions: next });
  }
  return (
    <div className="stack">
      {!role.everyone && (
        <>
          <form
            id={form}
            className="field-row"
            onSubmit={(e) => {
              e.preventDefault();
              void act(client, {
                kind: "editRole",
                role: role.id,
                name: name.trim() && name.trim() !== role.name ? name.trim() : undefined,
                color: parseInt(color.slice(1), 16),
              });
            }}
          >
            <label>
              <span>Role name</span>
              <input value={name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} maxLength={100} />
            </label>
            <input type="color" value={color} onChange={(e) => setDraft({ ...draft, color: e.target.value })} aria-label="Role colour" />
            <SectionEnd
              form={form}
              changed={name.trim() !== before.name || color !== before.color}
              disabled={!name.trim()}
              onUndo={() => setDraft({})}
            />
          </form>
          <label className="toggle">
            <input
              type="checkbox"
              checked={hoist}
              onChange={(e) => {
                setHoist(e.target.checked);
                void act(client, { kind: "editRole", role: role.id, hoist: e.target.checked });
              }}
            />
            <span>Show its members separately in the member list</span>
          </label>
          <label className="toggle">
            <input
              type="checkbox"
              checked={mentionable}
              onChange={(e) => {
                setMentionable(e.target.checked);
                void act(client, { kind: "editRole", role: role.id, mentionable: e.target.checked });
              }}
            />
            <span>Let anyone @mention this role</span>
          </label>
        </>
      )}
      {role.everyone && <p className="muted">What every member can do, whatever other roles they have.</p>}
      <Told fresh notice={screen.notice} />
      <p className="muted">A permission applies as soon as it is switched.</p>
      {groups.map(([title, inGroup]) => (
        <fieldset key={title} className="switches">
          <legend>{title}</legend>
          {community.permissionNames
            .filter((p) => inGroup(BigInt(p.value)))
            .map((p) => {
              const { name, about } = permissionWords(p);
              return (
                <label key={p.value} className="toggle">
                  <input
                    type="checkbox"
                    aria-label={name}
                    checked={(BigInt(permissions) & BigInt(p.value)) !== 0n}
                    onChange={(e) => toggle(p.value, e.target.checked)}
                  />
                  <span>
                    {name}
                    {about && <small className="muted">{about}</small>}
                  </span>
                </label>
              );
            })}
        </fieldset>
      ))}
      {!role.everyone && (
        <div className="stack apart">
          <Setting name="Delete role" about="Members who have it lose what it allows.">
            <button
              type="button"
              className="danger"
              aria-label="Delete role"
              onClick={async () => {
                const yes = await ask({
                  title: `Delete the ${role.name} role?`,
                  about: "Members who have it lose what it allows.",
                  act: "Delete",
                });
                if (yes) void act(client, { kind: "deleteRole", role: role.id });
              }}
            >
              Delete
            </button>
          </Setting>
        </div>
      )}
    </div>
  );
}

function Bans({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  return (
    <div className="stack">
      <Told fresh notice={screen.notice} />
      {community.bans.length === 0 ? (
        <p className="muted">Nobody is banned.</p>
      ) : (
        <ul className="plain">
          {community.bans.map((b) => (
            <li key={b.id} className="row spread">
              <span>
                <strong>{b.name ?? "Someone"}</strong> <code className="muted" title={b.id}>{b.id.slice(0, 8)}</code>
                {b.reason && <span className="muted"> — {b.reason}</span>}
              </span>
              <button onClick={() => void act(client, { kind: "unban", member: b.id })} aria-label={`Unban ${b.name ?? b.id.slice(0, 8)}`}>
                Unban
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

// -- Bots and webhooks --------------------------------------------------------

function textChannels(community: Community): Channel[] {
  return byPosition(community.channels.filter((c) => c.kind === "text"));
}

/// Channels to grant a bot, as checkboxes.
function ChannelPicks({
  community,
  picked,
  onChange,
  label,
}: {
  community: Community;
  picked: number[];
  onChange: (next: number[]) => void;
  label: string;
}) {
  return (
    <fieldset className="permissions">
      <legend>{label}</legend>
      {textChannels(community).map((c) => (
        <label key={c.id}>
          <input
            type="checkbox"
            checked={picked.includes(c.id)}
            onChange={(e) => onChange(e.target.checked ? [...picked, c.id] : picked.filter((x) => x !== c.id))}
          />
          <span>#{c.name}</span>
        </label>
      ))}
    </fieldset>
  );
}

function grantsOf(channels: number[]) {
  return channels.map((channel) => ({ channel, permissions: BOT_GRANT }));
}

function Bots({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const bots = community.members.filter((m) => m.bot);
  const [code, setCode] = useState("");
  const [card, setCard] = useState<BotCard | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [channels, setChannels] = useState<number[]>([]);
  const [editing, setEditing] = useState<string | null>(null);
  const [editChannels, setEditChannels] = useState<number[]>([]);
  const name = (id: number) => community.channels.find((c) => c.id === id)?.name ?? "deleted channel";
  return (
    <div className="stack">
      <p className="muted">
        A bot is a member with keys of its own, run by whoever set it up with <code>comvoip-bot</code>. It reads and
        sends only in the channels picked here, and members see it marked as a bot.
      </p>
      <Told fresh notice={screen.notice} />
      {bots.length > 0 && (
        <ul className="plain" aria-label="Bots">
          {bots.map((b) => (
            <li key={b.id} className="stack">
              <div className="row spread">
                <span>
                  <strong>{b.nickname || b.name}</strong> <span className="badge">Bot</span>{" "}
                  <span className="muted">
                    {b.bot!.reads.length ? b.bot!.reads.map((c) => `#${name(c)}`).join(", ") : "no channels"}
                    {b.bot!.commands.length > 0 && ` · ${b.bot!.commands.map((c) => `/${c.name}`).join(" ")}`}
                  </span>
                </span>
                <span className="row">
                  <button
                    onClick={() => {
                      setEditing(b.id);
                      setEditChannels(b.bot!.reads);
                    }}
                  >
                    Channels
                  </button>
                  <button
                    onClick={async () => {
                      const yes = await ask({ title: `Remove the bot ${b.name}?`, about: "It stops reading at once.", act: "Remove" });
                      if (yes) void act(client, { kind: "removeBot", member: b.id });
                    }}
                  >
                    Remove
                  </button>
                </span>
              </div>
              {editing === b.id && (
                <form
                  className="stack"
                  onSubmit={(e) => {
                    e.preventDefault();
                    void act(client, { kind: "editBot", member: b.id, channels: grantsOf(editChannels) });
                    setEditing(null);
                  }}
                >
                  <ChannelPicks community={community} picked={editChannels} onChange={setEditChannels} label={`Channels ${b.name} can read and send in`} />
                  <FormEnd action="Save" onCancel={() => setEditing(null)} />
                </form>
              )}
            </li>
          ))}
        </ul>
      )}
      <Add what="Add bot…" empty={bots.length === 0 && "No bots yet."}>
        {(close) => (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault();
              if (!card) {
                client
                  .request<BotCard>({ op: "botCard", code: code.trim() })
                  .then((c) => {
                    setCard(c);
                    setProblem(null);
                  })
                  .catch((err: Error) => setProblem(err.message));
                return;
              }
              void act(client, { kind: "addBot", card: code.trim(), channels: grantsOf(channels) });
              setCode("");
              setCard(null);
              setChannels([]);
              close();
            }}
          >
            <h4 className="dialog-section">Add bot</h4>
            <label>
              <span>Its card</span>
              <textarea
                value={code}
                onChange={(e) => {
                  setCode(e.target.value);
                  setCard(null);
                }}
                rows={3}
                placeholder="The code `comvoip-bot card` printed"
              />
            </label>
            {problem && (
              <Notice kind="error">{problem}</Notice>
        )}
        {card && (
          <>
            <p>
              <strong>{card.name}</strong> <span className="badge">Bot</span>{" "}
              {card.commands.length > 0 && <span className="muted">{card.commands.map((c) => `/${c.name}`).join(" ")}</span>}
            </p>
            <ChannelPicks community={community} picked={channels} onChange={setChannels} label={`Channels ${card.name} can read and send in`} />
          </>
        )}
        <FormEnd
          action={card ? `Add ${card.name}` : "Read card"}
          disabled={!code.trim() || (card !== null && channels.length === 0)}
          onCancel={close}
        />
      </form>
        )}
      </Add>
    </div>
  );
}

/// 32 random bytes, base64url: the secret in a webhook's URL.
function newToken(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

async function tokenHash(token: string): Promise<string> {
  const bytes = Uint8Array.from(atob(token.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return btoa(String.fromCharCode(...hash)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function Webhooks({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const channels = textChannels(community);
  const [channel, setChannel] = useState<number>(channels[0]?.id ?? 0);
  const [name, setName] = useState("");
  const [relayBot, setRelayBot] = useState("");
  // Only a bot that may send in the channel can encrypt its posts.
  const bots = community.members.filter((m) =>
    m.bot?.grants.some((g) => g.channel === channel && (BigInt(g.permissions) & P.sendMessages) !== 0n),
  );
  const relay = bots.some((b) => b.id === relayBot) ? relayBot : "";
  // URLs made here, shown until the dialog closes: the server keeps only
  // their tokens' hashes, so this is the one time they can be copied.
  const [tokens, setTokens] = useState<{ hash: string; token: string }[]>([]);
  const urlOf = (w: Webhook) => {
    const made = tokens.find((t) => t.hash === w.tokenHash);
    return made ? `${originOf(screen.host)}/v1/hooks/${w.id}/${made.token}` : null;
  };
  const issue = async (action: (token: string) => Action) => {
    const token = newToken();
    const hash = await tokenHash(token);
    setTokens((t) => [...t, { hash, token }]);
    void act(client, action(token));
  };
  const channelName = (id: number) => community.channels.find((c) => c.id === id)?.name ?? "deleted channel";
  return (
    <div className="stack">
      <p className="muted">
        A webhook lets another service post into a channel by sending JSON such as{" "}
        <code>{'{"content": "Deploy finished"}'}</code> to its URL. Posts reach this server unencrypted and wait there, for
        up to a day, until a member's app or the webhook's bot encrypts them into the channel.
      </p>
      <Told fresh notice={screen.notice} />
      {community.webhooks.length > 0 && (
        <ul className="plain" aria-label="Webhooks">
          {community.webhooks.map((w) => {
            const url = urlOf(w);
            const bot = w.relayBot ? community.members.find((m) => m.id === w.relayBot) : undefined;
            return (
              <li key={w.id} className="stack">
                <div className="row spread">
                  <span>
                    <strong>{w.name}</strong> <span className="muted">in #{channelName(w.channel)}</span>
                    {bot && <span className="muted"> · encrypted by {bot.name}</span>}
                  </span>
                  <span className="row">
                    <button
                      onClick={async () => {
                        const yes = await ask({
                          title: `Make a new URL for ${w.name}?`,
                          about: "The old one stops working at once.",
                          act: "Make new URL",
                        });
                        if (yes) void issue((token) => ({ kind: "rotateWebhook", webhook: w.id, token }));
                      }}
                    >
                      New URL
                    </button>
                    <button
                      onClick={async () => {
                        const yes = await ask({ title: `Delete the webhook ${w.name}?`, about: "Its URL stops working at once.", act: "Delete" });
                        if (yes) void act(client, { kind: "deleteWebhook", webhook: w.id });
                      }}
                    >
                      Delete
                    </button>
                  </span>
                </div>
                {url && (
                  <>
                    <CopyLink link={url} label={`URL of ${w.name}`} />
                    <small className="muted">Copy it now: it isn't shown again. Anyone with it can post here.</small>
                  </>
                )}
              </li>
            );
          })}
        </ul>
      )}
      <Add what="New webhook…" empty={community.webhooks.length === 0 && "No webhooks yet."}>
        {(close) => (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault();
              const trimmed = name.trim();
              if (!trimmed || !channel) return;
              void issue((token) => ({
                kind: "createWebhook",
                channel,
                name: trimmed,
                token,
                ...(relay ? { relayBot: relay } : {}),
              }));
              setName("");
              close();
            }}
          >
            <h4 className="dialog-section">New webhook</h4>
            <label>
              <span>Webhook name</span>
              <input value={name} onChange={(e) => setName(e.target.value)} maxLength={32} placeholder="Deploys" />
            </label>
            <label>
              <span>Channel</span>
              <select value={channel} onChange={(e) => setChannel(Number(e.target.value))}>
                {channels.map((c) => (
                  <option key={c.id} value={c.id}>
                    #{c.name}
                  </option>
                ))}
              </select>
            </label>
            {bots.length > 0 && (
              <label>
                <span>Encrypted by</span>
                <select value={relay} onChange={(e) => setRelayBot(e.target.value)}>
                  <option value="">Members' apps</option>
                  {bots.map((b) => (
                    <option key={b.id} value={b.id}>
                      {b.name}
                    </option>
                  ))}
                </select>
              </label>
        )}
        <FormEnd action="Create webhook" disabled={!name.trim() || !channel} onCancel={close} />
      </form>
        )}
      </Add>
    </div>
  );
}

function Audit({ client, community }: { client: Client; community: Community }) {
  const [entries, setEntries] = useState<AuditEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Read again whenever the community changes while the log is open.
  useEffect(() => {
    client
      .request<AuditEntry[]>({ op: "audit" })
      .then(setEntries)
      .catch((e: Error) => setError(e.message));
  }, [client, community]);
  const who = (id: string | undefined, name: string | null | undefined) => {
    if (!id) return "";
    const m = community.members.find((x) => x.id === id);
    return m ? m.nickname || m.name : (name ?? `someone (${id.slice(0, 8)})`);
  };
  if (error) return <Notice kind="error">{error}</Notice>;
  if (!entries) return <p className="muted">Loading…</p>;
  return (
    <ol className="audit plain" aria-label="Audit log">
      {entries.map((e) => (
        <li key={e.sequence}>
          <strong>{who(e.author, e.authorName)}</strong> {e.kind}
          {e.target && <strong> {who(e.target, e.targetName)}</strong>}
          <time className="muted" dateTime={new Date(e.time * 1000).toISOString()} title={full(e.time)}>
            {time(e.time)}
          </time>
        </li>
      ))}
    </ol>
  );
}

// -- Members ------------------------------------------------------------------

const TIMEOUTS: [string, number][] = [
  ["5 minutes", 5 * 60],
  ["1 hour", 3600],
  ["1 day", 86400],
  ["1 week", 7 * 86400],
];

export function MemberCard({
  client,
  screen,
  community,
  member,
  onClose,
  profile,
  first,
  between,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  member: Member;
  onClose: () => void;
  /// Their picture and what their profile says, shown first.
  profile?: ReactNode;
  /// What most open the card for, over the rest.
  first?: ReactNode;
  /// What this account can do about them for itself, whatever its roles.
  between?: ReactNode;
}) {
  const p = community.permissions;
  const me = screen.view?.me;
  const self = member.id === me;
  const [nickname, setNickname] = useState(member.nickname);
  const [reason, setReason] = useState("");
  const [length, setLength] = useState(TIMEOUTS[0][1]);
  const now = Math.floor(Date.now() / 1000);
  const timedOut = member.timeoutUntil > now;
  const assignable = community.roles.filter((r) => !r.everyone);
  const mayNick = self ? can(p, P.changeNickname) : can(p, P.manageNicknames);
  const [held, setHeld] = useLocal(member.roles, screen.failures);
  const [verifying, setVerifying] = useState(false);
  const name = member.nickname || member.name;
  const keyChange = screen.contacts.changed.find((c) => c.identity === member.id);
  const verified = screen.contacts.verified.includes(member.id);

  function setRole(role: number, on: boolean) {
    const roles = on ? [...held, role] : held.filter((r) => r !== role);
    setHeld(roles);
    void act(client, { kind: "setMemberRoles", member: member.id, roles });
  }

  return (
    <Dialog title={name} mark={member.owner && <span className="badge">owner</span>} onClose={onClose} start="dialog">
      <div className="stack">
        {profile}
        <p className="muted">
          {member.address} · {member.online ? "Online" : "Offline"}
          <VerifiedBadge identity={member.id} contacts={screen.contacts} />
        </p>
        {keyChange && <KeyChangeNotice client={client} change={keyChange} />}
        {!self && first}
        {!self && (
          <Setting
            name="Encryption"
            about={verified ? `You made sure it's really ${name} you're writing to.` : `Make sure it's really ${name} you're writing to.`}
            mark={verified && <VerifiedBadge identity={member.id} contacts={screen.contacts} />}
          >
            <button type="button" onClick={() => setVerifying(true)}>
              {verified ? "Check…" : "Verify…"}
            </button>
          </Setting>
        )}
        {!self && between}
        {verifying && (
          <VerifyDialog client={client} identity={member.id} name={name} contacts={screen.contacts} onClose={() => setVerifying(false)} />
        )}
        {timedOut && <Notice kind="warning" still>Timed out until {time(member.timeoutUntil)}</Notice>}
        {member.unverified && (
          <Notice kind="warning" still>
            {community.verification === "approval"
              ? "New member: can read, and can send or speak once approved."
              : `New member: can send or speak from ${time(member.joinedAt + 600)}.`}
          </Notice>
        )}
        {member.unverified && community.verification === "approval" && can(p, P.timeoutMembers) && (
          <FormEnd action="Approve" onAction={() => void act(client, { kind: "approve", member: member.id })} />
        )}
        {mayNick && (
          <form
            className="field-row"
            onSubmit={(e) => {
              e.preventDefault();
              void act(client, { kind: "setNickname", member: member.id, nickname: nickname.trim() });
            }}
          >
            <label>
              <span>Nickname</span>
              <input value={nickname} onChange={(e) => setNickname(e.target.value)} placeholder={member.name} maxLength={32} />
            </label>
            <button type="submit" disabled={nickname.trim() === member.nickname}>
              Save
            </button>
          </form>
        )}
        {can(p, P.manageRoles) && assignable.length > 0 && (
          <fieldset className="switches">
            <legend>Roles</legend>
            {assignable.map((r) => (
              <label key={r.id} className="toggle">
                <input type="checkbox" checked={held.includes(r.id)} onChange={(e) => setRole(r.id, e.target.checked)} />
                <RoleTag role={r} />
              </label>
            ))}
          </fieldset>
        )}
        {!can(p, P.manageRoles) && member.roles.length > 0 && (
          <ul className="role-tags" aria-label="Roles">
            {community.roles
              .filter((r) => member.roles.includes(r.id))
              .map((r) => (
                <li key={r.id}>
                  <RoleTag role={r} />
                </li>
              ))}
          </ul>
        )}
        <Told fresh notice={screen.notice} />
        {!self && !member.owner && (can(p, P.timeoutMembers) || can(p, P.kickMembers) || can(p, P.banMembers)) && (
          <section className="stack" aria-labelledby="moderation-title">
            <h3 id="moderation-title" className="dialog-section">
              Moderation
            </h3>
            {can(p, P.timeoutMembers) &&
              (timedOut ? (
                <Setting name="Time out" about="Until it ends, they can read but not send or speak.">
                  <button onClick={() => void act(client, { kind: "timeout", member: member.id, until: 0 })}>End timeout</button>
                </Setting>
              ) : (
                <div className="field-row">
                  <label>
                    <span>Timeout length</span>
                    <select value={length} onChange={(e) => setLength(Number(e.target.value))}>
                      {TIMEOUTS.map(([text, seconds]) => (
                        <option key={seconds} value={seconds}>
                          {text}
                        </option>
                      ))}
                    </select>
                  </label>
                  <button
                    onClick={async () => {
                      const text = TIMEOUTS.find(([, s]) => s === length)?.[0] ?? "";
                      const yes = await ask({
                        title: `Time ${name} out for ${text}?`,
                        about: "They can read but not send or speak.",
                        act: "Time out",
                      });
                      if (!yes) return;
                      void act(client, { kind: "timeout", member: member.id, until: Math.floor(Date.now() / 1000) + length });
                    }}
                  >
                    Time out
                  </button>
                </div>
              ))}
            {can(p, P.kickMembers) && (
              <Setting name="Remove from the community" about="They can come back with an invite.">
                <button
                  onClick={async () => {
                    const yes = await ask({
                      title: `Remove ${name} from ${community.name}?`,
                      about: "They can come back with an invite.",
                      act: "Remove",
                    });
                    if (!yes) return;
                    await act(client, { kind: "kick", member: member.id });
                    onClose();
                  }}
                >
                  Remove
                </button>
              </Setting>
            )}
            {can(p, P.banMembers) && (
              <form
                className="field-row"
                onSubmit={async (e) => {
                  e.preventDefault();
                  if (!(await ask({ title: `Ban ${name}?`, about: "They can't come back until unbanned.", act: "Ban" }))) return;
                  await act(client, { kind: "ban", member: member.id, reason: reason.trim() || undefined });
                  onClose();
                }}
              >
                <label>
                  <span>Ban reason</span>
                  <input value={reason} onChange={(e) => setReason(e.target.value)} placeholder="Optional" maxLength={512} />
                </label>
                <button type="submit">
                  Ban
                </button>
              </form>
            )}
          </section>
        )}
      </div>
    </Dialog>
  );
}

// -- Invites ------------------------------------------------------------------

const EXPIRY: [string, number][] = [
  ["1 hour", 1],
  ["1 day", 24],
  ["7 days", 7 * 24],
  ["Never", 0],
];
const USES: [string, number][] = [
  ["No limit", 0],
  ["1 use", 1],
  ["5 uses", 5],
  ["10 uses", 10],
  ["25 uses", 25],
  ["100 uses", 100],
];

/// `standing` is the link the community was founded with, which doesn't
/// lapse; anyone may also make a link that lapses or allows a set number
/// of joins.
export function InviteDialog({
  client,
  screen,
  standing,
  onClose,
}: {
  client: Client;
  screen: Screen;
  standing: string | null;
  onClose: () => void;
}) {
  const [hours, setHours] = useState(7 * 24);
  const [uses, setUses] = useState(0);
  // The link, and the failures counted when it was made: a later failure
  // may be the server refusing it, so the link is no longer offered.
  const [made, setMade] = useState<{ link: string; failures: number } | null>(null);
  const shown = made && made.failures === screen.failures ? made.link : null;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function make() {
    setBusy(true);
    setError(null);
    try {
      const link = await client.request<string>({ op: "createInvite", hours, maxUses: uses });
      setMade({ link, failures: screen.failures });
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog title="Invite people" onClose={onClose}>
      <div className="stack">
        {standing && (
          <>
            <p className="muted">Send this link to people you want in the community. It doesn't expire.</p>
            <CopyLink link={standing} label="Community invite link" main={!shown} />
          </>
        )}
        {standing && <h3 className="dialog-section">Make a link that expires</h3>}
        <div className="field-pair">
          <label>
            <span>Expires after</span>
            <select value={hours} onChange={(e) => setHours(Number(e.target.value))}>
              {EXPIRY.map(([text, h]) => (
                <option key={h} value={h}>
                  {text}
                </option>
              ))}
            </select>
          </label>
          <label>
            <span>Can be used</span>
            <select value={uses} onChange={(e) => setUses(Number(e.target.value))}>
              {USES.map(([text, n]) => (
                <option key={n} value={n}>
                  {text}
                </option>
              ))}
            </select>
          </label>
        </div>
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <Told fresh notice={screen.notice} />
        {shown && <CopyLink link={shown} label="Invite link" main />}
        <FormEnd
          action="Create link"
          busy={busy && "Making a link…"}
          quiet={!!(standing || shown)}
          onAction={() => void make()}
          onCancel={standing || shown ? undefined : onClose}
        />
      </div>
    </Dialog>
  );
}

/// `main` marks the link the dialog was opened for, so its button is the
/// dialog's main one.
function CopyLink({ link, label, main = false }: { link: string; label: string; main?: boolean }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="row">
      <input readOnly value={link} aria-label={label} onFocus={(e) => e.target.select()} />
      <button
        className={main ? "primary" : undefined}
        onClick={async () => {
          await navigator.clipboard?.writeText(link).catch(() => undefined);
          setCopied(true);
        }}
      >
        {copied ? "Copied" : "Copy"}
      </button>
    </div>
  );
}
