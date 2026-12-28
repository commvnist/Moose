// Managing a community: channels and categories, roles, members and
// bans. Who sees a channel is in Access.tsx, invites are in
// Invites.tsx, the audit log in Audit.tsx. Every change goes to the
// worker as an action; the worker signs it and the community applies it
// only if the member's permissions allow it, so these screens offer what
// the member can do but enforce nothing themselves.

import { useCallback, useEffect, useId, useMemo, useState, useSyncExternalStore, type FormEvent, type ReactNode } from "react";
import { time } from "./dates";
import { Client } from "./client";
import { Access } from "./Access";
import { Audit } from "./Audit";
import { noTimerHere, TimerChoice } from "./Disappearing";
import { CopyLink, Invites } from "./Invites";
import { RolePlace } from "./RolePlace";
import { RemoveDialog, TimeoutDialog } from "./Moderate";
import { checkedAs, doubtOf, isDoubted, isUnread } from "./names";
import { KeyChangeNotice, VerifiedBadge, VerifyDialog } from "./Verify";
import { Choice } from "./VoiceSettings";
import { P, PERMISSIONS } from "./permissions";
import { SLOWMODES } from "./slowmode";
import { Add } from "./ui/Add";
import { ask } from "./ui/ask";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { MoveTo, useMove } from "./ui/MoveTo";
import { useNamed } from "./memberGroups";
import { LongList } from "./ui/LongList";
import { SectionEnd, SettingsSurface, type Section } from "./ui/SettingsSurface";
import { Notice, say, Told, wordsOf } from "./ui/Notice";
import { useLists, useWebhookLinks } from "./webhookLinks";
import { awayLately } from "./OwnerAway";
import { useStateOf } from "./Status";
import { STATE_NAMES } from "./status";
import type {
  Action,
  AutomodRule,
  BotCard,
  Category,
  Channel,
  CommunityCopies,
  CopyState,
  Member,
  Role,
  Screen,
  Verification,
  View,
} from "./protocol";
import { nameInList, nameOf, nameOfBan } from "./unnamed";

export type Community = NonNullable<View["community"]>;

/// What a bot is granted in each channel picked for it: to read, answer
/// and read back.
const BOT_GRANT = Number(P.viewChannel | P.sendMessages | P.readMessageHistory);

/// Whether a permission set holds a permission; administrators hold all.
export function can(permissions: number, bit: bigint): boolean {
  const p = BigInt(permissions);
  return (p & P.administrator) !== 0n || (p & bit) !== 0n;
}

/// The member who has, or once had, the key `id`.
export function memberWith(community: Community, id: string | null): Member | undefined {
  return id === null ? undefined : community.members.find((m) => m.id === id || m.earlier?.includes(id));
}

/// How many acts came to no answer: `useLocal` then drops what it shows.
let unanswered = 0;
const waiting = new Set<() => void>();
const onUnanswered = (listener: () => void) => {
  waiting.add(listener);
  return () => void waiting.delete(listener);
};

/// The change asked for last, with what becomes of it.
let newest: { change: string; taken: Promise<boolean>; answered: boolean } | null = null;

/// Whether it was taken: if not, the screen's notice says why, or, where it
/// never came as far, `say`. Never throws. A button pressed again while its
/// change is on its way asks for nothing more: the server would refuse the
/// second one, and the person read that it failed.
export function act(client: Client, action: Action & { anew?: true }): Promise<boolean> {
  const change = JSON.stringify([client.screen()?.host, action]);
  if (newest?.change === change && (!newest.answered || client.screen()?.changing)) return newest.taken;
  const asked = { change, taken: takes(client, action), answered: false };
  newest = asked;
  void asked.taken.then((taken) => {
    asked.answered = true;
    if (!taken && newest === asked) newest = null;
  });
  return asked.taken;
}

async function takes(client: Client, action: Action & { anew?: true }): Promise<boolean> {
  try {
    return await client.request<boolean>({ op: "act", action });
  } catch (error) {
    say(wordsOf(error));
    unanswered++;
    for (const listener of waiting) listener();
    return false;
  }
}

