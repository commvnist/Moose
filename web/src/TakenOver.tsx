// What a server's failure undid, where the person decides what becomes of it:
// ways in that somebody had closed and that stand open again at the server
// that took over, what somebody took away who had lost the right to there, what
// had been given back and doesn't count there, and messages a moderator had
// deleted that are there again.

import { useEffect, useState, type ReactNode } from "react";
import { time } from "./shared/dates";
import { CopyLink } from "./Invites";
import { act } from "./community";
import { PERMISSIONS } from "./shared/permissions";
import type { LeftOpen, Screen, StillThere, Takes } from "./shared/protocol";
import { client } from "./session";
import { ask } from "./ui/ask";
import { orSay } from "./ui/Notice";
import { useSeen } from "./ui/useSeen";
import { useListed, useWebhookLinks } from "./ui/webhookLinks";

/// The person leaves `id`, of either list, as it is.
export const letBe = (host: string, id: string) => orSay(client.request({ op: "letBe", host, id }));

type Issue = ReturnType<typeof useWebhookLinks>["issue"];
/// What each kind is answered with besides leaving it: the button, what is asked
/// first, what is done, and what leaving it is called. What is given back is
/// done at once: it can be taken away again.
interface Answer {
  name: string;
  asks?: Parameters<typeof ask>[0];
  does: (host: string, issue: Issue) => unknown;
  leaves?: string;
}
/// What an answer needs besides its item.
interface With {
  /// Names its webhook.
  the: string;
  me?: string;
  /// Opens the invites; none for whoever may not make one.
  invite?: () => void;
}
const ANSWERS: Record<LeftOpen["kind"], (item: LeftOpen, by: With) => Answer | null> = {
  invite: ({ invite }) => ({
    name: "Cancel link",
    asks: { title: "Cancel this link?", about: "Nobody can join by it from now on. Those who already did stay.", act: "Cancel link", keep: "Keep it" },
    does: () => act(client, { kind: "revokeInvite", invite: invite! }),
  }),
  webhook: ({ webhook }, { the }) => ({
    name: "Delete webhook",
    asks: { title: `Delete ${the}?`, about: "Its URL stops working at once. This can't be undone.", act: "Delete" },
    does: () => act(client, { kind: "deleteWebhook", webhook: webhook! }),
  }),
  webhookAddress: ({ webhook }, { the }) => ({
    name: "Make new URL",
    asks: { title: `Make a new URL for ${the}?`, about: "The old one stops working at once.", act: "Make new URL" },
    does: (_, issue) => issue((token) => ({ kind: "rotateWebhook", webhook: webhook!, token })),
  }),
  joining: () => ({ name: "Let people in by invite only", does: () => act(client, { kind: "closeJoining" }) }),
  taken: ({ id, text, takes }) => {
    const said = takes && inWords(takes);
    if (!said) return null;
    const name = said.act[0].toUpperCase() + said.act.slice(1);
    return {
      name,
      asks: { title: `${name}?`, about: `${text} If you ${said.act}, it counts for everyone at once, as done by you. ${said.after}`, act: name },
      does: (host) => orSay(client.request({ op: "takeAgain", host, id })),
      leaves: said.leaves,
    };
  },
  given: ({ id, gives }, { me, invite }) => {
    const { what, member, roles = [] } = gives ?? {};
    const again = (name: string) => ({ name, does: (host: string) => orSay(client.request({ op: "takeAgain", host, id })) });
    if (!member) return null;
    const who = member.id === me ? "yourself" : member.name;
    if (what === "ban") return again(`Unban ${who}`);
    if (what === "roles" && roles.length > 0) {
      return again(`Give ${roles.length === 1 ? `the role ${roles[0].name}` : `${roles.length} roles`} back to ${who}`);
    }
    // The link lets anybody in who has it, so it isn't named by them.
    return what === "member" && invite ? { name: "Invite people…", does: invite } : null;
  },
};

