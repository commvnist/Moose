// What a server's failure undid, where the person decides what becomes of it:
// ways in that somebody had closed and that stand open again at the server
// that took over, and messages a moderator had deleted that are there again.

import { useEffect, useState, type ReactNode } from "react";
import { CopyLink } from "./Invites";
import { act } from "./Manage";
import type { Action, LeftOpen, Screen, StillThere } from "./protocol";
import { client } from "./session";
import { ask } from "./ui/ask";
import { orSay } from "./ui/Notice";
import { useListed, useWebhookLinks } from "./webhookLinks";

/// The person leaves `id`, of either list, as it is.
export const letBe = (host: string, id: string) => orSay(client.request({ op: "letBe", host, id }));

const CLOSES: Record<LeftOpen["kind"], string> = {
  invite: "Cancel link",
  webhook: "Delete webhook",
  webhookAddress: "Make new URL",
  joining: "Let people in by invite only",
};

/// A notice takes the place of the one before it, with its buttons where that
/// one's were. They work once it has stood long enough to be seen, and go on
/// working when another channel is opened.
const STANDS_MS = 1_000;
/// The notice shown last, and whether it has stood that long.
let shown = { id: "", stood: false };

/// Over the conversation, one at a time, since they take its room: the new URLs
/// of webhooks that nobody has copied where they were made, until the person is
/// done with each, then the ways in that stand open again, until each is closed
/// or left so. Only those who may close them are given any.
export function CommunityNotices({ screen }: { screen: Screen }) {
  const { links, issue } = useWebhookLinks(client, screen);
  const items = screen.view?.leftOpen ?? [];
  const item = items[0];
  const listed = useListed();
  const fresh = listed ? [] : links.filter((l) => !l.copied);
  const [link] = fresh;
  if (!item && !link) return null;
  const others = fresh.length + items.length - 1;
  const more = others > 0 && <small>{others} more</small>;
  const close = async () => {
    const { webhook } = item;
    const name = screen.view?.community?.webhooks.find((w) => w.id === webhook)?.name;
    const the = name ? `the webhook ${name}` : "the webhook";
    if (item.kind === "webhookAddress") {
      if (await ask({ title: `Make a new URL for ${the}?`, about: "The old one stops working at once.", act: "Make new URL" }))
        await issue((token) => ({ kind: "rotateWebhook", webhook: webhook!, token }));
      return;
    }
    if (item.kind === "webhook" && !(await ask({ title: `Delete ${the}?`, about: "Its URL stops working at once. This can't be undone.", act: "Delete" }))) return;
    if (item.kind === "invite" && !(await ask({ title: "Cancel this link?", about: "Nobody can join by it from now on. Those who already did stay.", act: "Cancel link", keep: "Keep it" })))
      return;
    await act(client, actionOf(item));
  };
  return (
    <section className="left-open" aria-label={link ? "New webhook URL" : "Open again since the server failed"}>
      {link ? (
        <Standing
          key={`webhook ${link.webhook.id}`}
          id={`${screen.host} webhook ${link.webhook.id}`}
          kind="info"
          more={more}
          between={<CopyLink link={link.url} label={`URL of ${link.webhook.name}`} />}
          buttons={[["Done", link.done]]}
        >
          The new URL of <strong dir="auto">{link.webhook.name}</strong>. Copy it now: it is gone once this page is closed, locked or loaded again. Anyone with it can
          post here.
        </Standing>
      ) : (
        <Standing
          key={item.id}
          id={`${screen.host} ${item.id}`}
          kind="warning"
          more={more}
          buttons={[
            [CLOSES[item.kind], close],
            ["Leave it open", () => letBe(screen.host, item.id)],
          ]}
        >
          {item.text}
        </Standing>
      )}
    </section>
  );
}

function Standing({
  id,
  kind,
  more,
  between,
  buttons,
  children,
}: {
  id: string;
  kind: "info" | "warning";
  more: ReactNode;
  between?: ReactNode;
  buttons: [name: string, press: () => unknown][];
  children: ReactNode;
}) {
  const [seen, setSeen] = useState(() => shown.id === id && shown.stood);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (shown.id !== id) shown = { id, stood: false };
    if (shown.stood) return;
    const timer = setTimeout(() => {
      shown.stood = true;
      setSeen(true);
    }, STANDS_MS);
    return () => clearTimeout(timer);
  }, []);
  const off = !seen || busy;
  const press = async (does: () => unknown) => {
    if (off) return;
    setBusy(true);
    try {
      await does();
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={`notice ${kind}`} role="status">
      {/* It scrolls where there is little room; the buttons stay in view. */}
      <span className="says">{children}</span>
      {between}
      <span className="row">
        {buttons.map(([name, does]) => (
          // Never `disabled`, or the focus would go.
          <button key={name} type="button" aria-disabled={off} onClick={() => void press(does)}>
            {name}
          </button>
        ))}
        {more}
      </span>
    </div>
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