/// A value shown before the change that sets it has come back: starts as
/// `value` and follows it whenever it changes, so that several quick
/// edits each build on the one before instead of on what was last applied.
/// A change refused (`failures` grows) or never answered drops what was
/// shown back to `value`.
export function useLocal<T>(value: T, failures: number): [T, (next: T) => void] {
  const lost = useSyncExternalStore(onUnanswered, () => unanswered);
  const seen = JSON.stringify([value, failures, lost]);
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
export function channelName(name: string, voice: boolean): string {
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
  const [closed, setClosed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /// The private channel is there, and what is left to do by hand.
  const [left, setLeft] = useState<string | null>(null);
  const clean = channelName(name, voice);
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!clean || busy) return;
    if (!closed) {
      if (await act(client, { kind: "createChannel", name: clean, voice, forum: kind === "forum", category: inside ?? undefined })) onClose();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const left = await client.request<string | null>({
        op: "createPrivateChannel",
        channel: { name: clean, voice, forum: kind === "forum", category: inside },
      });
      if (left) setLeft(left);
      else onClose();
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  }
  if (left) {
    return (
      <Dialog title="Create channel" onClose={onClose}>
        <div className="stack">
          <Notice kind="warning">{left}</Notice>
          <FormEnd action="Done" onAction={onClose} />
        </div>
      </Dialog>
    );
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
        {can(community.permissions, P.manageRoles) && (
          <label className="toggle">
            <input type="checkbox" checked={closed} onChange={(e) => setClosed(e.target.checked)} disabled={busy} />
            <span>
              <strong>Private</strong>
              <small className="muted">
                Only you, the owner and administrators see it, until you add others in its settings, under Permissions.
              </small>
            </span>
          </label>
        )}
        {error ? <Notice kind="error">{error}</Notice> : !busy && <Told fresh notice={screen.notice} failures={screen.failures} />}
        <FormEnd action="Create channel" busy={busy && "Creating…"} disabled={!clean} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

export function CreateCategory({ client, screen, onClose }: { client: Client; screen: Screen; onClose: () => void }) {
  const [name, setName] = useState("");
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!name.trim()) return;
    if (await act(client, { kind: "createCategory", name: name.trim() })) onClose();
  }
  return (
    <Dialog title="Create category" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <label>
          <span>Category name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="e.g. Projects" maxLength={100} autoFocus data-autofocus />
        </label>
        <Told fresh notice={screen.notice} failures={screen.failures} />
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
  const unread = isUnread(category.name);
  const name = draft ?? (unread ? "" : category.name);
  const siblings = byPosition(community.categories);
  const at = siblings.findIndex((k) => k.id === category.id);
  const [chosen, setChosen] = useState<number | null>(null);
  const to = chosen ?? at;
  const renamed = draft !== null && name.trim() !== category.name;
  // One that can't be read stays as it is until another is typed.
  const named = !!name.trim() || (unread && !renamed);
  return (
    <Dialog title={`Edit ${category.name}`} onClose={onClose}>
      <form
        className="stack"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!named) return;
          if (renamed && !(await act(client, { kind: "editCategory", category: category.id, name: name.trim() }))) return;
          if (to !== at) {
            for (const [id, position] of placed(siblings, category.id, to)) {
              if (!(await act(client, { kind: "editCategory", category: id, position }))) return;
            }
          }
          onClose();
        }}
      >
        <label>
          <span>Category name</span>
          <input value={name} onChange={(e) => setDraft(e.target.value || (unread ? null : ""))} maxLength={100} placeholder={unread ? category.name : undefined} />
        </label>
        {siblings.length > 1 && (
          <PositionSelect others={siblings.filter((k) => k.id !== category.id)} value={to} onChange={setChosen} />
        )}
        <Told fresh notice={screen.notice} failures={screen.failures} />
        <FormEnd action="Save" disabled={!named || (!renamed && to === at)} onCancel={onClose} />
      </form>
      <div className="stack apart">
        <Setting name="Delete category" about="Its channels stay.">
          <button
            type="button"
            className="danger"
            aria-label="Delete category"
            onClick={async () => {
              if (!(await ask({ title: `Delete the ${category.name} category?`, about: "Its channels stay.", act: "Delete" }))) return;
              if (await act(client, { kind: "deleteCategory", category: category.id })) onClose();
            }}
          >
            Delete
          </button>
        </Setting>
      </div>
    </Dialog>
  );
}

export function ChannelSettings({
  client,
  screen,
  community,
  channel,
  start,
  onClose,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  channel: Channel;
  /// The section to open at.
  start?: "permissions";
  onClose: () => void;
}) {
  const voice = channel.kind === "voice";
  // What was changed here and not yet saved; the rest follows the channel,
  // so saving never puts back what someone else changed meanwhile.
  const [draft, setDraft] = useState<Partial<Pick<Channel, "name" | "topic" | "category" | "slowmode">>>({});
  const { name, topic, category, slowmode } = { ...channel, ...(isUnread(channel.name) ? { name: "" } : {}), ...draft };
  // Its place among the channels of the category chosen: until one is
  // picked, where its position puts it.
  const siblings = byPosition(community.channels.filter((c) => c.category === category || c.id === channel.id));
  const others = siblings.filter((c) => c.id !== channel.id);
  const at = siblings.findIndex((c) => c.id === channel.id);
  const [chosen, setChosen] = useState<number | null>(null);
  const to = chosen ?? at;

  // One that can't be read stays as it is until another is typed.
  const clean = draft.name === undefined ? channel.name : channelName(name, voice);
  const changed =
    clean !== channel.name || topic.trim() !== channel.topic || slowmode !== channel.slowmode || category !== channel.category || to !== at;

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!clean || !changed) return;
    const taken = await act(client, {
      kind: "editChannel",
      channel: channel.id,
      name: clean !== channel.name ? clean : undefined,
      topic: topic.trim() !== channel.topic ? topic.trim() : undefined,
      slowmode: slowmode !== channel.slowmode ? slowmode : undefined,
      // Out of a category is category 0 in the log's terms.
      category: category !== channel.category ? (category ?? 0) : undefined,
      position: to !== at ? to : undefined,
    });
    if (!taken) return;
    if (to !== at) {
      for (const [id, position] of placed(siblings, channel.id, to)) {
        if (id !== channel.id && !(await act(client, { kind: "editChannel", channel: id, position }))) return;
      }
    }
    setDraft({});
    setChosen(null);
  }

  const form = useId();
  const overview = (
    <>
      <form id={form} className="stack" onSubmit={(e) => void save(e)}>
        <label>
          <span>Channel name</span>
          <input value={name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} maxLength={100} placeholder={isUnread(channel.name) ? channel.name : undefined} />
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
        <Told fresh notice={screen.notice} failures={screen.failures} />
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
              if (await act(client, { kind: "deleteChannel", channel: channel.id })) onClose();
            }}
          >
            Delete
          </button>
        </Setting>
      </div>
    </>
  );
  const sections: Section[] = [];
  if (can(community.permissions, P.manageChannels)) sections.push({ id: "overview", name: "Overview", body: overview });
  if (can(community.permissions, P.manageRoles)) sections.push({ id: "permissions", name: "Permissions", body: <Access {...{ client, screen, community, channel }} /> });
  return <SettingsSurface title={`${voice ? "" : "#"}${channel.name}`} sections={sections} start={start} onClose={onClose} />;
}

