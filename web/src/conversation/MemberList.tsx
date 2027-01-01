// The people beside a community's conversation.

import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useBlocked } from "../Blocking";
import { checkedAs, doubtOf, isDoubted } from "../shared/names";
import { client, profiles } from "../session";
import { ErrorBoundary } from "../ErrorBoundary";
import { Avatar } from "../ui/Avatar";
import { RoleTag } from "../Manage";
import { type Community } from "../community";
import { ProfileDetails, useProfile } from "../profiles";
import { Foot, ownState, StatusLine, StatusWords, useLine, useOwnStatus, useStateOf } from "../Status";
import { stateOf, STATE_NAMES } from "../shared/status";
import { VerifiedBadge } from "../Verify";
import { Grouped } from "../memberGroups";
import { AT_FIRST, Run, useTogether } from "../ui/LongList";
import { nameInList, NameInList } from "../unnamed";
import type { Channel, Contacts, Member, Screen } from "../shared/protocol";
import { label } from "../memberLabel";

/// Whether styles.css shows the members beside the conversation, and the ref
/// of where. Without room for them, their list isn't made: they may be
/// thousands.
export function useMembersBeside(): [boolean, (aside: HTMLElement) => () => void] {
  const [beside, setBeside] = useState(false);
  const ref = useCallback((aside: HTMLElement) => {
    const look = () => setBeside(aside.clientWidth > 0);
    const watching = new ResizeObserver(look);
    watching.observe(aside);
    look();
    return () => watching.disconnect();
  }, []);
  return [beside, ref];
}

/// Whether `m` is online. This account's own as it chose it, like its mark:
/// the server says who is online only a while after a start.
const isHere = (m: Member, me: string | undefined, own: ReturnType<typeof ownState>) => (m.id === me ? own !== "offline" : m.online);

/// Drawn again only when who is listed, or what is said of them, changed.
export const MemberList = memo(function MemberList({
  community,
  channel,
  contacts,
  me,
  onPick,
}: {
  community: Community;
  channel: Channel | null;
  me: string | undefined;
  contacts: Contacts;
  onPick: (id: string) => void;
}) {
  const own = ownState(useOwnStatus());
  const { members, roles } = community;
  const viewers = channel?.viewers;
  // Another channel with viewers of its own is another list, begun anew.
  const list = viewers ? channel.id : null;
  const grouped = useMemo(() => new Grouped(), [list]);
  const here = useCallback((m: Member) => isHere(m, me, own), [me, own]);
  const groups = useMemo(() => grouped.of({ members, roles, viewers, here }), [grouped, members, roles, viewers, here]);
  const blocked = useBlocked();
  const all = useRef<HTMLDivElement>(null);
  const held = heldIn(all.current);
  // Whoever goes on to another part of the list, as they come online, is
  // another element there: the focus goes with them.
  useLayoutEffect(() => {
    if (!held || (document.activeElement && document.activeElement !== document.body)) return;
    [...(all.current?.querySelectorAll<HTMLElement>("[data-member]") ?? [])].find((e) => e.dataset.member === held)?.focus({ preventScroll: true });
  });
  const together = useTogether(list);
  const row = useCallback(
    (m: Member, near: boolean) => (
      <ErrorBoundary what="a member" reset={m} fallback={() => <p className="fine">{String(nameInList(m))}</p>}>
        <MemberRow member={m} far={!near} here={here(m)} me={me} contacts={contacts} blocked={blocked.has(m.id)} onPick={onPick} />
      </ErrorBoundary>
    ),
    [here, me, contacts, blocked, onPick],
  );
  let before = 0;
  return (
    <div ref={all}>
      {groups.map((g) => (
        <section key={`${list} ${g.key}`} aria-label={`${g.title}, ${g.count}`}>
          <h2>
            {g.role ? <RoleTag role={g.role} /> : g.title} — {g.count}
          </h2>
          {/* Not a ul: only li may stand in one, and no run of them. */}
          <div role="list">
            {g.runs.map(({ key, from, items }) => {
              const first = before < AT_FIRST;
              before += items.length;
              return <Run key={key} name={`${g.key} ${key}`} held={!!held && items.some((m) => whoseRow(m) === held)} {...{ from, of: g.count, items, first, together, row }} height={2.5} />;
            })}
          </div>
        </section>
      ))}
    </div>
  );
});

