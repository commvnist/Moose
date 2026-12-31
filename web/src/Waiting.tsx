// Who waits to be let in, where a community approves its new members.

import { useCallback, useMemo, useRef } from "react";
import { time } from "./shared/dates";
import { act, type Community } from "./community";
import { useNamed } from "./memberGroups";
import { client } from "./session";
import { Dialog } from "./ui/Dialog";
import { LongList } from "./ui/LongList";
import { Told } from "./ui/Notice";
import type { Member, Screen } from "./shared/protocol";
import { nameInList, NameInList } from "./unnamed";

/// Those a moderator must still approve, who waited longest first.
export function waitingIn(verification: Community["verification"], members: Member[]): Member[] {
  if (verification !== "approval") return [];
  return members.filter((m) => m.unverified && !m.bot).sort((a, b) => a.joinedAt - b.joinedAt);
}

const about = (m: Member) => `${!m.memberKey && m.address ? `${m.address} · ` : ""}joined ${time(m.joinedAt)}`;
const inWords = (m: Member) => `${nameInList(m)}, ${about(m)}`;

function Waits({ member: m, onOpen }: { member: Member; onOpen: () => void }) {
  const name = nameInList(m);
  return (
    <>
      <span>
        <button type="button" className="link start" aria-label={`Open profile of ${name}`} onClick={onOpen}>
          <strong dir="auto">
            <NameInList of={m} />
          </strong>
        </button>
        <small className="muted line">{about(m)}</small>
      </span>
      <button aria-label={`Approve ${name}`} onClick={() => void act(client, { kind: "approve", member: m.id })}>
        Approve
      </button>
    </>
  );
}

export function WaitingDialog({
  screen,
  community,
  onMember,
  onClose,
}: {
  screen: Screen;
  community: Community;
  onMember: (id: string) => void;
  onClose: () => void;
}) {
  const members = useNamed(community.members);
  const waiting = useMemo(() => waitingIn(community.verification, members), [community.verification, members]);
  // The rows stay as they are while the app around them changes.
  const open = useRef(onMember);
  open.current = onMember;
  const row = useCallback((m: Member) => <Waits member={m} onOpen={() => open.current(m.id)} />, []);
  return (
    <Dialog title="New members" onClose={onClose}>
      <div className="stack">
        <p className="muted">
          {waiting.length === 0
            ? "Nobody is waiting. New members show here until a moderator approves them."
            : "They can already read every channel that isn't private. They can write and speak once you approve them."}
        </p>
        <Told fresh notice={screen.notice} failures={screen.failures} />
        {waiting.length > 0 && (
          <LongList items={waiting} row={row} words={inWords} search="Search new members" height={5} className="row spread" />
        )}
      </div>
    </Dialog>
  );
}