export function roleName(r: Role | undefined): string {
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
  if (can(p, P.createInvite) || can(p, P.manageServer)) sections.push({ id: "invites", name: "Invites", body: <Invites {...part} /> });
  add(P.manageRoles, "roles", "Roles", <Roles {...part} />);
  add(P.banMembers, "bans", "Bans", <Bans {...part} />);
  add(P.manageServer, "bots", "Bots", <Bots {...part} />);
  add(P.manageChannels, "webhooks", "Webhooks", <Webhooks {...part} />);
  add(P.viewAuditLog, "audit", "Audit log", <Audit {...part} />);
  return <SettingsSurface title="Community settings" sections={sections} onClose={onClose} />;
}

/// Whether `m` can take someone out of the community, so that their word on
/// what its server shows counts while the owner is away.
function moderates(community: Community, m: Member): boolean {
  const all = community.roles.reduce((bits, r) => (r.everyone || m.roles.includes(r.id) ? bits | BigInt(r.permissions) : bits), 0n);
  return [P.administrator, P.kickMembers, P.banMembers, P.manageRoles].some((bit) => (all & bit) !== 0n);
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
  // Until it is saved.
  const [chosen, setChosen] = useState<number | null>(null);
  const timer = chosen ?? community.messageTimer;
  const renames = name.trim() !== community.name;
  const changed = renames || timer !== community.messageTimer;
  const form = useId();
  const manages = can(community.permissions, P.manageServer);
  const offered = community.members.find((m) => m.id === community.offeredTo);
  const members = useNamed(community.members);
  const others = useMemo(() => members.filter((m) => !m.owner && !m.bot && !m.former), [members]);
  const moderators = useMemo(() => others.filter((m) => moderates(community, m)).length, [others, community.roles]);
  const owns = community.members.some((m) => m.owner && m.id === screen.view?.me);
  const away = awayLately(community);
  return (
    <>
      {manages ? (
        <form
          id={form}
          className="stack"
          onSubmit={async (e) => {
            e.preventDefault();
            if (!name.trim()) return;
            if (renames && !(await act(client, { kind: "rename", name: name.trim() }))) return;
            if (timer !== community.messageTimer && (await act(client, { kind: "setMessageTimer", seconds: timer }))) setChosen(null);
          }}
        >
          <label>
            <span>Community name</span>
            <input value={name} onChange={(e) => setDraft(e.target.value)} maxLength={100} />
          </label>
          <TimerChoice community value={timer} now={community.messageTimer} why={noTimerHere(screen)} onChange={setChosen} />
          <Told fresh notice={screen.notice} failures={screen.failures} />
          <SectionEnd
            form={form}
            changed={changed}
            disabled={!name.trim()}
            onUndo={() => {
              setDraft(null);
              setChosen(null);
            }}
          />
        </form>
      ) : (
        <>
          <Setting name="Community name" about={community.name} />
          <Setting name="Members" about={String(community.members.length)} />
          <TimerChoice community value={community.messageTimer} now={community.messageTimer} why={noTimerHere(screen)} onChange={() => {}} />
        </>
      )}
      {manages && screen.copies && <Copies client={client} place={screen.host} name={community.name} copies={screen.copies} waits={screen.moveWaits} />}
      {away && <Setting name="Not seen lately" about={away} />}
      {owns && others.length > 0 && moderators < 3 && (
        <Setting
          name="While you're away"
          about={`After a week without you, whoever writes in a private channel is asked first, until two moderators besides them have been here. Three are enough for everyone, and you have ${["none", "one", "two"][moderators]}. Moderators have a role that can remove or ban members, or manage roles.`}
        />
      )}
      <div className="apart">
        {onLeave ? (
          <Setting name="Leave community" about="The messages your devices kept of it are deleted.">
            <button type="button" className="danger" aria-label={`Leave ${community.name}`} onClick={onLeave}>
              Leave
            </button>
          </Setting>
        ) : (
          <Setting
            name="Leave community"
            about={
              offered
                ? `You can leave once ${nameOf(offered)} has taken it over from you.`
                : "You own it. To leave, first hand it over to someone: choose them in the member list."
            }
          />
        )}
      </div>
    </>
  );
}

