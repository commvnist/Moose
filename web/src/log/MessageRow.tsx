// One message, as its row in a conversation, in a thread or among the
// pinned ones. A row is given what it shows as plain values, so React tells
// by itself whether anything of it changed.

import { memo, useLayoutEffect, useMemo, useRef, useState } from "react";
import { BlockButton } from "../Blocking";
import { CallLine } from "../calls/CallStart";
import {
  ClockIcon,
  FlagIcon,
  PencilIcon,
  PinIcon,
  PinOffIcon,
  ReplyIcon,
  SmilePlusIcon,
  ThreadIcon,
} from "../icons/index";
import { bare, before, clock, full, iso, time } from "../shared/dates";
import { onlyEmoji } from "../shared/markdown";
import { mentionsShown, withMentions } from "../mentions";
import { DeleteButton } from "../Deleting";
import { TimerMark } from "../Disappearing";
import { EmojiPicker } from "../EmojiPicker";
import { emojiMap, Markdown, Previews, Reactions, RepliedTo } from "../MessageParts";
import { Queued } from "./Queued";
import type { ChatMessage, CustomEmoji, LinkPreview, PendingMessage } from "../shared/protocol";
import type { Shown } from "../shared/rich";
import { leftBegan, leftEdit, leftTitle } from "../drafts";
import { Avatar } from "../ui/Avatar";
import { CopyButton, useCopy } from "../ui/Copy";
import { EditBox } from "./EditBox";
import { Attached, FileCard } from "./Files";
import type { FileRef } from "./opened";
import { Poll } from "./Poll";

/// What a member may do with a message, as bits.
export const MAY = { react: 1, reply: 2, thread: 4, edit: 8, pin: 16, report: 32, remove: 64, person: 128, own: 256, here: 512, block: 1024 } as const;

/// What "Delete" does to a message: `own` ones for everyone or from this
/// device, as one chooses; others' as a moderator does, else only here.
export type Removal = "everyone" | "here" | "moderate";
export const removalOf = (may: number): Removal | "choose" | null =>
  may & MAY.own ? "choose" : may & MAY.remove ? "moderate" : may & MAY.here ? "here" : null;

/// What a row's controls do. One object for a conversation's whole life.
const NO_VOTES: readonly ChatMessage[] = [];

export interface RowActions {
  /// Answers whether the vote was taken to be sent.
  vote(m: Shown, choices: number[]): Promise<boolean>;
  react(m: Shown, emoji: string, custom: CustomEmoji | undefined, remove: boolean): void;
  reply(m: Shown): void;
  openThread(id: number): void;
  edit(key: string): void;
  /// Closes the row's editor.
  /// `byItself`: the person closed nothing, so the focus stays with the log.
  stopEdit(key: string, byItself?: boolean): void;
  /// What is in the row's editor, null while that is what the message says.
  typed(key: string, text: string | null, message: ChatMessage, began: number, title?: string): void;
  /// Gives up an edit that wasn't taken.
  dropEdit(m: ChatMessage): void;
  saveEdit(m: Shown, text: string, previews: LinkPreview[], title?: string, tags?: number[]): Promise<void>;
  pin(m: ChatMessage): void;
  report(m: Shown, name: string): void;
  remove(m: Shown, name: string, how: Removal): void;
  /// Leaves one there that a moderator had deleted.
  keep(stillThere: string): void;
  person(id: string): void;
  /// Goes to message `id`.
  jump(id: number): void;
  openPicture(at: FileRef): void;
  /// Sends a message that failed again, or forgets it.
  retry(key: string): void;
  discard(key: string): void;
  /// Puts one that waits back in the field, or sends its files as they are.
  takeBack(key: string): void;
  asIs(key: string, files: string[]): void;
  /// Keeps the row's tools while a menu of theirs is open.
  hold(key: string | null): void;
  /// Shows the row's tools and goes to them.
  tools(key: string): void;
  /// More of its text is about to show, or less.
  turn?(key: string, more: boolean): void;
}

