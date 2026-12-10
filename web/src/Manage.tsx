// Managing a community: channels, roles, members, channel permissions,
// bans and the audit log. Every change goes to the worker as an action;
// the worker signs it and the community applies it only if the member's
// permissions allow it, so these screens offer what the member can do but
// enforce nothing themselves.

import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Client } from "./client";
import type { Action, Channel, Member, Overwrite, Role, Screen, View } from "./protocol";

type Community = NonNullable<View["community"]>;

// Permission bits; their positions are fixed by the signed log's format.
export const P = {
  administrator: 1n << 0n,
  manageServer: 1n << 1n,
  manageRoles: 1n << 2n,
  manageChannels: 1n << 3n,
  viewAuditLog: 1n << 4n,
  createInvite: 1n << 5n,
  changeNickname: 1n << 6n,
  manageNicknames: 1n << 7n,
  kickMembers: 1n << 8n,
  banMembers: 1n << 9n,
  timeoutMembers: 1n << 10n,
  viewChannel: 1n << 16n,
} as const;

/// The bits overwrites can change, per channel: text (16–22) and voice
/// (32–39).
const CHANNEL_BITS = (0x7fn << 16n) | (0xffn << 32n);

/// Whether a permission set holds a permission; administrators hold all.
export function can(permissions: number, bit: bigint): boolean {
  const p = BigInt(permissions);
  return (p & P.administrator) !== 0n || (p & bit) !== 0n;
}

/// Whether the member may open the community's settings at all.
export function mayManage(permissions: number): boolean {
  return (
    can(permissions, P.manageServer) ||
    can(permissions, P.manageRoles) ||
    can(permissions, P.banMembers) ||
    can(permissions, P.viewAuditLog)
  );
}

export function act(client: Client, action: Action) {
  return client.request({ op: "act", action });
}

/// A value shown before the change that sets it has come back: starts as
/// `value` and follows it whenever it changes, so that several quick
/// edits each build on the one before instead of on what was last applied.
function useLocal<T>(value: T): [T, (next: T) => void] {
  const seen = JSON.stringify(value);
  const [state, setState] = useState({ value, seen });
  if (state.seen !== seen) {
    setState({ value, seen });
    return [value, (next) => setState({ value: next, seen })];
  }
  return [state.value, (next) => setState({ value: next, seen })];
}

// -- Dialog -------------------------------------------------------------------

/// A modal dialog: focus stays inside it and Escape closes it.
export function Dialog({
  title,
  onClose,
  children,
  wide,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
  wide?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
  }, []);
  return (
    <dialog
      ref={ref}
      className={wide ? "dialog wide" : "dialog"}
      aria-label={title}
      onClose={onClose}
      onClick={(e) => {
        if (e.target === ref.current) onClose();
      }}
    >
      <header className="dialog-header">
        <h2>{title}</h2>
        <button className="close" onClick={onClose} aria-label="Close">
          ×
        </button>
      </header>
      {children}
    </dialog>
  );
}

/// What went wrong with the last change, if anything.
function Notice({ screen }: { screen: Screen }) {
  return screen.notice ? (
    <p role="alert" className="error">
      {screen.notice}
    </p>
  ) : null;
}

// -- Channels -----------------------------------------------------------------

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
  const [voice, setVoice] = useState(false);
  const [inside, setInside] = useState<number | null>(category);
  const clean = channelName(name, voice);
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!clean) return;
    await act(client, { kind: "createChannel", name: clean, voice, category: inside ?? undefined });
    onClose();
  }
  return (
    <Dialog title="Create channel" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <fieldset className="choice">
          <legend>Type</legend>
          <label>
            <input type="radio" name="kind" checked={!voice} onChange={() => setVoice(false)} /> Text
          </label>
          <label>
            <input type="radio" name="kind" checked={voice} onChange={() => setVoice(true)} /> Voice
          </label>
        </fieldset>
        <label>
          <span>Channel name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="new-channel" maxLength={100} autoFocus />
        </label>
        {community.categories.length > 0 && (
          <label>
            <span>Category</span>
            <select value={inside ?? ""} onChange={(e) => setInside(e.target.value ? Number(e.target.value) : null)}>
              <option value="">None</option>
              {community.categories.map((k) => (
                <option key={k.id} value={k.id}>
                  {k.name}
                </option>
              ))}
            </select>
          </label>
        )}
        <Notice screen={screen} />
        <button className="primary" type="submit" disabled={!clean}>
          Create channel
        </button>
      </form>
    </Dialog>
  );
}

