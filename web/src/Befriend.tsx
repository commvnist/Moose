// Writing to a fellow member privately, or asking to: what of the two their
// card offers, by how things stand between them and this account.

import { useState } from "react";
import { useBlocked } from "./Blocking";
import { useBefriend } from "./KeyDoubts";
import { Setting } from "./ui/Setting";
import type { HomeScreen, Member } from "./shared/protocol";
import { client } from "./session";
import { Notice, orSay } from "./ui/Notice";

export function FriendSetting({ member, name, home, onClose }: { member: Member; name: string; home: HomeScreen; onClose: () => void }) {
  const blocked = useBlocked();
  // What was asked for, shown at once while the worker does it.
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { befriend, asking } = useBefriend();
  // Under a member key, who they are is known once their profile comes.
  const known = !member.memberKey || member.identity !== member.id;
  if (member.bot || !known || blocked.has(member.id)) return null;
  const run = (request: Parameters<typeof client.request>[0]) => {
    setBusy(true);
    setError(null);
    (request.op === "addFriend" || request.op === "answerRequest" ? befriend(request) : client.request(request))
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const friend = home.friends.find((f) => f.hex === member.identity);
  const theirs = home.requests.find((r) => r.hex === member.identity);
  const asked = home.asked.find((a) => a.address === member.address);
  return (
    <>
      {friend ? (
        <Setting name="You're friends" about={friend.conversation ? "What you write to each other, no one else can read." : "Setting up your messages…"}>
          {friend.conversation && (
            <button
              type="button"
              className="primary"
              onClick={() => {
                onClose();
                orSay(client.request({ op: "home", conversation: friend.conversation! }));
              }}
            >
              Message
            </button>
          )}
        </Setting>
      ) : theirs ? (
        <Setting name="Friend request" about={`${name} wants to be your friend.`}>
          <button type="button" className="primary" disabled={busy} onClick={() => run({ op: "answerRequest", id: theirs.id, identity: theirs.hex, accept: true })}>
            Accept
          </button>
        </Setting>
      ) : asked ? (
        <Setting name="Friend request sent" about={`You can write to each other once ${name} accepts.`}>
          <button type="button" disabled={busy} onClick={() => run({ op: "cancelRequest", identity: asked.identity })}>
            Cancel request
          </button>
        </Setting>
      ) : (
        <Setting name="Private messages" about="Friends can write to each other. They have to accept first.">
          <button
            type="button"
            disabled={busy}
            onClick={() => run({ op: "addFriend", address: member.address, identity: member.identity })}
          >
            {busy ? "Sending…" : "Add friend"}
          </button>
        </Setting>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      {asking}
    </>
  );
}