/// What taking `takes` is called ("remove Cara"), what follows from it, and what
/// leaving it is called where that has a name of its own. Null for something
/// this page doesn't know.
function inWords({ what, member, roles, place, permissions, until }: Takes): { act: string; after: string; leaves?: string } | null {
  const who = member?.name ?? "";
  const back = "It can be given back.";
  const rights = PERMISSIONS.filter((p) => BigInt(permissions) & p.bit).map((p) => `“${p.name}”`);
  const which = rights.length === 1 ? rights[0] : "rights";
  const list = rights.length > 1 ? `The rights are ${inOne(rights)}. They can be given back.` : back;
  switch (what) {
    case "member":
      return { act: `remove ${who}`, after: "They can come back with a new invite, or without one while anybody may join.", leaves: `Keep ${who}` };
    case "ban":
      return { act: `ban ${who}`, after: `No invite lets ${who} in until someone unbans them.`, leaves: `Keep ${who}` };
    case "timeout":
      return { act: `time out ${who}`, after: `It ends by itself, ${time(until)}, and can be ended before.` };
    case "roles":
      return roles.length === 1
        ? { act: `take the role ${roles[0].name} from ${who}`, after: back }
        : { act: `take ${roles.length} roles from ${who}`, after: `The roles are ${inOne(roles.map((r) => r.name))}. They can be given back.` };
    case "role":
      return { act: `delete the role ${roles[0]?.name ?? ""}`, after: "Everyone who has it loses it, and it can't be brought back." };
    case "permissions":
      return { act: `take ${which} from the role ${roles[0]?.name ?? ""}`, after: list };
    case "overwrite": {
      const from = member ? who : `the role ${roles[0]?.name ?? ""}`;
      return { act: `take ${which} from ${from} in ${place?.category ? "" : "#"}${place?.name ?? ""}`, after: list };
    }
    default:
      return null;
  }
}

const inOne = (names: string[]) => `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

/// None for a kind this page doesn't know: that can only be left as it is.
const answerTo = (item: LeftOpen, by: With): Answer | null => (Object.hasOwn(ANSWERS, item.kind) ? ANSWERS[item.kind](item, by) : null);
const WAYS_IN: string[] = ["invite", "webhook", "webhookAddress", "joining"] satisfies LeftOpen["kind"][];

/// A notice takes the place of the one before it, with its buttons where that
/// one's were. They work once it has stood long enough to be seen, and go on
/// working when another channel is opened.
const STANDS_MS = 1_000;
/// The notice shown last, and since when it has stood that long.
let shown: { id: string; seen: number | null } = { id: "", seen: null };

/// Over the conversation, one at a time, since they take its room: the new URLs
/// of webhooks that nobody has copied where they were made, until the person is
/// done with each, then what the failure undid, until each is done again or left
/// so. Only those who may do it are given any. `onInvite` opens the invites.
export function CommunityNotices({ screen, onInvite }: { screen: Screen; onInvite?: () => void }) {
  const { links, issue } = useWebhookLinks(client, screen);
  const items = screen.view?.leftOpen ?? [];
  const item = items[0];
  const listed = useListed();
  const fresh = listed ? [] : links.filter((l) => !l.copied);
  const [link] = fresh;
  if (!item && !link) return null;
  const others = fresh.length + items.length - 1;
  const more = others > 0 && (
    <small>
      {others} more<span> like this</span>
    </small>
  );
  const webhook = item && screen.view?.community?.webhooks.find((w) => w.id === item.webhook)?.name;
  const answer = item && answerTo(item, { the: webhook ? `the webhook ${webhook}` : "the webhook", me: screen.view?.me, invite: onInvite });
  const way = item && WAYS_IN.includes(item.kind);
  const take = async ({ asks, does }: Answer) => {
    if (asks && !(await ask(asks))) return;
    await does(screen.host, issue);
  };
  return (
    <section className="left-open" aria-label={link ? "New webhook URL" : way ? "Open again" : "Undone"}>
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
            ...(answer ? [[answer.name, () => take(answer)] as [string, () => unknown]] : []),
            [way ? "Leave it open" : (answer?.leaves ?? "Leave as it is"), () => letBe(screen.host, item.id)],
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
  const seen = useSeen(id, STANDS_MS, shown.id === id ? shown.seen : null);
  const [busy, setBusy] = useState(false);
  useEffect(() => void (shown = { id, seen }), [id, seen]);
  const off = seen === null || busy;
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
          <button key={name} type="button" aria-disabled={off} data-seen={seen} onClick={() => void press(does)}>
            {name}
          </button>
        ))}
        {more}
      </span>
    </div>
  );
}

/// The entry of `list` that stands for a message, by its ref where the entry
/// has one: its number may be another message's at the server that took over.
export function stillThereOf(list: StillThere[] | undefined, m: { id: number; channel: number; ref?: string }): StillThere | undefined {
  return list?.find((s) => s.channel === m.channel && (s.ref !== null ? s.ref === m.ref : s.message === String(m.id)));
}