export interface RowProps {
  k: string;
  shown: Shown;
  /// The sender's name as shown.
  name: string;
  /// The sender's address, whose profile picture shows.
  address?: string;
  /// Another member's name looks like the sender's: the address shows.
  alike?: boolean;
  /// Marks a message a webhook posted, one a bot sent, or one from someone
  /// no longer here.
  mark?: "webhook" | "bot" | "former";
  /// The member who relayed a webhook's post.
  relayedBy?: string;
  /// The bot a slash command went to, by name.
  commandFor?: string;
  /// Who the message it answers shows under.
  repliedName?: string;
  /// The names of those who reacted, as `joined` gives them.
  who: string;
  /// The names its mentions show, likewise.
  mentioned: string;
  /// Of a poll: who chose each option, likewise, and this member.
  voters: string;
  me?: string;
  /// Seconds the server's clock is ahead of this one.
  ahead: number;
  /// Of a poll: messages after it aren't all here.
  partial: boolean;
  /// Goes on from the message above, so shows no name or picture of its own.
  grouped: boolean;
  /// Of a message that stands for a call: whether it is this member's, and
  /// the newest, which offers to call.
  callMine: boolean;
  callLast?: boolean;
  /// The day it is, for one apart from its day's divider: its time says the
  /// day too, unless it is today.
  dated?: string;
  where: string;
  may: number;
  /// Replies in the thread it roots, shown as a link that opens it.
  /// How many replies its thread has, in words; empty for none.
  replies: string;
  pinned: boolean;
  /// A moderator had deleted it, and it is there again: what `keep` takes,
  /// and that moderator's name where known.
  stillThere?: string;
  deletedBy?: string;
  /// Gone to from a search, a pin or a reply.
  focused: boolean;
  /// The one row the Tab key comes to.
  stop: boolean;
  /// Its tools show; "react" with the emoji to choose from, "delete" with
  /// the ways to delete it.
  tools: boolean | "react" | "delete";
  /// The person is editing it.
  editing: boolean;
  /// Its editor stands open with an edit that wasn't taken.
  reopened?: boolean;
  state?: State;
  /// What it waits for, where its state is "queued".
  waits?: PendingMessage["waits"];
  online: boolean;
  /// Its edit is on its way, and how that stands.
  saving?: Going;
  actions: RowActions;
}

/// How a message on its way stands.
export type Going = "sending" | "waiting" | "held";
const EDITED: Record<Going, string> = {
  sending: "(edited, sending…)",
  waiting: "(edited, waiting for a connection)",
  held: "(edited, waiting: read the notice below)",
};
/// "held": until the person answers the notice over what they type;
/// "asking": until the server says who in charge was seen, which it is slow to;
/// "queued": here, for what `PendingMessage.waits` says.
export type State = Going | "asking" | "queued" | Failure;

/// How a message that wasn't sent stands: one "lost" hasn't got its files at
/// hand any more, one "unsure" may have arrived all the same.
const NOT_SENT = {
  failed: "Not sent",
  lost: "Not sent. Its files have to be chosen again.",
  unsure: "Not sent: it may have arrived",
  unsureLost: "Not sent: it may have arrived. Its files have to be chosen again.",
};
export type Failure = keyof typeof NOT_SENT;

export const failureOf = (p: Pick<PendingMessage, "filesGone" | "unsure">): Failure =>
  p.unsure ? (p.filesGone ? "unsureLost" : "unsure") : p.filesGone ? "lost" : "failed";

/// It failed, and has buttons to try again or to put it away.
export const wasNotSent = (state: State | undefined) => !!state && state in NOT_SENT;
const isLost = (state: State | undefined) => state === "lost" || state === "unsureLost";

/// Names as one value, so that a row compares them at once.
const BETWEEN = "\u0000";
export const joined = (names: string[]) => names.join(BETWEEN);
const apart = (names: string) => (names ? names.split(BETWEEN) : []);

