// What a server's failure undid, where the person decides what becomes of it:
// ways in that somebody had closed and that stand open again at the server
// that took over, and messages a moderator had deleted that are there again.

import { useState } from "react";
import { CopyLink } from "./Invites";
import { act, useWebhookLinks, type Community } from "./Manage";
import type { Action, LeftOpen, Screen, StillThere } from "./protocol";
import { client } from "./session";
import { Notice, orSay } from "./ui/Notice";

/// The person leaves `id`, of either list, as it is.
export const letBe = (host: string, id: string) => orSay(client.request({ op: "letBe", host, id }));

const CLOSES: Record<LeftOpen["kind"], string> = {
  invite: "Cancel link",
  webhook: "Delete webhook",
  webhookAddress: "Make new URL",
  joining: "Let people in by invite only",
};

/// Every way in that stands open again, over the conversation, until each is
/// closed or left so. Only those who may close them are given any.
export function LeftOpenNotices({ screen, community }: { screen: Screen; community: Community }) {
  const { issue, urlOf } = useWebhookLinks(client, screen);
  const [closing, setClosing] = useState<ReadonlySet<string>>(new Set());
  // Webhooks given a new URL here, which has to be copied before it is gone.
  const [renewed, setRenewed] = useState<number[]>([]);
  const items = screen.view?.leftOpen ?? [];
  const close = async (item: LeftOpen) => {
    setClosing((now) => new Set(now).add(item.id));
    try {
      if (item.kind === "webhookAddress") {
        const webhook = item.webhook!;
        if (await issue((token) => ({ kind: "rotateWebhook", webhook, token }))) setRenewed((now) => [...now.filter((id) => id !== webhook), webhook]);
      } else await act(client, actionOf(item));
    } finally {
      setClosing((now) => new Set([...now].filter((id) => id !== item.id)));
    }
  };
  const fresh = community.webhooks.flatMap((w) => {
    const url = renewed.includes(w.id) && urlOf(w);
    return url ? [{ w, url }] : [];
  });
  if (items.length === 0 && fresh.length === 0) return null;
  return (
    <section className="left-open" aria-label="Open again since the server failed">
      {items.map((item) => (
        <Notice
          key={item.id}
          kind="warning"
          action={
            <span className="row">
              <button type="button" disabled={closing.has(item.id)} onClick={() => void close(item)}>
                {CLOSES[item.kind]}
              </button>
              <button type="button" disabled={closing.has(item.id)} onClick={() => letBe(screen.host, item.id)}>
                Leave it open
              </button>
            </span>
          }
        >
          {item.text}
        </Notice>
      ))}
      {fresh.map(({ w, url }) => (
        <div key={w.id} className="notice info stack">
          <span>
            The new URL of <strong dir="auto">{w.name}</strong>. Copy it now: it isn't shown again. Anyone with it can post here.
          </span>
          <CopyLink link={url} label={`URL of ${w.name}`} />
          <button type="button" onClick={() => setRenewed((now) => now.filter((id) => id !== w.id))}>
            Done
          </button>
        </div>
      ))}
    </section>
  );
}

function actionOf(item: LeftOpen): Action {
  if (item.kind === "invite") return { kind: "revokeInvite", invite: item.invite! };
  if (item.kind === "joining") return { kind: "closeJoining" };
  return { kind: "deleteWebhook", webhook: item.webhook! };
}

/// The entry of `list` that stands for a message, by its ref where the entry
/// has one: its number may be another message's at the server that took over.
export function stillThereOf(list: StillThere[] | undefined, m: { id: number; channel: number; ref?: string }): StillThere | undefined {
  return list?.find((s) => s.channel === m.channel && (s.ref !== null ? s.ref === m.ref : s.message === String(m.id)));
}
