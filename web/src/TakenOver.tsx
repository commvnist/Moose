// What a server's failure undid, where the person decides what becomes of it:
// ways in that somebody had closed and that stand open again at the server
// that took over, and messages a moderator had deleted that are there again.

import { useState } from "react";
import { CopyLink } from "./Invites";
import { act } from "./Manage";
import type { Action, LeftOpen, Screen, StillThere } from "./protocol";
import { client } from "./session";
import { Notice, orSay } from "./ui/Notice";
import { useWebhookLinks } from "./webhookLinks";

/// The person leaves `id`, of either list, as it is.
export const letBe = (host: string, id: string) => orSay(client.request({ op: "letBe", host, id }));

const CLOSES: Record<LeftOpen["kind"], string> = {
  invite: "Cancel link",
  webhook: "Delete webhook",
  webhookAddress: "Make new URL",
  joining: "Let people in by invite only",
};

/// Over the conversation, one at a time, since they take its room: the new URLs
/// of webhooks that nobody has copied where they were made, until the person is
/// done with each, then the ways in that stand open again, until each is closed
/// or left so. Only those who may close them are given any.
export function CommunityNotices({ screen }: { screen: Screen }) {
  const { links, issue } = useWebhookLinks(client, screen);
  const [closing, setClosing] = useState<string | null>(null);
  const items = screen.view?.leftOpen ?? [];
  const item = items[0];
  const busy = item !== undefined && closing === item.id;
  const close = async () => {
    setClosing(item.id);
    try {
      const { webhook } = item;
      await (item.kind === "webhookAddress" ? issue((token) => ({ kind: "rotateWebhook", webhook: webhook!, token })) : act(client, actionOf(item)));
    } finally {
      setClosing(null);
    }
  };
  const fresh = links.filter((l) => !l.copied);
  const [link] = fresh;
  if (!item && !link) return null;
  const others = fresh.length + items.length - 1;
  const more = others > 0 && <small>{others} more</small>;
  return (
    <section className="left-open" aria-label={link ? "New webhook URL" : "Open again since the server failed"}>
      {link ? (
        <div key={link.webhook.id} className="notice info stack">
          <span>
            The new URL of <strong dir="auto">{link.webhook.name}</strong>. Copy it now: it is gone once this page is closed, locked or loaded again. Anyone with it
            can post here.
          </span>
          <CopyLink link={link.url} label={`URL of ${link.webhook.name}`} />
          <span className="row">
            <button type="button" onClick={link.done}>
              Done
            </button>
            {more}
          </span>
        </div>
      ) : (
        <Notice
          key={item.id}
          kind="warning"
          action={
            <span className="row">
              {/* Kept on, or the focus would go. */}
              <button type="button" aria-disabled={busy} onClick={() => busy || void close()}>
                {CLOSES[item.kind]}
              </button>
              <button type="button" aria-disabled={busy} onClick={() => busy || letBe(screen.host, item.id)}>
                Leave it open
              </button>
              {more}
            </span>
          }
        >
          {item.text}
        </Notice>
      )}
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