export const MessageRow = memo(function MessageRow(props: RowProps) {
  const { k, shown, name, mark, relayedBy, grouped, where, may, replies, pinned, state, actions, tools, editing } = props;
  const message = shown.message;
  const open = editing || !!props.reopened;
  const emoji = useMemo(() => emojiMap(shown.emoji), [shown.emoji]);
  const mentions = useMemo(() => mentionsShown(shown.text, apart(props.mentioned)), [shown.text, props.mentioned]);
  const [revealed, setRevealed] = useState(false);
  const hidden = Boolean(shown.held) && !revealed;
  const sent = full(message.serverTime);
  const id = `message-${k}`;
  const failure = state && state in NOT_SENT ? (state as Failure) : null;
  // Edited to say something else, it is a message like any other.
  const line = message.call && !shown.edited && (
    <CallLine
      note={message.call}
      mine={props.callMine}
      name={name}
      time={clock(message.serverTime)}
      iso={iso(message.serverTime)}
      full={sent}
      last={!!props.callLast}
    />
  );
  const classes = ["message"];
  if (grouped) classes.push("grouped");
  if (message.mention) classes.push("mentioned");
  if (props.focused) classes.push("focused");
  if (tools) classes.push("active");
  if (state) classes.push("pending");
  if (failure) classes.push("failed");
  const label = state === "waiting" ? "Waiting for a connection" : state === "held" ? "Waiting: read the notice below" : state === "asking" ? ASKING : state === "queued" ? "Not sent yet" : "Sending";
  const when = state ? (
    failure ? null : (
      <span className="sending muted" role="img" aria-label={label} title={label}>
        <ClockIcon size={16} />
      </span>
    )
  ) : (
    <time className="muted" dateTime={iso(message.serverTime)} title={sent} aria-label={sent}>
      {grouped ? bare(message.serverTime) : props.dated ? time(message.serverTime) : clock(message.serverTime)}
    </time>
  );
  const who = may & MAY.person ? () => actions.person(message.sender) : undefined;
  return (
    <div
      className={classes.join(" ")}
      data-message={state ? undefined : message.id}
      id={id}
      role="article"
      aria-labelledby={line ? `${id}-said` : `${id}-who ${id}-said`}
      tabIndex={props.stop ? 0 : -1}
    >
      {line ? null : grouped ? (
        <span className="gutter">{when}</span>
      ) : who ? (
        <button type="button" tabIndex={-1} className="plain-button" onClick={who} aria-hidden="true">
          <Avatar name={name} of={props.address} />
        </button>
      ) : (
        <Avatar name={name} of={props.address} />
      )}
      <div className="body">
        {shown.replied !== undefined && <RepliedTo replied={shown.replied} name={props.repliedName ?? ""} onGo={actions.jump} />}
        {line ? null : grouped ? (
          <span id={`${id}-who`} className="visually-hidden">
            {name}
          </span>
        ) : (
          <div className="meta" id={`${id}-who`}>
            {who ? (
              <button type="button" tabIndex={-1} className="plain-button who" onClick={who}>
                <strong dir="auto">{name}</strong>
              </button>
            ) : (
              <strong className="who" dir="auto">
                {name}
              </strong>
            )}
            {props.alike && <small className="muted author-address">{props.address}</small>}
            {mark === "webhook" && (
              <>
                <span className="badge">Webhook</span>
                <small className="muted">relayed by {relayedBy}</small>
              </>
            )}
            {mark === "bot" && <span className="badge">Bot</span>}
            {mark === "former" && <small className="muted">no longer here</small>}
            {when}
            {!state && <TimerMark message={message} />}
          </div>
        )}
        <div className="said" id={`${id}-said`}>
          {open ? (
            <EditBox
              shown={shown}
              asked={editing}
              left={leftEdit(where, message, shown.text, shown.title)}
              leftTitle={leftTitle(where, message)}
              began={leftBegan(where, message)}
              onTyped={(text, began, title) => actions.typed(k, text, message, began, title)}
              onSave={(text, previews, title, tags) => actions.saveEdit(shown, text, previews, title, tags)}
              onDone={() => actions.stopEdit(k)}
              onCancel={() => {
                if (message.unsaved) actions.dropEdit(message);
                actions.stopEdit(k);
              }}
            />
          ) : line ? (
            line
          ) : (
            <>
              {hidden && (
                <p className="held muted">
                  Hidden by this server's rule "{shown.held}".
                  {may & MAY.remove ? (
                    <>
                      {" "}
                      <button type="button" tabIndex={-1} className="link" onClick={() => setRevealed(true)}>
                        Show
                      </button>
                    </>
                  ) : null}
                </p>
              )}
              {!hidden && shown.text && (
                <div className={onlyEmoji(shown.text, emoji) ? "text jumbo" : "text"} dir="auto">
                  <Markdown
                    text={shown.text}
                    emoji={emoji}
                    mentions={mentions}
                    message={`${where}|${message.channel}|${k}`}
                    onTurn={(more) => actions.turn?.(k, more)}
                    after={
                      shown.edited && (
                        <small className="muted edited">
                          {" "}
                          {props.saving ? EDITED[props.saving] : "(edited)"}
                        </small>
                      )
                    }
                  />
                </div>
              )}
              {!hidden && !shown.gone && message.poll && (
                <Poll
                  message={message}
                  votes={shown.votes ?? NO_VOTES}
                  names={apart(props.voters)}
                  me={props.me}
                  ahead={props.ahead}
                  partial={props.partial}
                  onVote={may & MAY.react ? (choices) => actions.vote(shown, choices) : undefined}
                />
              )}
            </>
          )}
          {message.firstSentAt && !line && !open && (
            <p className="muted sent-again" title={`First written ${full(message.firstSentAt)}, as its sender's app says. The server had failed, and the one that took over didn't have it.`}>
              Sent again, first written {before(message.firstSentAt, message.serverTime)}
            </p>
          )}
          {props.commandFor && <p className="muted command-used">Used a command for {props.commandFor}</p>}
          {!hidden &&
            message.attachments.map((a, index) =>
              isLost(state) ? (
                <FileCard key={index} file={a} at={null} />
              ) : (
                <Attached
                  key={index}
                  file={a}
                  from={message.sender}
                  at={state ? null : { where, channel: message.channel, message: message.id, index }}
                  onOpen={actions.openPicture}
                />
              ),
            )}
          <Previews previews={shown.previews} />
        </div>
        <Reactions
          reactions={shown.reactions}
          names={apart(props.who)}
          onToggle={may & MAY.react ? (r) => actions.react(shown, r.emoji, r.custom, r.mine) : undefined}
        />
        {message.invalidState && <small className="warning">Sent with an invalid community state</small>}
        {pinned && (
          <small className="muted pinned-mark">
            <PinIcon size={16} aria-hidden="true" /> Pinned
          </small>
        )}
        {props.stillThere !== undefined && (
          <div className="row-end">
            <span className="undone">{props.deletedBy ?? "A moderator"} had deleted this before the server failed. That deletion was lost.</span>
            <div className="actions">
              <button type="button" tabIndex={-1} onClick={() => actions.remove(shown, name, "moderate")}>
                Delete again
              </button>
              <button type="button" tabIndex={-1} onClick={() => actions.keep(props.stillThere!)}>
                Keep
              </button>
            </div>
          </div>
        )}
        {replies && Boolean(may & MAY.thread) && (
          <button type="button" tabIndex={-1} className="link replies" onClick={() => actions.openThread(message.id)}>
            {replies}
          </button>
        )}
        {failure && (
          <NotSent how={failure} text={withMentions(shown.text, mentions)} tabIndex={-1} onRemove={() => actions.discard(k)} onRetry={() => actions.retry(k)} />
        )}
        {state === "asking" && <Asking tabIndex={-1} onRemove={() => actions.discard(k)} />}
        {state === "queued" && props.waits && (
          <Queued waits={props.waits} online={props.online} tabIndex={-1} onTakeBack={() => actions.takeBack(k)} onAsIs={(files) => actions.asIs(k, files)} />
        )}
      </div>
      {!state && !open && may !== 0 && may !== MAY.person && (
        tools ? (
          <RowTools {...props} open={tools === true ? undefined : tools} />
        ) : (
          <button type="button" tabIndex={-1} className="visually-hidden" onClick={() => actions.tools(k)}>
            Message actions
          </button>
        )
      )}
    </div>
  );
});