/// Text channel names are lower case with dashes for spaces, as people
/// type them after #; voice channel names stay as written.
function channelName(name: string, voice: boolean): string {
  const trimmed = name.trim();
  return voice ? trimmed : trimmed.toLowerCase().replace(/\s+/g, "-");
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
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="e.g. Projects" maxLength={100} autoFocus />
        </label>
        <Notice screen={screen} />
        <button className="primary" type="submit" disabled={!name.trim()}>
          Create category
        </button>
      </form>
    </Dialog>
  );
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
  const tabs: ["overview" | "permissions", string][] = [];
  if (can(community.permissions, P.manageChannels)) tabs.push(["overview", "Overview"]);
  if (can(community.permissions, P.manageRoles)) tabs.push(["permissions", "Permissions"]);
  const [tab, setTab] = useState(tabs[0]?.[0] ?? "overview");
  const [name, setName] = useState(channel.name);
  const [topic, setTopic] = useState(channel.topic);
  const everyone = community.roles.find((r) => r.everyone);
  const everyoneOverwrite = channel.overwrites.find((o) => o.role === everyone?.id);
  const [isPrivate, setShownPrivate] = useLocal(
    everyoneOverwrite ? (BigInt(everyoneOverwrite.deny) & P.viewChannel) !== 0n : false,
  );

  async function save(e: FormEvent) {
    e.preventDefault();
    const clean = channelName(name, channel.kind === "voice");
    if (!clean) return;
    await act(client, {
      kind: "editChannel",
      channel: channel.id,
      name: clean !== channel.name ? clean : undefined,
      topic: topic !== channel.topic ? topic.trim() : undefined,
    });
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

  return (
    <Dialog title={`Edit ${channel.kind === "text" ? "#" : ""}${channel.name}`} onClose={onClose} wide>
      <Tabs tabs={tabs} value={tab} onChange={setTab} />
      {tab === "overview" ? (
        <form className="stack" onSubmit={save}>
          <label>
            <span>Channel name</span>
            <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} />
          </label>
          {channel.kind === "text" && (
            <label>
              <span>Topic</span>
              <input value={topic} onChange={(e) => setTopic(e.target.value)} maxLength={1024} placeholder="What's this channel about?" />
            </label>
          )}
          <Notice screen={screen} />
          <div className="row">
            <button className="primary" type="submit">
              Save changes
            </button>
            <button
              type="button"
              className="danger"
              onClick={async () => {
                if (!confirm(`Delete ${channel.name}? Its messages go with it.`)) return;
                await act(client, { kind: "deleteChannel", channel: channel.id });
                onClose();
              }}
            >
              Delete channel
            </button>
          </div>
        </form>
      ) : (
        <div className="stack">
          <label className="toggle">
            <input type="checkbox" checked={isPrivate} onChange={(e) => void setPrivate(e.target.checked)} />
            <span>
              <strong>Private channel</strong>
              <small className="muted">Only the roles and members you allow below can see it.</small>
            </span>
          </label>
          <Notice screen={screen} />
          <Overwrites client={client} community={community} channel={channel} />
        </div>
      )}
    </Dialog>
  );
}

type Setting = "allow" | "inherit" | "deny";

