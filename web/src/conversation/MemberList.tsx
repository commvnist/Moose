// The people beside a community's conversation.

import {
  memo,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useBlocked } from "../Blocking";
import { shownName } from "../shared/names";
import { profiles } from "../session";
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
  const { members, roles, deputy } = community;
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
      <ErrorBoundary what="a member" reset={m} fallback={() => <p className="fine">{String(shownName(m))}</p>}>
        <MemberRow member={m} far={!near} here={here(m)} me={me} contacts={contacts} blocked={blocked.has(m.id)} deputy={m.id === deputy} onPick={onPick} />
      </ErrorBoundary>
    ),
    [here, me, contacts, blocked, deputy, onPick],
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
              return <Run key={key} name={`${g.key} ${key}`} held={!!held && items.some((m) => m.id === held)} {...{ from, of: g.count, items, first, together, row }} height={2.5} />;
            })}
          </div>
        </section>
      ))}
    </div>
  );
});

/// The member in `list` who has the focus.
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
  deputy,
  onPick,
}: {
  member: Member;
  far: boolean;
  here: boolean;
  me: string | undefined;
  contacts: Contacts;
  blocked: boolean;
  deputy: boolean;
  onPick: (id: string) => void;
}) {
  return (
    <button data-member={m.id} className={here ? "member" : "member offline"} title={m.address} onClick={() => onPick(m.id)}>
      {far ? (
        inWords(m, contacts.verified.includes(m.id), blocked, deputy)
      ) : (
        <>
          <MemberName member={m} me={me} />
          <VerifiedBadge identity={m.id} contacts={contacts} />
          {blocked && <span className="badge">blocked</span>}
          {m.owner && (
            <span className="badge" title="Owner">
              owner
            </span>
          )}
          {deputy && (
            <span className="badge" title="The owner's deputy">
              deputy
            </span>
          )}
        </>
      )}
    </button>
  );
});

/// A member as a screen reader says them.
function inWords(m: Member, verified: boolean, blocked: boolean, deputy: boolean): string {
  const state = stateOf(m);
  const away = (state === "away" || state === "dnd") && STATE_NAMES[state];
  return [shownName(m), away, m.alike && m.address, verified && "verified", blocked && "blocked", m.owner && "owner", deputy && "deputy"].filter(Boolean).join(", ");
}

/// A member's picture with their state, and their name, with their status
/// line beneath it where they have one.
function MemberName({ member, me }: { member: Member; me: string | undefined }) {
  const state = useStateOf(member, me);
  const line = useLine(member);
  return (
    <>
      <Avatar name={shownName(member)} of={member.address} mark={state} />
      <span className="member-text">
        <span className="member-name">{shownName(member)}</span>
        {(state === "away" || state === "dnd") && <span className="visually-hidden">, {STATE_NAMES[state]}</span>}
        {member.alike && <small className="member-status">{member.address}</small>}
        <StatusLine line={line} />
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
