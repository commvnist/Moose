// A group conversation's details: its people and what can be done with it.

import { useState } from "react";
import { calls } from "../calls/live";
import { GroupNameUnread } from "../NamesAnew";
import { awayLately } from "../OwnerAway";
import { client } from "../session";
import { Avatar } from "../ui/Avatar";
import { ask } from "../ui/ask";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice } from "../ui/Notice";
import { can, type Community } from "../community";
import { Setting } from "../ui/Setting";
import { ConversationTimer } from "../Disappearing";
import { P } from "../shared/permissions";
import { GROUP_SIZE } from "../shared/protocol";
import { NameInList } from "../unnamed";
import type { HomeScreen } from "../shared/protocol";
import { ConversationServer } from "../conversation/MoveConversation";
import { label } from "../memberLabel";
import { plural } from "../counts";

/// Whether nobody in charge was seen lately, in the details of a group or chat.
export function Away({ community }: { community: Community }) {
  const says = awayLately(community);
  return (
    says && (
      <div className="stack apart">
        <Setting name="Not seen lately" about={says} />
      </div>
    )
  );
}

/// A group's name and the people in it: anyone in it may rename it, add
/// friends and leave; its owner may take people out.
export function GroupDetails({
  group,
  community,
  friends,
  waits,
  onClose,
}: {
  group: NonNullable<HomeScreen["conversation"]>;
  community: Community;
  friends: HomeScreen["friends"];
  /// Why moves under way wait, by the server each goes to.
  waits: Record<string, string>;
  onClose: () => void;
}) {
  // What was typed and not yet saved; the field follows the name otherwise.
  const [draft, setDraft] = useState<string | null>(null);
  const name = draft ?? group.name;
  const [adding, setAdding] = useState(false);
  const [added, setAdded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const me = community.members.find((m) => m.id === group.view?.me);
  const fixed = group.gone || group.replaced || group.reading !== null || !group.view?.member;
  const run = (request: Parameters<typeof client.request>[0], then?: () => void) => {
    setBusy(true);
    setError(null);
    setAdded(false);
    client
      .request(request)
      .then(then, (e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const invited = friends.filter((f) => group.invited.includes(f.hex));
  // By members who are their friends: their names come once they join.
  const strangers = group.invited.filter((id) => !friends.some((f) => f.hex === id));
  const others = friends.filter((f) => !community.members.some((m) => m.id === f.hex) && !invited.includes(f));
  const room = GROUP_SIZE - community.members.length - group.invited.length;
  const remove = (
    id: string,
    name: string,
    question = { title: `Remove ${name} from ${group.name}?`, about: "You can add them again later." },
  ) => (
    <button
      type="button"
      disabled={busy}
      aria-label={`Remove ${name}`}
      onClick={async () => {
        if (await ask({ ...question, act: "Remove" })) run({ op: "removeFromGroup", key: group.key, member: id });
      }}
    >
      Remove
    </button>
  );
  if (adding) {
    return (
      <AddToGroup
        group={group}
        friends={others}
        room={room}
        onClose={() => setAdding(false)}
        onAdded={() => {
          setAdding(false);
          setAdded(true);
        }}
      />
    );
  }
  const full = room <= 0;
  return (
    <Dialog title="Group details" onClose={onClose} start="dialog">
      <div className="stack">
        {!fixed && <GroupNameUnread client={client} group={group} community={community} />}
        {can(community.permissions, P.manageServer) && !fixed && (community.nameAnewAt ?? null) === null ? (
          <form
            className="field-row"
            onSubmit={(e) => {
              e.preventDefault();
              run({ op: "renameGroup", key: group.key, name }, () => setDraft(null));
            }}
          >
            <label>
              Group name
              <input value={name} onChange={(e) => setDraft(e.target.value)} maxLength={100} />
            </label>
            <button type="submit" disabled={busy || !name.trim() || name.trim() === group.name}>
              Save
            </button>
          </form>
        ) : (
          <h3>{group.name}</h3>
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <section className="stack" aria-labelledby="group-people">
          <h3 className="dialog-section" id="group-people">{plural(community.members.length, "member")}</h3>
          <ul className="group-people">
            {community.members.map((m) => (
              <li key={m.id}>
                <Avatar name={label(m)} of={m.address} />
                <span>
                  <strong>
                    <NameInList of={m} />
                  </strong>
                  <small className="muted">
                    {m.address}
                    {m.id === me?.id ? " · You" : ""}
                    {m.owner ? " · Owner" : ""}
                  </small>
                </span>
                {me?.owner && m !== me && !fixed && remove(m.id, label(m))}
              </li>
            ))}
            {invited.map((f) => (
              <li key={f.hex} className="invited">
                <Avatar name={f.name} of={f.address} />
                <span>
                  <strong>{f.name}</strong>
                  <small className="muted">Invited · {f.address}</small>
                </span>
                {me?.owner && !fixed && remove(f.hex, f.name)}
              </li>
            ))}
            {me?.owner &&
              !fixed &&
              strangers.map((id, i) => {
                const name = strangers.length > 1 ? `Someone invited (${i + 1})` : "Someone invited";
                return (
                  <li key={id} className="invited">
                    <Avatar name="?" />
                    <span>
                      <strong>{name}</strong>
                      <small className="muted">Not your friend</small>
                    </span>
                    {remove(
                      id,
                      name.toLowerCase(),
                      {
                        title: `Take back this invite to ${group.name}?`,
                        about: "They can't join then. To add them later, be their friend first.",
                      },
                    )}
                  </li>
                );
              })}
          </ul>
          {strangers.length > 0 && (!me?.owner || fixed) && (
            <p className="fine">
              {plural(strangers.length, "person", "people")} who {strangers.length === 1 ? "isn't" : "aren't"} among your friends{" "}
              {strangers.length === 1 ? "is" : "are"} invited too.
            </p>
          )}
          {!fixed && (
            <Setting
              name="Add friends"
              about={
                full
                  ? `A group holds up to ${GROUP_SIZE} people, those invited included.`
                  : others.length === 0
                    ? "All your friends are in this group or invited."
                    : "They can read the messages already here."
              }
            >
              <button type="button" disabled={busy || full || others.length === 0} onClick={() => setAdding(true)}>
                Add…
              </button>
            </Setting>
          )}
          <p className="fine" role="status">
            {added ? "Invited. They join once their app opens." : ""}
          </p>
        </section>
        {!fixed && (
          <div className="stack apart">
            <ConversationTimer client={client} conversation={group} />
          </div>
        )}
        <ConversationServer conversation={group} waits={waits} />
        <Away community={community} />
        {!fixed && (
          <div className="stack apart">
            <Setting name="Leave group" about="It comes off your list, and the messages your devices kept are deleted.">
              <button
                type="button"
                className="danger"
                disabled={busy}
                aria-label="Leave group"
                onClick={async () => {
                  const yes = await ask({
                    title: `Leave ${group.name}?`,
                    about: "The messages your devices kept of it are deleted.",
                    act: "Leave",
                  });
                  if (!yes) return;
                  // A call goes on if leaving is refused.
                  run({ op: "leaveGroup", key: group.key }, () => {
                    if (calls.snapshot().call?.where === group.key) void calls.leave();
                  });
                }}
              >
                Leave
              </button>
            </Setting>
          </div>
        )}
      </div>
    </Dialog>
  );
}

/// Chooses friends to add to `group`, which has room for `room` more.
function AddToGroup({
  group,
  friends,
  room,
  onClose,
  onAdded,
}: {
  group: NonNullable<HomeScreen["conversation"]>;
  friends: HomeScreen["friends"];
  room: number;
  onClose: () => void;
  onAdded: () => void;
}) {
  const [chosen, setChosen] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title={`Add to ${group.name}`} onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          setBusy(true);
          setError(null);
          client
            .request({ op: "addToGroup", key: group.key, identities: chosen })
            .then(onAdded, (e: Error) => {
              setError(e.message);
              setBusy(false);
            });
        }}
      >
        <PickFriends friends={friends} room={room} chosen={chosen} onChange={setChosen} />
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <FormEnd action="Add to group" disabled={busy || chosen.length === 0} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// Tick boxes for the friends to add to a group with room for `room` more.
export function PickFriends({
  friends,
  room,
  chosen,
  onChange,
}: {
  friends: HomeScreen["friends"];
  room: number;
  chosen: string[];
  onChange: (chosen: string[]) => void;
}) {
  return (
    <fieldset className="stack">
      <legend>Friends to add (up to {room})</legend>
      {friends.map((f) => (
        <label key={f.identity}>
          <input
            type="checkbox"
            checked={chosen.includes(f.identity)}
            disabled={!chosen.includes(f.identity) && chosen.length >= room}
            onChange={(e) =>
              onChange(e.target.checked ? [...chosen, f.identity] : chosen.filter((x) => x !== f.identity))
            }
          />
          <span>{f.name}</span>
        </label>
      ))}
    </fieldset>
  );
}
