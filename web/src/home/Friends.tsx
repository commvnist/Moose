// The list of friends and adding one.

import { useState, type FormEvent } from "react";
import { BlockButton } from "../Blocking";
import { client } from "../session";
import { Avatar } from "../ui/Avatar";
import { ask } from "../ui/ask";
import { Notice, orSay } from "../ui/Notice";
import { ShieldCheckIcon, TrashIcon } from "../icons/index";
import { StatusLine, useLine } from "../Status";
import { stateOf, type MemberStatus } from "../shared/status";
import { markOf } from "../shared/names";
import { YourFriendLink, openedLink } from "../friendLinks";
import { VerifiedBadge, VerifyDialog } from "../Verify";
import type { Contacts, HomeScreen } from "../shared/protocol";
import { BackButton } from "../ui/pane";

/// The direct conversation with a friend, and their state, as known there.
const tabOf = (home: HomeScreen, f: HomeScreen["friends"][number]) => home.conversations.find((c) => c.key === f.conversation);
function presenceOf(home: HomeScreen, f: HomeScreen["friends"][number]) {
  const other = tabOf(home, f)?.other;
  return other && stateOf(other);
}

/// A friend's name and the start of their account's id, with their status line where they have
/// one, and what is still waited for; `children` (a verified mark, say)
/// follow the name.
function FriendName({
  friend,
  waiting,
  children,
}: {
  friend: { hex: string; name: string; status?: MemberStatus };
  waiting?: string;
  children?: React.ReactNode;
}) {
  const line = useLine({ id: friend.hex, status: friend.status });
  return (
    <span className="who">
      <strong>
        {friend.name}
        {children}
      </strong>
      <small className="muted">{markOf(friend.hex)}</small>
      <StatusLine line={line} />
      {waiting && <small className="muted">{waiting}</small>}
    </span>
  );
}

export function Friends({
  home,
  banners,
  onBack,
  contacts,
}: {
  home: HomeScreen;
  banners: React.ReactNode;
  onBack: () => void;
  contacts: Contacts;
}) {
  const [verifying, setVerifying] = useState<{ identity: string; name: string } | null>(null);
  const [link, setLink] = useState(openedLink.text ?? "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The request being accepted goes as its friend comes, not once the server
  // has forgotten it too: what stands below would move under a press.
  const [accepting, setAccepting] = useState<string | null>(null);
  const requests = home.requests.filter((r) => r.id !== accepting || !home.friends.some((f) => f.hex === r.hex));

  async function run(action: () => Promise<unknown>) {
    setError(null);
    setBusy(true);
    try {
      await action();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="friends">
      <header className="channel-header">
        <BackButton label="Conversations" onClick={onBack} />
        <h1>Friends</h1>
      </header>
      {banners}
      <div className="friends-body">
        <form
          className="add-friend"
          onSubmit={(e: FormEvent) => {
            e.preventDefault();
            void run(async () => {
              await client.request({ op: "addFriend", link });
              openedLink.text = null;
              setLink("");
            });
          }}
        >
          <label>
            Add a friend by their friend link
            <input
              value={link}
              onChange={(e) => setLink(e.target.value)}
              placeholder={`${location.origin}/friend#…`}
              autoComplete="off"
              spellCheck={false}
            />
          </label>
          <button className="primary" type="submit" disabled={busy || !link.trim()}>
            Send request
          </button>
        </form>
        {(error ?? home.notice) && (
          <Notice kind="error">{error ?? home.notice}</Notice>
        )}
        <YourFriendLink />
        {requests.length > 0 && (
          <section aria-label="Friend requests">
            <h3>Friend requests</h3>
            <ul className="people">
              {requests.map((r) => (
                <li key={r.id} className="asks">
                  <Avatar name={r.name} of={r.hex} />
                  <span className="who">
                    <strong>{r.name}</strong>
                    <small className="muted">{markOf(r.hex)}</small>
                  </span>
                  <span className="row">
                    <BlockButton person={{ identity: r.hex, name: r.name }} />
                    <button
                      disabled={busy}
                      onClick={() => void run(() => client.request({ op: "answerRequest", id: r.id, identity: r.hex, accept: false }))}
                    >
                      Decline
                    </button>
                    <button
                      disabled={busy}
                      onClick={() => {
                        setAccepting(r.id);
                        void run(() => client.request({ op: "answerRequest", id: r.id, identity: r.hex, accept: true })).then(() => setAccepting(null));
                      }}
                    >
                      Accept
                    </button>
                  </span>
                </li>
              ))}
            </ul>
          </section>
        )}
        {home.asked.length > 0 && (
          <section aria-label="Sent requests">
            <h3>Sent requests</h3>
            <ul className="people">
              {home.asked.map((a) => (
                <li key={a.identity}>
                  <Avatar name={a.name} of={a.hex} />
                  <span className="who">
                    <strong>{a.name}</strong>
                    <small className="muted">{markOf(a.hex)}</small>
                    <small className="muted">{a.waiting ? "Waiting to deliver" : "Waiting for them to accept"}</small>
                  </span>
                  <button
                    disabled={busy}
                    aria-label={`Cancel the request to ${a.name}`}
                    onClick={() => void run(() => client.request({ op: "cancelRequest", identity: a.identity }))}
                  >
                    Cancel
                  </button>
                </li>
              ))}
            </ul>
          </section>
        )}
        <section aria-label="Your friends">
          <h3>Your friends</h3>
          {home.friends.length === 0 ? (
            <p className="muted">No friends yet. Ask someone for their friend link, then add them above, or open the card of somebody in your community.</p>
          ) : (
            <ul className="people">
              {home.friends.map((f) => (
                <li key={f.identity}>
                  <Avatar name={f.name} of={f.hex} mark={presenceOf(home, f)} />
                  <FriendName
                    friend={{ ...f, status: tabOf(home, f)?.other?.status }}
                    waiting={f.conversation ? undefined : f.waiting ? "Waiting to deliver" : "Setting up messages…"}
                  >
                    <VerifiedBadge identity={f.hex} contacts={contacts} />
                  </FriendName>
                  {f.conversation && (
                    <button onClick={() => orSay(client.request({ op: "home", conversation: f.conversation! }))}>
                      Message
                    </button>
                  )}
                  <button
                    className="icon-button small"
                    aria-label={`Verify ${f.name}`}
                    title="Verify"
                    onClick={() => setVerifying({ identity: f.hex, name: f.name })}
                  >
                    <ShieldCheckIcon size={16} />
                  </button>
                  <BlockButton person={{ identity: f.hex, name: f.name }} />
                  <button
                    className="icon-button small"
                    aria-label={`Remove ${f.name} from friends`}
                    title="Remove friend"
                    onClick={async () => {
                      const yes = await ask({
                        title: `Remove ${f.name} from your friends?`,
                        about: "They aren't told, and your messages stay. You can add them again.",
                        act: "Remove",
                      });
                      if (yes) void run(() => client.request({ op: "removeFriend", identity: f.identity }));
                    }}
                  >
                    <TrashIcon size={16} />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>
        {verifying && (
          <VerifyDialog
            client={client}
            identity={verifying.identity}
            name={verifying.name}
            contacts={contacts}
            onClose={() => setVerifying(null)}
          />
        )}
      </div>
    </div>
  );
}