const ASKING = "Not sent yet: waiting for the server to answer";

/// A message the server's answer is waited for with: it goes by itself then.
export function Asking({ tabIndex, onRemove }: { tabIndex?: number; onRemove: () => void }) {
  return (
    <div className="row-end">
      <span className="muted">{ASKING}</span>
      <div className="actions">
        <button type="button" tabIndex={tabIndex} onClick={onRemove}>
          Remove
        </button>
      </div>
    </div>
  );
}

/// What ends a message that wasn't sent.
export function NotSent({
  how,
  text,
  tabIndex,
  onRemove,
  onRetry,
}: {
  how: Failure;
  /// To copy, and say another way where this one stays shut.
  text: string;
  tabIndex?: number;
  onRemove: () => void;
  onRetry: () => void;
}) {
  const copying = useCopy(text, "message");
  return (
    <>
      <div className="row-end">
        <span className="unsent">{NOT_SENT[how]}</span>
        <div className="actions">
          {text && <CopyButton copying={copying} tabIndex={tabIndex} />}
          <button type="button" tabIndex={tabIndex} onClick={onRemove}>
            Remove
          </button>
          <button type="button" tabIndex={tabIndex} onClick={onRetry}>
            {isLost(how) ? "Write again" : "Try again"}
          </button>
        </div>
      </div>
      {copying.failure}
    </>
  );
}

