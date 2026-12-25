// Who waits to be let in, where a community approves its new members.

import { time } from "./dates";
import { act, type Community } from "./Manage";
import { client } from "./session";
import { Dialog } from "./ui/Dialog";
import { Told } from "./ui/Notice";
import type { Member, Screen } from "./protocol";
import { nameInList, NameInList } from "./unnamed";

/// Those a moderator must still approve, who waited longest first.
export function waitingIn(community: Community): Member[] {
  if (community.verification !== "approval") return [];
  return community.members.filter((m) => m.unverified && !m.bot).sort((a, b) => a.joinedAt - b.joinedAt);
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
  const waiting = waitingIn(community);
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
          <ul className="plain">
            {waiting.map((m) => {
              const name = nameInList(m);
              return (
                <li key={m.id} className="row spread">
                  <span>
                    <button type="button" className="link start" aria-label={`Open profile of ${name}`} onClick={() => onMember(m.id)}>
                      <strong dir="auto">
                        <NameInList of={m} />
                      </strong>
                    </button>
                    <small className="muted line">
                      {!m.memberKey && m.address && `${m.address} · `}joined {time(m.joinedAt)}
                    </small>
                  </span>
                  <button aria-label={`Approve ${name}`} onClick={() => void act(client, { kind: "approve", member: m.id })}>
                    Approve
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </Dialog>
  );
}