function copySays(server: string, state: CopyState | undefined): string {
  if (state === undefined) return `Asking ${server} about its copy…`;
  if (state === "ready") return `${server} has its copy.`;
  if (state === "copying") return `${server} is still copying.`;
  if (state === "unknown") return `${server} doesn't say whether it has its copy.`;
  return `${server} has no copy yet. The first one can take some minutes. A community too large for that server isn't copied.`;
}

/// How the copies at the servers `named` are, asked again until each has its
/// own.
function useCopyStates(client: Client, named: string[]): Record<string, CopyState> {
  const [states, setStates] = useState<Record<string, CopyState>>({});
  const names = named.join(" ");
  useEffect(() => {
    setStates({});
    if (!names) return;
    let timer = 0;
    let over = false;
    const look = async () => {
      const now = await client.request<Record<string, CopyState> | null>({ op: "copyStates" }).catch(() => null);
      if (over) return;
      if (now) setStates(now);
      if (!now || Object.values(now).some((s) => s !== "ready")) timer = window.setTimeout(look, 15_000);
    };
    void look();
    return () => {
      over = true;
      clearTimeout(timer);
    };
  }, [client, names]);
  return states;
}

/// Whether servers in a network with the community's server keep copies of
/// it, so its history and members survive that server: named in its log,
/// once no invite link for anyone would reveal its code to them.
function Copies({
  client,
  place,
  name,
  copies,
  waits,
}: {
  client: Client;
  /// The community's key and name.
  place: string;
  name: string;
  copies: CommunityCopies;
  /// Why moves under way wait, by the server each goes to.
  waits: Record<string, string>;
}) {
  const host = copies.hub;
  const move = useMove(place);
  const [asked, setBusy] = useState(false);
  const busy = asked || (move !== null && move.failed === null);
  const [error, setError] = useState<string | null>(null);
  const moves = `If ${host} can't be reached for 15 minutes, the community moves to one of them. Someone who manages it has to have the app open that long. It stays there for a week or more, and its webhooks and bots stop for good.`;
  const states = useCopyStates(client, copies.named);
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
      {copies.named.length > 0 && (
        <>
          <Setting name="Copies" about={`Asked to keep its history: ${copies.named.join(", ")}. ${moves}`}>
            <button type="button" disabled={busy} onClick={() => run({ op: "setCommunityCopies", on: false })}>
              Stop keeping copies
            </button>
          </Setting>
          <ul className="plain" aria-label="How the copies are">
            {copies.named.map((d) => (
              <li key={d}>
                <small className="muted">{copySays(d, states[d])}</small>
              </li>
            ))}
          </ul>
        </>
      )}
      {copies.network.length === 0 ? (
        copies.named.length === 0 && (
          <Setting name="Copies" about={`Its history depends on ${host} alone: no server in its network keeps copies of communities.`} />
        )
      ) : copies.revealing > 0 ? (
        <Setting
          name="Copies"
          about={`${host} is in a network with ${copies.network.join(", ")}, which can keep copies of its history. First revoke the ${
            copies.revealing === 1 ? "invite link for anyone made before: it" : `${copies.revealing} invite links for anyone made before: they`
          } would show those servers a code that lets anyone join.`}
        >
          <button
            type="button"
            disabled={busy}
            onClick={async () => {
              const one = copies.revealing === 1;
              const yes = await ask({
                title: one ? "Revoke the invite link for anyone?" : `Revoke ${copies.revealing} invite links for anyone?`,
                about: `Nobody can join by ${one ? "it" : "them"} any more. People who joined by ${one ? "it" : "them"} stay.`,
                act: "Revoke",
              });
              if (yes) run({ op: "revokeRevealingInvites" });
            }}
          >
            Revoke {copies.revealing === 1 ? "it" : "them"}
          </button>
        </Setting>
      ) : (
        <Setting
          name={copies.named.length > 0 ? "More copies" : "Copies"}
          about={`${host} is in a network with ${copies.network.join(", ")}, which can keep copies of its history. They see who is in it, its channels and when messages are sent, not what they say.${copies.named.length > 0 ? "" : ` ${moves}`}`}
        >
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
        waits={waits}
        row={(to, button) => (
          <Setting name={`Move to ${to}`} about={`Everyone's app follows it there. ${host} keeps its history, but takes no more messages. Webhooks and bots stop working for good.`}>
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
  ["approval", "Approval", "Newcomers can read every channel that isn't private right away. They can write and speak once a moderator approves them. Everyone here now is approved."],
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
      <Told fresh notice={screen.notice} failures={screen.failures} />
    </section>
  );
}

/// A role's name, kept as typed until the role is there: the server may
/// refuse it, and the notice then says why.
function NewRole({
  client,
  screen,
  community,
  onMade,
  onNaming,
  onClose,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  onMade: (id: number) => void;
  onNaming: (on: boolean) => void;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  useEffect(() => {
    onNaming(true);
    return () => onNaming(false);
  }, []);
  /// The roles and failures there were when it was asked for: the role that
  /// isn't among them is the new one.
  const [asked, setAsked] = useState<{ roles: number[]; failures: number } | null>(null);
  const made = asked && community.roles.find((r) => !asked.roles.includes(r.id))?.id;
  useEffect(() => {
    if (made == null) return;
    onMade(made);
    onClose();
  }, [made]);
  // What was asked as the connection went may not have got there.
  const busy = asked !== null && screen.failures === asked.failures && screen.connection === "online";
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        if (!name.trim()) return;
        setAsked({ roles: community.roles.map((r) => r.id), failures: screen.failures });
        act(client, { kind: "createRole", name: name.trim() }).then(
          (taken) => taken || setAsked(null),
          () => setAsked(null),
        );
      }}
    >
      <label>
        <span>New role name</span>
        <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} disabled={busy} />
      </label>
      <FormEnd action="Create" busy={busy && "Creating…"} disabled={!name.trim()} onCancel={onClose} stops />
      <Told fresh notice={screen.notice} failures={screen.failures} />
    </form>
  );
}

