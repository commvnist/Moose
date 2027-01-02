// Writing to a fellow member privately, or asking to: what of the two their
// card offers, by how things stand between them and this account.

import { type ReactNode, useCallback, useState } from "react";
import { useBlocked } from "./Blocking";
import { Setting } from "./ui/Setting";
import type { HomeScreen, Member } from "./shared/protocol";
import { client } from "./session";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, orSay, wordsOf } from "./ui/Notice";

type Asked = Extract<Parameters<typeof client.request>[0], { op: "addFriend" | "answerRequest" }>;

/// Sends a friend request or accepts one, and asks first where their address is
/// that of someone else known here. Resolves false where the
/// person thought better of it.
export function useBefriend(): { befriend: (request: Asked) => Promise<boolean>; asking: ReactNode } {
  const [asking, setAsking] = useState<{ words: string; answer: (anyway: boolean) => void } | null>(null);
  const befriend = useCallback(async (request: Asked) => {
    try {
      await client.request(request);
      return true;
    } catch (e) {
      const { code, identity } = e as { code?: string; identity?: string };
      if (code !== "OTHER_ACCOUNT") throw e;
      const anyway = await new Promise<boolean>((answer) => setAsking({ words: wordsOf(e), answer }));
      setAsking(null);
      // For the account it was said of, and no other.
      if (anyway) await client.request({ ...request, ...(request.op === "addFriend" && { identity }), anyway: true });
      return anyway;
    }
  }, []);
  return {
    befriend,
    asking: asking && (
      <Dialog title="This may be someone else" onClose={() => asking.answer(false)}>
        <div className="stack">
          <p>{asking.words}</p>
          <FormEnd action="Add anyway" danger onAction={() => asking.answer(true)} onCancel={() => asking.answer(false)} />
        </div>
      </Dialog>
    ),
  };
}

export function FriendSetting({ member, name, home, onClose }: { member: Member; name: string; home: HomeScreen; onClose: () => void }) {
  const blocked = useBlocked();
  // What was asked for, shown at once while the worker does it.
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { befriend, asking } = useBefriend();
  if (member.bot || blocked.has(member.id)) return null;
  const run = (request: Parameters<typeof client.request>[0]) => {
    setBusy(true);
    setError(null);
    (request.op === "addFriend" || request.op === "answerRequest" ? befriend(request) : client.request(request))
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const friend = home.friends.find((f) => f.hex === member.id);
  const theirs = home.requests.find((r) => r.hex === member.id);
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
            onClick={() => run({ op: "addFriend", address: member.address, identity: member.id })}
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
