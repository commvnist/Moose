// A conversation outside communities, as the pane beside the list.

import { useCallback, useMemo, useState } from "react";
import { goToMessage, useWantedChannel } from "../Keyboard";
import { client } from "../session";
import { Centered } from "../ui/Card";
import { DialogPart } from "../ui/Dialog";
import { Told } from "../ui/Notice";
import { TimerDialog } from "../Disappearing";
import { SearchDialog } from "../SearchDialog";
import { conversationChannel } from "../shared/protocol";
import type { Contacts, ConversationCall, HomeScreen } from "../shared/protocol";
import { ConversationServer } from "./MoveConversation";
import { Away, GroupDetails } from "../group/GroupDetails";
import { former } from "../memberLabel";
import { Conversation, type Focus } from "./Conversation";
import { useIncomingSound, useViewing } from "./arrivals";
import { BackButton } from "../ui/pane";

/// Why this account isn't in group `c`, or null: it is, or `c` is no group.
export function outOf(c: NonNullable<HomeScreen["conversation"]>): "removed" | "waiting" | "refused" | null {
  return c.kind === "group" && c.view?.removed ? "removed" : c.joining;
}

export function ConversationPane({
  conversation,
  call,
  unread,
  onBack,
  contacts,
  friends,
  banners,
  moveWaits,
}: {
  conversation: NonNullable<HomeScreen["conversation"]>;
  banners: React.ReactNode;
  /// Why moves under way wait, by the server each goes to.
  moveWaits: Record<string, string>;
  call: ConversationCall | null;
  unread: number;
  onBack: () => void;
  contacts: Contacts;
  friends: HomeScreen["friends"];
}) {
  const community = conversation.view?.community ?? null;
  const channel = conversationChannel(conversation.view);
  // With those no longer in it, whose messages keep their names.
  const members = useMemo(
    () =>
      new Map([
        ...Object.entries(conversation.people).map(([id, p]) => [id, former(id, p)] as const),
        ...(community?.members ?? []).map((m) => [m.id, m] as const),
      ]),
    [community, conversation.people],
  );
  useIncomingSound(conversation.key, conversation.messages, conversation.view, channel?.id ?? null);
  const [searching, setSearching] = useState(false);
  const onSearch = useCallback(() => setSearching(true), []);
  const [details, setDetails] = useState(false);
  const [focus, setFocus] = useState<Focus | null>(null);
  useViewing(conversation.key, channel?.id ?? null);
  useWantedChannel(conversation.key, (channel, id) => id !== undefined && setFocus({ channel, id }));
  if (!community || !channel) {
    return (
      <>
        {banners}
        <Centered>
          <BackButton label="Conversations" onClick={onBack} />
          {conversation.joining !== "refused" && (
            <p className="muted">
              {conversation.connection === "online" ? "Setting up the conversation…" : "Connecting…"}
            </p>
          )}
          <Told notice={conversation.notice} />
        </Centered>
      </>
    );
  }
  // Deleting others' messages is a community moderator's tool.
  const plain = { ...channel, canManageMessages: false };
  const other =
    conversation.kind === "direct" ? community.members.find((m) => m.id !== conversation.view?.me) : undefined;
  const out = outOf(conversation);
  return (
    <>
    <Conversation
      key={conversation.key}
      channel={plain}
      readOnly={
        conversation.replaced
          ? "replaced"
          : out
            ? out
            : conversation.gone
              ? "gone"
              : conversation.blocked
                ? "blocked"
              : conversation.reading
                ? "reading"
                : null
      }
      screen={conversation}
      where={conversation.key}
      members={members}
      me={conversation.view?.me}
      conversation={conversation.key}
      title={conversation.name}
      calls={conversation.kind}
      call={call}
      onBack={onBack}
      backLabel="Conversations"
      banners={banners}
      onSearch={onSearch}
      onDetails={conversation.kind === "group" ? () => setDetails(true) : undefined}
      onTimer={conversation.kind === "direct" ? () => setDetails(true) : undefined}
      focus={focus}
      unread={unread}
      peer={
        other
          ? { identity: other.id, name: conversation.name, contacts, keyChange: conversation.keyChange, member: other, known: conversation.connection === "online" }
          : null
      }
    />
    <DialogPart
      reset={`${conversation.key}:${searching}:${details}`}
      onClose={() => {
        setSearching(false);
        setDetails(false);
      }}
    >
      {searching && (
        <SearchDialog
          scope={conversation.name}
          conversation={conversation.key}
          onPick={(hit) => {
            setSearching(false);
            goToMessage(client, null, hit);
          }}
          onClose={() => setSearching(false)}
        />
      )}
      {details && conversation.kind === "direct" && (
        <TimerDialog key={conversation.key} client={client} conversation={conversation} onClose={() => setDetails(false)}>
          <ConversationServer conversation={conversation} waits={moveWaits} />
          <Away community={community} />
        </TimerDialog>
      )}
      {details && conversation.kind === "group" && (
        <GroupDetails
          key={conversation.key}
          group={conversation}
          community={community}
          friends={friends}
          waits={moveWaits}
          onClose={() => setDetails(false)}
        />
      )}
    </DialogPart>
    </>
  );
}