function Roles({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [selected, setSelected] = useState<number | null>(community.roles[0]?.id ?? null);
  /// A role is being named, and what is said of it is said there.
  const [naming, setNaming] = useState(false);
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
          {(close) => <NewRole client={client} screen={screen} community={community} onMade={setSelected} onNaming={setNaming} onClose={close} />}
        </Add>
      </div>
      <div className="role-editor">
        {role ? <RoleEditor key={role.id} client={client} screen={screen} community={community} role={role} quiet={naming} /> : <p className="muted">Pick a role.</p>}
      </div>
    </div>
  );
}

/// A role's colour; grey until one is chosen.
function colorOf(color: number): string {
  // Whatever number a role came with: a colour has 24 bits.
  return color & 0xffffff ? `#${(color & 0xffffff).toString(16).padStart(6, "0")}` : "#99aab5";
}

function RoleEditor({ client, screen, community, role, quiet }: { client: Client; screen: Screen; community: Community; role: Role; quiet: boolean }) {
  const [permissions, setPermissions] = useLocal(role.permissions, screen.failures);
  const [hoist, setHoist] = useLocal(role.hoist, screen.failures);
  const [mentionable, setMentionable] = useLocal(role.mentionable, screen.failures);
  const form = useId();
  const [draft, setDraft] = useState<{ name?: string; color?: string }>({});
  const unread = isUnread(role.name);
  const before = { name: unread ? "" : role.name, color: colorOf(role.color) };
  const { name, color } = { ...before, ...draft };
  function toggle(bit: bigint, on: boolean) {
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
                name: name.trim() && name.trim() !== before.name ? name.trim() : undefined,
                color: parseInt(color.slice(1), 16),
              });
            }}
          >
            <label>
              <span>Role name</span>
              <input value={name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} maxLength={100} placeholder={unread ? role.name : undefined} />
            </label>
            <input type="color" value={color} onChange={(e) => setDraft({ ...draft, color: e.target.value })} aria-label="Role colour" />
            <SectionEnd
              form={form}
              changed={name.trim() !== before.name || color !== before.color}
              disabled={!name.trim() && !unread}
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
      <RolePlace client={client} screen={screen} community={community} role={role} />
      {!quiet && <Told fresh notice={screen.notice} failures={screen.failures} />}
      <p className="muted">A permission applies as soon as it is switched.</p>
      {(["General", "Text", "Voice"] as const).map((group) => (
        <fieldset key={group} className="switches">
          <legend>{group}</legend>
          {PERMISSIONS.filter((p) => p.group === group).map((p) => (
            <label key={p.name} className="toggle">
              <input
                type="checkbox"
                aria-label={p.name}
                checked={(BigInt(permissions) & p.bit) !== 0n}
                onChange={(e) => toggle(p.bit, e.target.checked)}
              />
              <span>
                {p.name}
                <small className="muted line">{p.about}</small>
              </span>
            </label>
          ))}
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

type Ban = Community["bans"][number];
const banInWords = (b: Ban) => `${nameOfBan(b)}${b.name ? ` ${b.id.slice(0, 8)}` : ""}${b.reason ? ` — ${b.reason}` : ""}`;

function Bans({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [cleaning, setCleaning] = useState<{ id: string; name: string } | null>(null);
  const row = useCallback(
    (b: Ban) => (
      <>
        <span>
          <strong>{b.name || "Someone"}</strong> {doubtOf(b) && `(${doubtOf(b)}) `}
          <code className="muted" title={b.id}>{b.id.slice(0, 8)}</code>
          {b.reason && <span className="muted"> — {b.reason}</span>}
        </span>
        <span className="row">
          <button onClick={() => setCleaning({ id: b.id, name: nameOfBan(b) })} aria-label={`Clean up after ${nameOfBan(b)}`}>
            Clean up…
          </button>
          <button onClick={() => void act(client, { kind: "unban", member: b.id })} aria-label={`Unban ${nameOfBan(b)}`}>
            Unban
          </button>
        </span>
      </>
    ),
    [client],
  );
  return (
    <div className="stack">
      <Told fresh notice={screen.notice} failures={screen.failures} />
      {community.bans.length === 0 ? (
        <p className="muted">Nobody is banned.</p>
      ) : (
        <LongList items={community.bans} row={row} words={banInWords} search="Search banned people" height={4} className="row spread" />
      )}
      {cleaning && (
        <RemoveDialog client={client} screen={screen} community={community} member={cleaning} name={cleaning.name} onClose={() => setCleaning(null)} />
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

/// A form that adds to a list stays open until the item it sent, by `key`,
/// is there (`isThere`), so a refusal (`failures` grows) leaves it as it
/// was, with what was typed in it, under the server's reason. `stop` ends
/// the wait, as Cancel does: offline, what was sent goes once back online.
function useSent(failures: number, isThere: (key: string) => boolean) {
  const [sent, setSent] = useState<{ key: string; failures: number; done: () => void } | null>(null);
  const there = sent !== null && isThere(sent.key);
  useEffect(() => {
    if (!sent) return;
    if (there) {
      setSent(null);
      sent.done();
    } else if (failures > sent.failures) setSent(null);
  }, [sent, there, failures]);
  return {
    waiting: sent !== null,
    sent: (key: string, done: () => void) => setSent({ key, failures, done }),
    stop: () => setSent(null),
  };
}

function Bots({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const bots = community.members.filter((m) => m.bot);
  const [code, setCode] = useState("");
  const [card, setCard] = useState<BotCard | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [channels, setChannels] = useState<number[]>([]);
  const [editing, setEditing] = useState<string | null>(null);
  const [editChannels, setEditChannels] = useState<number[]>([]);
  const adding = useSent(screen.failures, (id) => bots.some((b) => b.id === id || b.identity === id));
  const name = (id: number) => community.channels.find((c) => c.id === id)?.name ?? "deleted channel";
  return (
    <div className="stack">
      <p className="muted">
        A bot is a member with keys of its own, run by whoever set it up with <code>moose-bot</code>. It reads and
        sends only in the channels picked here, and members see it marked as a bot.
      </p>
      {screen.moved && <Notice kind="info" still>This community has moved. Its bots stayed behind and don't work any more.</Notice>}
      <Told fresh notice={screen.notice} failures={screen.failures} />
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
      {!screen.moved && (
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
                if (adding.waiting) return;
                setProblem(null);
                adding.sent(card.id, () => {
                  setCode("");
                  setCard(null);
                  setChannels([]);
                  close();
                });
                act(client, { kind: "addBot", card: code.trim(), channels: grantsOf(channels) }).catch((err: Error) => {
                  adding.stop();
                  setProblem(err.message);
                });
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
                  placeholder="The code `moose-bot card` printed"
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
            busy={adding.waiting && "Adding…"}
            stops
            onCancel={() => {
              adding.stop();
              close();
            }}
          />
        </form>
          )}
        </Add>
      )}
    </div>
  );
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
  const { links, issue } = useWebhookLinks(client, screen);
  useLists();
  const creating = useSent(screen.failures, (hash) => community.webhooks.some((w) => w.tokenHash === hash));
  const [problem, setProblem] = useState<string | null>(null);
  const channelName = (id: number) => community.channels.find((c) => c.id === id)?.name ?? "deleted channel";
  return (
    <div className="stack">
      <p className="muted">
        A webhook lets another service post into a channel by sending JSON such as{" "}
        <code>{'{"content": "Deploy finished"}'}</code> to its URL. Posts reach this server unencrypted and wait there, for
        up to a day, until a member's app or the webhook's bot encrypts them into the channel.
      </p>
      {screen.moved && <Notice kind="info" still>This community has moved. Its webhooks stayed behind and don't work any more.</Notice>}
      <Told fresh notice={screen.notice} failures={screen.failures} />
      {community.webhooks.length > 0 && (
        <ul className="plain" aria-label="Webhooks">
          {community.webhooks.map((w) => {
            const its = links.find((l) => l.webhook.id === w.id);
            const bot = w.relayBot ? community.members.find((m) => m.id === w.relayBot) : undefined;
            const maker = community.members.find((m) => m.id === w.maker);
            return (
              <li key={w.id} className="stack">
                <div className="row spread">
                  <span>
                    <strong>{w.name}</strong> <span className="muted">in #{channelName(w.channel)}</span>
                    {bot && <span className="muted"> · encrypted by {bot.name}</span>}
                    {maker && <span className="muted"> · made by {maker.nickname || maker.name}</span>}
                    {community.bans.some((b) => b.id === w.maker) && (
                      <span className="muted"> · stopped: its maker is banned. A new URL starts it again.</span>
                    )}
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
                {its && (
                  <>
                    <CopyLink link={its.url} label={`URL of ${w.name}`} onCopied={its.copy} />
                    <small className="muted">
                      Copy it now: it is gone once this page is closed, locked or loaded again. Anyone with it can post here.
                    </small>
                  </>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {!screen.moved && (
        <Add what="New webhook…" empty={community.webhooks.length === 0 && "No webhooks yet."}>
          {(close) => (
            <form
              className="stack"
              onSubmit={(e) => {
                e.preventDefault();
                const trimmed = name.trim();
                if (!trimmed || !channel || creating.waiting) return;
                setProblem(null);
                issue(
                  (token) => ({
                    kind: "createWebhook",
                    channel,
                    name: trimmed,
                    token,
                    ...(relay ? { relayBot: relay } : {}),
                  }),
                  (hash) =>
                    creating.sent(hash, () => {
                      setName("");
                      close();
                    }),
                ).catch((err: Error) => {
                  creating.stop();
                  setProblem(err.message);
                });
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
          {problem && <Notice kind="error">{problem}</Notice>}
          <FormEnd
            action="Create webhook"
            disabled={!name.trim() || !channel}
            busy={creating.waiting && "Creating…"}
            stops
            onCancel={() => {
              creating.stop();
              setProblem(null);
              close();
            }}
          />
        </form>
          )}
        </Add>
      )}
    </div>
  );
}

// -- Members ------------------------------------------------------------------

/// The owner offers the community to `member`: whom, that only they could
/// give it back, and the recovery key that signs the offer.
function HandOverDialog({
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
  const [recovery, setRecovery] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const me = screen.view?.me;
  const name = nameOf(member);
  const alone = community.channels.filter((c) => c.viewers?.length === 1 && c.viewers[0] === me);
  const names = alone.map((c) => `${c.kind === "text" ? "#" : ""}${c.name}`).join(", ");
  const holds = screen.recoveryState === "plain";
  const plain = !community.members.find((m) => m.id === me)?.roles.length;

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await client.request({ op: "offerCommunity", member: member.id, recovery: holds ? "" : recovery });
      onClose();
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  }

  return (
    <Dialog title={`Hand over ${community.name} to ${name}?`} onClose={onClose} start="dialog">
      <form className="stack" onSubmit={submit}>
        {member.keysChanged === "unconfirmed" && (
          <p className="muted">
            Their name isn't confirmed yet. Whoever takes the offer gets the community, so ask them another way first, such as in person or on a
            call.
          </p>
        )}
        {member.keysChanged && member.keysChanged !== "unconfirmed" && (
          <Notice kind="warning" still>
            It isn't certain who has this member's keys now. Whoever has them gets the community: make sure of it another way first, such as in
            person or on a call.
          </Notice>
        )}
        <p>
          {name} becomes its owner once they accept. Until then you can take the offer back; after that, only {name}{" "}
          can give it back to you.
        </p>
        <p>
          {plain
            ? "You stay a member. You have no roles, so you can then do and see only what every member can: give yourself a role first to keep more."
            : "You stay a member, with the roles you have."}
        </p>
        {names && (
          <p>
            Only you can see {names}. Give {name} access first, or they can't read what was written there.
          </p>
        )}
        {holds ? (
          <p className="muted">This device still has your recovery key, which signs the offer, so you don't need to enter it.</p>
        ) : (
          <label>
            <span>Your recovery key</span>
            <input value={recovery} onChange={(e) => setRecovery(e.target.value)} autoComplete="off" spellCheck={false} disabled={busy} />
            <small className="muted">{screen.recoveryState === "copy" && "“Save…” under Settings › Privacy and security shows it. "}It signs the offer, so that nobody who only got into your account can give the community away.</small>
          </label>
        )}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Hand over" busy={busy && "Handing over…"} disabled={!holds && !recovery.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// Asks whoever the owner offers the community to whether they take it.
export async function takeOver(client: Client, community: Community, owner: Member) {
  const name = nameOf(owner);
  const yes = await ask({
    title: `Take over ${community.name} from ${name}?`,
    about: `You can then do everything here, and ${name} can't any more. To leave, you first hand it over to someone else. If you're away for a week, everyone is asked before they write in private channels, unless two moderators were here.`,
    act: "Take over",
  });
  if (yes) void act(client, { kind: "takeOver", member: owner.id });
}

export function MemberCard({
  client,
  screen,
  community,
  member,
  onRemove,
  onClose,
  profile,
  first,
  between,
}: {
  client: Client;
  screen: Screen;
  community: Community;
  member: Member;
  /// Opens what removes or bans them, in this one's place: it outlasts
  /// their membership.
  onRemove: () => void;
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
  const [open, setOpen] = useState<"timeout" | "handOver" | null>(null);
  const now = Math.floor(Date.now() / 1000);
  const timedOut = member.timeoutUntil > now;
  const owns = community.members.some((m) => m.id === me && m.owner);
  const offered = community.offeredTo === member.id;
  const assignable = community.roles.filter((r) => !r.everyone);
  const mayNick = self ? can(p, P.changeNickname) : can(p, P.manageNicknames);
  const [held, setHeld] = useLocal(member.roles, screen.failures);
  const [verifying, setVerifying] = useState(false);
  const name = nameOf(member);
  // What is compared is the key they have everywhere, not the one made for
  // this community, which stands for them until their profile comes.
  const { identity } = member;
  const known = !member.memberKey || identity !== member.id;
  const keyChange = screen.contacts.changed.find((c) => c.identity === identity);
  const doubted = isDoubted(member);
  const verified = screen.contacts.verified.includes(checkedAs(member));

  function setRole(role: number, on: boolean) {
    const roles = on ? [...held, role] : held.filter((r) => r !== role);
    setHeld(roles);
    void act(client, { kind: "setMemberRoles", member: member.id, roles });
  }

  return (
    <Dialog title={nameInList(member)} mark={member.owner && <span className="badge">owner</span>} onClose={onClose} start="dialog">
      <div className="stack">
        {profile}
        <p className="muted">
          {member.address} · {STATE_NAMES[useStateOf(member, me)]}
          <VerifiedBadge identity={checkedAs(member)} contacts={screen.contacts} />
        </p>
        {keyChange && <KeyChangeNotice client={client} change={keyChange} />}
        {member.keysChanged === "unread" && (
          <Notice kind="warning" still>
            This member's keys changed. They were called {member.name} before, and nothing this device has read since says who has the new keys.
            Don't take it for certain that it's the same person.
          </Notice>
        )}
        {member.keysChanged === "unconfirmed" && (
          <p className="muted">
            Nothing confirms this name yet. That comes by itself once their app has tied it to their key here and this device has read something they
            wrote with it.
          </p>
        )}
        {member.keysChanged === "checking" && <p className="muted">Asking their server whether they changed their keys…</p>}
        {member.keysChanged === "doubted" && (
          <Notice kind="warning" still>
            Somebody else may be using this member's key, or they changed their own: don't rely on what is written here as them.{" "}
            {known ? "Compare the number with them" : "Ask them"}, in person or on a call. It ends when they change their keys or, where that leaves
            their key here as it is, when they leave and join again with a new invite.
          </Notice>
        )}
        {(member.keysChanged === "unconfirmed" || doubted) && screen.blocked.people.length > 0 && !screen.blocked.keys.includes(member.id) && (
          <p className="muted">
            If you think this is somebody you blocked, block them here as well. Blocking somebody finds them here by itself only once it's certain who
            they are.
          </p>
        )}
        {!self && first}
        {!self && (
          <Setting
            name="Encryption"
            about={
              doubted && !known
                ? "You can verify them once it's certain who they are."
                : !known && member.keysChanged === "unconfirmed"
                  ? "You can verify them once their name is confirmed."
                  : !known
                    ? "You can verify them once this device has read something they wrote here and their name is confirmed."
                    : verified
                      ? `You made sure it's really ${member.nickname || member.name} you're writing to.`
                      : `Make sure it's really ${member.nickname || member.name} you're writing to.`
            }
            mark={verified && <VerifiedBadge identity={identity} contacts={screen.contacts} />}
          >
            {known && (
              <button type="button" onClick={() => setVerifying(true)}>
                {verified ? "Check…" : "Verify…"}
              </button>
            )}
          </Setting>
        )}
        {!self && between}
        {verifying && (
          <VerifyDialog client={client} identity={identity} name={member.nickname || member.name} contacts={screen.contacts} onClose={() => setVerifying(false)} />
        )}
        {timedOut && <Notice kind="warning" still>Timed out until {time(member.timeoutUntil)}</Notice>}
        {member.unverified && (
          <Notice kind="warning" still>
            {community.verification === "approval"
              ? "New member: can already read the channels that aren't private, and can write and speak once approved."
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
        <Told fresh notice={screen.notice} failures={screen.failures} />
        {!self && !member.owner && (can(p, P.timeoutMembers) || can(p, P.kickMembers) || can(p, P.banMembers)) && (
          <section className="stack" aria-labelledby="moderation-title">
            <h3 id="moderation-title" className="dialog-section">
              Moderation
            </h3>
            {can(p, P.timeoutMembers) && (
              <Setting name="Time out" about="Until it ends, they can read but not send or speak.">
                {timedOut ? (
                  <button type="button" onClick={() => void act(client, { kind: "timeout", member: member.id, until: 0 })}>
                    End timeout
                  </button>
                ) : (
                  <button type="button" onClick={() => setOpen("timeout")}>
                    Time out…
                  </button>
                )}
              </Setting>
            )}
            {(can(p, P.kickMembers) || can(p, P.banMembers)) && (
              <Setting
                name={can(p, P.kickMembers) ? "Take them out" : "Keep them out"}
                about={`${can(p, P.kickMembers) ? "Remove" : "Ban"}${can(p, P.kickMembers) && can(p, P.banMembers) ? " or ban" : ""} them, and choose what happens to their links and messages.`}
              >
                <button type="button" onClick={onRemove}>
                  {can(p, P.kickMembers) ? "Remove…" : "Ban…"}
                </button>
              </Setting>
            )}
            {open === "timeout" && <TimeoutDialog client={client} member={member} name={name} onClose={() => setOpen(null)} />}
          </section>
        )}
        {owns && me && !self && !member.bot && (offered || !timedOut) && (
          <section className="stack" aria-labelledby="ownership-title">
            <h3 id="ownership-title" className="dialog-section">
              Ownership
            </h3>
            {offered ? (
              <Setting name="Offered to them" about={`${name} becomes the owner once they accept.`}>
                <button type="button" onClick={() => void act(client, { kind: "withdrawOffer" })}>
                  Take back
                </button>
              </Setting>
            ) : (
              <Setting name="Make them the owner" about="In your place, once they accept.">
                <button type="button" onClick={() => setOpen("handOver")}>
                  Hand over…
                </button>
              </Setting>
            )}
            {open === "handOver" && (
              <HandOverDialog client={client} screen={screen} community={community} member={member} onClose={() => setOpen(null)} />
            )}
          </section>
        )}
      </div>
    </Dialog>
  );
}