function Overwrites({ client, community, channel }: { client: Client; community: Community; channel: Channel }) {
  const [subjects, setSubjects] = useLocal(channel.overwrites);
  const [adding, setAdding] = useState("");
  const names = channelPermissions(community);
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
      <div className="row">
        <select value={adding} onChange={(e) => setAdding(e.target.value)} aria-label="Role to add">
          <option value="">Add a role…</option>
          {missing.map((r) => (
            <option key={r.id} value={r.id}>
              {roleName(r)}
            </option>
          ))}
        </select>
        <button
          disabled={!adding}
          onClick={() => {
            const role = Number(adding);
            setAdding("");
            setOpen(`r${role}`);
            // An overwrite that changes nothing isn't kept, so the role is
            // listed here until one of its settings is chosen.
            setSubjects([...subjects, { role, allow: 0, deny: 0 }]);
          }}
        >
          Add
        </button>
      </div>
      {subjects.length === 0 && <p className="muted">Everyone has their roles' permissions here.</p>}
      <ul className="subjects">
        {subjects.map((o) => (
          <li key={key(o)}>
            <button className="subject" aria-expanded={open === key(o)} onClick={() => setOpen(open === key(o) ? null : key(o))}>
              {subjectName(o)}
            </button>
            {open === key(o) && (
              <table className="tristate">
                <tbody>
                  {names.map(({ value, name }) => {
                    const bit = BigInt(value);
                    const current: Setting =
                      (BigInt(o.allow) & bit) !== 0n ? "allow" : (BigInt(o.deny) & bit) !== 0n ? "deny" : "inherit";
                    return (
                      <tr key={value}>
                        <th scope="row">{name}</th>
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
    </section>
  );
}

function channelPermissions(community: Community) {
  return community.permissionNames.filter((p) => (BigInt(p.value) & CHANNEL_BITS) !== 0n);
}

function roleName(r: Role | undefined): string {
  if (!r) return "A deleted role";
  return r.everyone ? "@everyone" : r.name;
}

// -- Tabs ---------------------------------------------------------------------

function Tabs<T extends string>({
  tabs,
  value,
  onChange,
}: {
  tabs: [T, string][];
  value: T;
  onChange: (t: T) => void;
}) {
  return (
    <div role="tablist" className="tabs">
      {tabs.map(([id, text]) => (
        <button key={id} role="tab" aria-selected={value === id} className={value === id ? "tab active" : "tab"} onClick={() => onChange(id)}>
          {text}
        </button>
      ))}
    </div>
  );
}

// -- Community settings -------------------------------------------------------

type SettingsTab = "overview" | "roles" | "bans" | "audit";

export function CommunitySettings({
  client,
  screen,
  community,
  onClose,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  onClose: () => void;
}) {
  const p = community.permissions;
  const tabs: [SettingsTab, string][] = [];
  if (can(p, P.manageServer)) tabs.push(["overview", "Overview"]);
  if (can(p, P.manageRoles)) tabs.push(["roles", "Roles"]);
  if (can(p, P.banMembers)) tabs.push(["bans", "Bans"]);
  if (can(p, P.viewAuditLog)) tabs.push(["audit", "Audit log"]);
  const [tab, setTab] = useState<SettingsTab>(tabs[0]?.[0] ?? "overview");
  return (
    <Dialog title="Community settings" onClose={onClose} wide>
      <Tabs tabs={tabs} value={tab} onChange={setTab} />
      {tab === "overview" && <Overview client={client} screen={screen} community={community} />}
      {tab === "roles" && <Roles client={client} screen={screen} community={community} />}
      {tab === "bans" && <Bans client={client} screen={screen} community={community} />}
      {tab === "audit" && <Audit community={community} />}
    </Dialog>
  );
}

function Overview({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [name, setName] = useState(community.name);
  return (
    <div className="stack">
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim() && name.trim() !== community.name) void act(client, { kind: "rename", name: name.trim() });
        }}
      >
        <label>
          <span>Community name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} />
        </label>
        <Notice screen={screen} />
        <button className="primary" type="submit" disabled={!name.trim() || name.trim() === community.name}>
          Save
        </button>
      </form>
      {can(community.permissions, P.manageChannels) && community.categories.length > 0 && (
        <section>
          <h3>Categories</h3>
          <ul className="plain">
            {community.categories.map((k) => (
              <li key={k.id} className="row spread">
                <span>{k.name}</span>
                <button
                  className="danger"
                  onClick={() => {
                    if (confirm(`Delete the ${k.name} category? Its channels stay.`))
                      void act(client, { kind: "deleteCategory", category: k.id });
                  }}
                >
                  Delete
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}

function Roles({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [selected, setSelected] = useState<number | null>(community.roles[0]?.id ?? null);
  const [newName, setNewName] = useState("");
  const role = community.roles.find((r) => r.id === selected) ?? null;
  return (
    <div className="roles">
      <div className="role-list">
        <form
          className="row"
          onSubmit={(e) => {
            e.preventDefault();
            const name = newName.trim();
            if (!name) return;
            setNewName("");
            void act(client, { kind: "createRole", name });
          }}
        >
          <input value={newName} onChange={(e) => setNewName(e.target.value)} placeholder="New role" maxLength={100} aria-label="New role name" />
          <button type="submit" disabled={!newName.trim()}>
            Create
          </button>
        </form>
        <ul className="plain">
          {community.roles.map((r) => (
            <li key={r.id}>
              <button className={r.id === selected ? "role-item active" : "role-item"} aria-current={r.id === selected} onClick={() => setSelected(r.id)}>
                <span className="swatch" ref={(el) => el?.style.setProperty("--swatch", colorOf(r.color))} />
                {roleName(r)}
              </button>
            </li>
          ))}
        </ul>
      </div>
      <div className="role-editor">
        {role ? <RoleEditor key={role.id} client={client} screen={screen} community={community} role={role} /> : <p className="muted">Pick a role.</p>}
      </div>
    </div>
  );
}

function colorOf(color: number): string {
  return color ? `#${color.toString(16).padStart(6, "0")}` : "var(--muted)";
}

function RoleEditor({ client, screen, community, role }: { client: Client; screen: Screen; community: Community; role: Role }) {
  const [permissions, setPermissions] = useLocal(role.permissions);
  const [name, setName] = useState(role.name);
  const [color, setColor] = useState(colorOf(role.color).startsWith("#") ? colorOf(role.color) : "#99aab5");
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
        <form
          className="row"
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
          <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} aria-label="Role name" />
          <input type="color" value={color} onChange={(e) => setColor(e.target.value)} aria-label="Role colour" />
          <button type="submit">Save</button>
          <button
            type="button"
            className="danger"
            onClick={() => {
              if (confirm(`Delete the ${role.name} role?`)) void act(client, { kind: "deleteRole", role: role.id });
            }}
          >
            Delete
          </button>
        </form>
      )}
      {role.everyone && <p className="muted">What every member can do, whatever other roles they have.</p>}
      <Notice screen={screen} />
      {groups.map(([title, inGroup]) => (
        <fieldset key={title} className="permissions">
          <legend>{title}</legend>
          {community.permissionNames
            .filter((p) => inGroup(BigInt(p.value)))
            .map((p) => (
              <label key={p.value} className="toggle">
                <input
                  type="checkbox"
                  checked={(BigInt(permissions) & BigInt(p.value)) !== 0n}
                  onChange={(e) => toggle(p.value, e.target.checked)}
                />
                <span>{p.name}</span>
              </label>
            ))}
        </fieldset>
      ))}
    </div>
  );
}

function Bans({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  return (
    <div className="stack">
      <Notice screen={screen} />
      {community.bans.length === 0 ? (
        <p className="muted">Nobody is banned.</p>
      ) : (
        <ul className="plain">
          {community.bans.map((b) => (
            <li key={b.id} className="row spread">
              <span>
                <code title={b.id}>{b.id.slice(0, 12)}…</code>
                {b.reason && <span className="muted"> — {b.reason}</span>}
              </span>
              <button onClick={() => void act(client, { kind: "unban", member: b.id })}>Unban</button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function Audit({ community }: { community: Community }) {
  const who = (id: string | undefined) => {
    if (!id) return "";
    const m = community.members.find((x) => x.id === id);
    return m ? m.nickname || m.name : `a former member (${id.slice(0, 8)})`;
  };
  return (
    <ol className="audit plain" aria-label="Audit log">
      {community.audit.map((e) => (
        <li key={e.sequence}>
          <strong>{who(e.author)}</strong> {e.kind}
          {e.target && <strong> {who(e.target)}</strong>}
          <time className="muted">{new Date(e.time * 1000).toLocaleString()}</time>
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
}: {
  client: Client;
  screen: Screen;
  community: Community;
  member: Member;
  onClose: () => void;
}) {
  const p = community.permissions;
  const me = screen.view?.me;
  const self = member.id === me;
  const [nickname, setNickname] = useState(member.nickname);
  const [reason, setReason] = useState("");
  const now = Math.floor(Date.now() / 1000);
  const timedOut = member.timeoutUntil > now;
  const assignable = community.roles.filter((r) => !r.everyone);
  const mayNick = self ? can(p, P.changeNickname) : can(p, P.manageNicknames);
  const [held, setHeld] = useLocal(member.roles);

  function setRole(role: number, on: boolean) {
    const roles = on ? [...held, role] : held.filter((r) => r !== role);
    setHeld(roles);
    void act(client, { kind: "setMemberRoles", member: member.id, roles });
  }

  return (
    <Dialog title={member.nickname || member.name} onClose={onClose}>
      <div className="stack">
        <p className="muted">
          {member.address}
          {member.owner && <span className="badge">owner</span>}
        </p>
        {timedOut && <p className="warning">Timed out until {new Date(member.timeoutUntil * 1000).toLocaleString()}</p>}
        {mayNick && (
          <form
            className="row"
            onSubmit={(e) => {
              e.preventDefault();
              void act(client, { kind: "setNickname", member: member.id, nickname: nickname.trim() });
            }}
          >
            <input value={nickname} onChange={(e) => setNickname(e.target.value)} placeholder={member.name} maxLength={64} aria-label="Nickname" />
            <button type="submit" disabled={nickname.trim() === member.nickname}>
              Set nickname
            </button>
          </form>
        )}
        {can(p, P.manageRoles) && assignable.length > 0 && (
          <fieldset className="permissions">
            <legend>Roles</legend>
            {assignable.map((r) => (
              <label key={r.id} className="toggle">
                <input type="checkbox" checked={held.includes(r.id)} onChange={(e) => setRole(r.id, e.target.checked)} />
                <span>{r.name}</span>
              </label>
            ))}
          </fieldset>
        )}
        {!can(p, P.manageRoles) && member.roles.length > 0 && (
          <p>
            {member.roles
              .map((id) => community.roles.find((r) => r.id === id)?.name)
              .filter(Boolean)
              .join(", ")}
          </p>
        )}
        <Notice screen={screen} />
        {!self && !member.owner && (
          <div className="moderation">
            {can(p, P.timeoutMembers) &&
              (timedOut ? (
                <button onClick={() => void act(client, { kind: "timeout", member: member.id, until: 0 })}>End timeout</button>
              ) : (
                <label className="row">
                  <span>Time out for</span>
                  <select
                    value=""
                    aria-label="Time out for"
                    onChange={(e) => {
                      if (e.target.value) void act(client, { kind: "timeout", member: member.id, until: now + Number(e.target.value) });
                    }}
                  >
                    <option value="">Choose…</option>
                    {TIMEOUTS.map(([text, seconds]) => (
                      <option key={seconds} value={seconds}>
                        {text}
                      </option>
                    ))}
                  </select>
                </label>
              ))}
            {can(p, P.kickMembers) && (
              <button
                className="danger"
                onClick={async () => {
                  if (!confirm(`Remove ${member.name} from the community? They can come back with an invite.`)) return;
                  await act(client, { kind: "kick", member: member.id });
                  onClose();
                }}
              >
                Kick
              </button>
            )}
            {can(p, P.banMembers) && (
              <form
                className="row"
                onSubmit={async (e) => {
                  e.preventDefault();
                  if (!confirm(`Ban ${member.name}? They can't come back until unbanned.`)) return;
                  await act(client, { kind: "ban", member: member.id, reason: reason.trim() || undefined });
                  onClose();
                }}
              >
                <input value={reason} onChange={(e) => setReason(e.target.value)} placeholder="Reason (optional)" maxLength={512} aria-label="Ban reason" />
                <button className="danger" type="submit">
                  Ban
                </button>
              </form>
            )}
          </div>
        )}
      </div>
    </Dialog>
  );
}

// -- Invites ------------------------------------------------------------------

/// The link made last, reused for a day so that opening the dialog again
/// doesn't add an invite to the log each time.
let lastInvite: { link: string; at: number } | null = null;
const REUSE_MS = 24 * 3600 * 1000;

/// `standing` is the link the community was founded with, which doesn't
/// lapse; without one a link that lapses in a week is made.
export function InviteDialog({ client, standing, onClose }: { client: Client; standing: string | null; onClose: () => void }) {
  const fresh = standing ?? (lastInvite && Date.now() - lastInvite.at < REUSE_MS ? lastInvite.link : null);
  const [link, setLink] = useState<string | null>(fresh);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (fresh) return;
    client
      .request<string>({ op: "createInvite", hours: 7 * 24, maxUses: 0 })
      .then((made) => {
        lastInvite = { link: made, at: Date.now() };
        setLink(made);
      })
      .catch((e: Error) => setError(e.message));
  }, [client, fresh]);
  return (
    <Dialog title="Invite people" onClose={onClose}>
      <div className="stack">
        <p className="muted">
          Send this link to people you want in the community.{standing ? "" : " It works for 7 days."}
        </p>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        {link ? (
          <div className="row">
            <input readOnly value={link} aria-label="Invite link" onFocus={(e) => e.target.select()} />
            <button
              className="primary"
              onClick={async () => {
                await navigator.clipboard?.writeText(link).catch(() => undefined);
                setCopied(true);
              }}
            >
              {copied ? "Copied" : "Copy"}
            </button>
          </div>
        ) : (
          !error && <p className="muted">Making a link…</p>
        )}
      </div>
    </Dialog>
  );
}