/// What can be done with a message: shown on the row pointed at, tapped or
/// reached with the keyboard, and made only then.
function RowTools({ k, shown, name, address, may, pinned, actions, open }: RowProps & { open?: "react" | "delete" }) {
  const message = shown.message;
  const [picking, setPicking] = useState(open === "react");
  const [deleting, setDeleting] = useState(open === "delete");
  const removal = removalOf(may);
  const button = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (open === "react") setPicking(true);
    if (open === "delete") setDeleting(true);
  }, [open]);
  useLayoutEffect(() => {
    if (!picking && !deleting) return;
    actions.hold(k);
    return () => actions.hold(null);
  }, [picking, deleting, k, actions]);
  // Over the message, and under one that begins above the view.
  const bar = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const view = bar.current!.closest(".messages");
    if (view && bar.current!.getBoundingClientRect().top < view.getBoundingClientRect().top) bar.current!.classList.add("under");
  }, []);
  const tool = (label: string, title: string, icon: React.ReactNode, act: () => void) => (
    <button type="button" tabIndex={-1} className="icon-button small message-action" onClick={act} aria-label={label} title={title}>
      {icon}
    </button>
  );
  return (
    <div ref={bar} className="message-actions" role="toolbar" aria-label="Message actions">
      {Boolean(may & MAY.react) && (
        <>
          <button
            ref={button}
            type="button"
            tabIndex={-1}
            className="icon-button small message-action"
            onClick={() => setPicking(!picking)}
            aria-label="Add reaction"
            aria-expanded={picking}
            title="Add reaction (+)"
          >
            <SmilePlusIcon size={16} />
          </button>
          {picking && (
            <EmojiPicker
              anchor={button}
              label="Reaction"
              onPick={(e, custom) => {
                setPicking(false);
                const mine = shown.reactions.find((r) => r.emoji === e && r.mine && r.custom?.image === custom?.image);
                actions.react(shown, e, custom, !!mine);
              }}
              onClose={() => setPicking(false)}
            />
          )}
        </>
      )}
      {Boolean(may & MAY.reply) && tool("Reply", "Reply (R)", <ReplyIcon size={16} />, () => actions.reply(shown))}
      {Boolean(may & MAY.thread) &&
        tool("Reply in thread", "Reply in thread (T)", <ThreadIcon size={16} />, () => actions.openThread(message.id))}
      {Boolean(may & MAY.edit) && tool("Edit message", "Edit (E)", <PencilIcon size={16} />, () => actions.edit(k))}
      {Boolean(may & MAY.pin) &&
        tool(
          pinned ? "Unpin message" : "Pin message",
          pinned ? "Unpin message" : "Pin message",
          pinned ? <PinOffIcon size={16} /> : <PinIcon size={16} />,
          () => actions.pin(message),
        )}
      {Boolean(may & MAY.report) &&
        tool("Report message", "Report message", <FlagIcon size={16} />, () => actions.report(shown, name))}
      {Boolean(may & MAY.block) && (
        <BlockButton
          className="icon-button small message-action"
          tabIndex={-1}
          person={{ identity: message.sender, name, address }}
        />
      )}
      {removal && (
        <DeleteButton
          how={removal}
          open={deleting}
          onOpen={setDeleting}
          onRemove={(how) => actions.remove(shown, name, how)}
        />
      )}
    </div>
  );
}
