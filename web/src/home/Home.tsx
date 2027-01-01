// Friends, friend requests and conversations with friends.

import { useEffect, useState } from "react";
import { BlockedBanner } from "../Blocking";
import { CallBar } from "../calls/CallBar";
import { CallSide } from "../calls/CallStage";
import { useOnePane, usePlace } from "../steps";
import { WentOn } from "../WentOn";
import { useBack } from "../ui/back";
import { useTitle } from "../title";
import { unreadCount } from "../appBadge";
import { client } from "../session";
import { ErrorBoundary, Part, Row } from "../ErrorBoundary";
import { Avatar } from "../ui/Avatar";
import { ask } from "../ui/ask";
import { useHeldOrder } from "../ui/heldOrder";
import { Notice, orSay } from "../ui/Notice";
import { PlusIcon, SpeakerIcon, UsersIcon } from "../icons/index";
import { Foot } from "../Status";
import { stateOf, STATE_NAMES } from "../shared/status";
import { MutedMark, placeRow } from "../PlaceMenu";
import { SetupCard } from "../Setup";
import { openedLink } from "../KeyDoubts";
import type { ConversationTab, HomeScreen, Screen } from "../shared/protocol";
import { ConversationServer } from "../conversation/MoveConversation";
import { StartGroup } from "../group/StartGroup";
import { Count, plural } from "../counts";
import { outOf, ConversationPane } from "../conversation/ConversationPane";
import { type Pane, usePaneFocus, BackButton } from "../ui/pane";
import { ConnectionBanner } from "../shell/ConnectionBanner";
import { Friends } from "./Friends";

/// Whose picture stands for a conversation: the friend's it is with, or
/// its own, by its key.
function addressOf(home: HomeScreen, c: ConversationTab): string {
  const friend = c.kind === "direct" ? home.friends.find((f) => f.conversation === c.key) : undefined;
  return friend?.address ?? c.key;
}

/// A conversation whose server has been out of reach for a week, or that
/// another one replaced: what this device kept of it can be read. A gone
/// group can be started again here with the same friends; a replaced
/// conversation or a gone group can be removed from the list.
function GoneBanner({
  conversation,
  kind,
  gone,
  replaced,
  out,
}: {
  conversation: string;
  kind: "direct" | "group";
  gone: boolean;
  replaced: boolean;
  /// A group this account isn't in: taken out of it, or its join is yet to
  /// be taken or was refused.
  out: "removed" | "waiting" | "refused" | null;
}) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const act = (request: Parameters<typeof client.request>[0]) => {
    setBusy(true);
    setError(null);
    client
      .request(request)
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const [label, about] = replaced
    ? [
        "This conversation was replaced",
        "A new conversation took this one's place. You can still read the messages this device received.",
      ]
    : out === "removed"
      ? [
          "You're no longer in this group",
          "You're no longer in this group. You can still read the messages this device received.",
        ]
      : out === "refused"
        ? [
            "You couldn't join this group",
            "You couldn't join this group. It may be full, its owner may have taken you out, or others were changing it at the same moment. Someone in it can add you again.",
          ]
        : out === "waiting"
          ? ["You haven't joined this group yet", "You haven't joined this group yet. It opens here by itself once you have."]
          : [
              "This conversation's server is gone",
              "This conversation's server is gone: it hasn't been reachable for a week. You can still read the messages this device received.",
            ];
  return (
    <div className="banner" role="region" aria-label={label}>
      <p>{about}</p>
      {/* Until its server answers, this account may be in it already, through
          another device. */}
      {(replaced || (kind === "group" && (gone || out !== "waiting"))) && (
        <div className="row">
          <button
            disabled={busy}
            onClick={async () => {
              const yes = await ask({
                title: "Remove this conversation from your list?",
                about: "The messages your devices kept of it are deleted.",
                act: "Remove",
              });
              if (yes) act({ op: "removeConversation", key: conversation });
            }}
          >
            Remove from list
          </button>
          {!replaced && !out && (
            <button disabled={busy} onClick={() => act({ op: "restartGroup", key: conversation })}>
              Start a new group
            </button>
          )}
        </div>
      )}
      {error && (
        <Notice kind="error">{error}</Notice>
      )}
    </div>
  );
}