/// What the row of `m` is known by, for the focus and for a second press
/// (ui/presses.ts): it stays theirs as they change their keys.
const whoseRow = (m: Member) => m.earlier?.[0] ?? m.id;

/// The member in `list` who has the focus, by `whoseRow`.
function heldIn(list: HTMLElement | null): string | undefined {
  const at = document.activeElement;
  return at instanceof HTMLElement && list?.contains(at) ? at.dataset.member : undefined;
}

/// `far`: from the screen, where its name and what else a screen reader says
/// of them are enough.
const MemberRow = memo(function MemberRow({
  member: m,
  far,
  here,
  me,
  contacts,
  blocked,
  onPick,
}: {
  member: Member;
  far: boolean;
  here: boolean;
  me: string | undefined;
  contacts: Contacts;
  blocked: boolean;
  onPick: (id: string) => void;
}) {
  return (
    <button data-member={whoseRow(m)} className={here ? "member" : "member offline"} title={m.address} onClick={() => onPick(m.id)}>
      {far ? (
        inWords(m, contacts.verified.includes(checkedAs(m)), blocked)
      ) : (
        <>
          <MemberName member={m} me={me} />
          <VerifiedBadge identity={checkedAs(m)} contacts={contacts} />
          {blocked && <span className="badge">blocked</span>}
          {m.owner && (
            <span className="badge" title="Owner">
              owner
            </span>
          )}
        </>
      )}
    </button>
  );
});

/// A member as a screen reader says them.
function inWords(m: Member, verified: boolean, blocked: boolean): string {
  const state = stateOf(m);
  const away = (state === "away" || state === "dnd") && STATE_NAMES[state];
  return [nameInList(m), away, m.alike && m.address, verified && "verified", blocked && "blocked", m.owner && "owner"].filter(Boolean).join(", ");
}

/// A member's picture with their state, and their name, with their status
/// line beneath it where they have one.
function MemberName({ member, me }: { member: Member; me: string | undefined }) {
  const state = useStateOf(member, me);
  const line = useLine(member);
  // Said beside the name in this run of the app, and on their card for good.
  const news = member.keysChanged === "unread" && !member.keysTold;
  useEffect(() => {
    if (news) void client.request({ op: "keysShown", member: member.id }).catch(() => undefined);
  }, [news, member.id]);
  return (
    <>
      <Avatar name={member.nickname || member.name} of={member.address} mark={state} />
      <span className="member-text">
        <span className="member-name">
          <NameInList of={member} beneath />
        </span>
        {(state === "away" || state === "dnd") && <span className="visually-hidden">, {STATE_NAMES[state]}</span>}
        {member.alike && <small className="member-status">{member.address}</small>}
        {/* Whose word it would be isn't certain, and the row has two lines. */}
        {!doubtOf(member) && !isDoubted(member) && <StatusLine line={line} />}
      </span>
    </>
  );
}

export function Me({ screen, members }: { screen: Screen; members: Map<string, Member> }) {
  const me = screen.view ? members.get(screen.view.me) : undefined;
  // The address this device goes by: a log can name another, which the
  // person is asked about first.
  return me ? <Foot name={label(me)} address={screen.home?.address ?? me.address} /> : null;
}

/// A member's picture, status line and description, atop their card.
export function MemberProfile({ member, me }: { member: Member; me: string | undefined }) {
  const shown = useProfile(profiles, member.address);
  const line = useLine(member);
  return (
    <div className="profile-head">
      <Avatar name={label(member)} of={member.address} size="large" mark={useStateOf(member, me)} />
      <ProfileDetails shown={shown} line={line && <StatusWords line={line} />} />
    </div>
  );
}