/// Friends, friend requests and conversations with friends.
export function Home({ home, screen }: { home: HomeScreen; screen: Screen }) {
  const [grouping, setGrouping] = useState(false);
  const [conversations, holds] = useHeldOrder(home.conversations);
  const open = home.conversation;
  useTitle(open?.name ?? "Home", unreadCount(screen));
  const [pane, setPane] = useState<Pane>(open || openedLink.text ? "main" : "list");
  const paneApp = usePaneFocus(pane);
  // A conversation opened from elsewhere (joining a call that rings) shows.
  const openKey = open?.key;
  useEffect(() => {
    if (openKey) setPane("main");
  }, [openKey]);
  usePlace({ conversation: openKey ?? null });
  useBack(useOnePane() && pane === "main", () => setPane("list"));
  const show = (conversation: string) => {
    setPane("main");
    orSay(client.request({ op: "home", conversation }));
  };
  const banners = (
    <>
      {/* Without its messages yet, its page says so itself. */}
      {open?.view?.community && !screen.storageFails && <ConnectionBanner key={open.key} connection={open.connection} />}
      {open && (open.gone || outOf(open)) && (
        <GoneBanner conversation={open.key} kind={open.kind} gone={open.gone} replaced={open.replaced} out={outOf(open)} />
      )}
      {open && !open.gone && <WentOn key={`went on ${open.key}`} where={open.key} view={open.view} />}
      {open?.blocked && <BlockedBanner key={open.key} conversation={open.key} person={{ identity: open.blocked, name: open.name }} />}
      {open?.reading && !open.gone && (
        <div className="banner" role="status">
          {open.reading} can't be reached, so this is the history{" "}
          {open.readFrom ? `${open.readFrom} keeps` : "your home server keeps"}. Nothing can be sent until{" "}
          {open.reading} is back.
        </div>
      )}
      {open && <ConversationServer key={open.key} conversation={open} waits={screen.moveWaits} over />}
    </>
  );
  return (
    <div className="app home-view" data-pane={pane} ref={paneApp}>
      <aside className="sidebar">
        <Part what="the sidebar">
          <header className="community">
            <h2>Home</h2>
          </header>
          <nav aria-label="Conversations">
            <ul>
              <li className="channel-row">
                <button
                  className={open ? "channel" : "channel active"}
                  aria-current={open ? undefined : "page"}
                  onClick={() => show("")}
                >
                  <span className="sigil" aria-hidden="true">
                    <UsersIcon size={20} />
                  </span>
                  <span className="channel-name">Friends</span>
                  {home.requests.length > 0 && (
                    <>
                      <span className="visually-hidden">{`, ${plural(home.requests.length, "request")}`}</span>
                      <Count n={home.requests.length} />
                    </>
                  )}
                </button>
              </li>
            </ul>
            <h3 className="category">
              <span>Conversations</span>
              <span className="row-actions">
                <button
                  className="icon-button small"
                  onClick={() => setGrouping(true)}
                  aria-label="Start a group"
                  title="Start a group"
                >
                  <PlusIcon size={16} />
                </button>
              </span>
            </h3>
            <ul {...holds}>
              {conversations.map((c) => (
                <li key={c.key} className="channel-row">
                  <Row what="a conversation's row" reset={c}>
                    <button
                      className={`channel${open?.key === c.key ? " active" : ""}${c.unread && !c.muted ? " unread" : ""}${c.muted ? " quiet" : ""}`}
                      aria-current={open?.key === c.key ? "page" : undefined}
                      onClick={() => show(c.key)}
                      {...placeRow({ kind: c.kind, where: c.key, name: c.name })}
                    >
                      <Avatar name={c.name} of={addressOf(home, c)} size="small" mark={c.other && stateOf(c.other)} />
                      {/* Named by its content, not an aria-label, so the name
                          is the one shown plus its state, without the avatar's
                          letter. */}
                      <span className="channel-name" aria-hidden="true">
                        {c.name}
                      </span>
                      {c.other?.status?.ownText && c.other.status.emoji && (
                        <span className="row-emoji" aria-hidden="true" title={c.other.status.text || undefined}>
                          {c.other.status.emoji}
                        </span>
                      )}
                      {c.replaced && (
                        <span className="fine" aria-hidden="true">
                          replaced
                        </span>
                      )}
                      <span className="visually-hidden">
                        {`${c.name}${c.other ? `, ${STATE_NAMES[stateOf(c.other)]}` : ""}${c.replaced ? ", replaced" : ""}${c.call && !c.call.mine ? ", call in progress" : ""}${c.unread ? `, ${plural(c.count, "unread message")}` : ""}${c.muted ? ", muted" : ""}`}
                      </span>
                      {c.call && (
                        <span className="in-call" aria-hidden="true" title="Call in progress">
                          <SpeakerIcon size={16} />
                        </span>
                      )}
                      {c.unread && <Count n={c.count} />}
                      {c.muted && <MutedMark />}
                    </button>
                  </Row>
                </li>
              ))}
            </ul>
          </nav>
          <ErrorBoundary what="the setup card" fallback={() => null}>
            <SetupCard screen={screen} />
          </ErrorBoundary>
          <Part what="the call's bar">
            <CallBar />
          </Part>
          <Foot name={home.displayName} address={home.address} />
        </Part>
      </aside>
      <main className="conversation">
        <Part what="the call">
          <CallSide where={open?.key ?? null} />
        </Part>
        <Part what="a conversation" reset={open?.key} beside={<BackButton label="Conversations" onClick={() => setPane("list")} />}>
          {open ? (
            <ConversationPane
              conversation={open}
              call={home.conversations.find((c) => c.key === open.key)?.call ?? null}
              unread={home.conversations.find((c) => c.key === open.key)?.count ?? 0}
              onBack={() => setPane("list")}
              contacts={screen.contacts}
              friends={home.friends}
              banners={banners}
              moveWaits={screen.moveWaits}
            />
          ) : (
            <Friends home={home} banners={banners} onBack={() => setPane("list")} contacts={screen.contacts} />
          )}
        </Part>
      </main>
      {grouping && <StartGroup home={home} onClose={() => setGrouping(false)} />}
    </div>
  );
}
