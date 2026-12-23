// People's statuses on the page: the mark on a picture, the line under a
// name, and where someone sets their own. What is chosen applies in the
// worker, for all of the account's devices (statuses.ts).

import { useId, useRef, useState, useSyncExternalStore, type FormEvent, type RefObject } from "react";
import { useBlocked } from "./Blocking";
import { visible } from "./clean";
import { time } from "./dates";
import { EmojiPicker } from "./EmojiPicker";
import { CloseIcon, PencilIcon, SettingsIcon, SmileIcon } from "./icons";
import { useProfile } from "./profiles";
import type { Member } from "./protocol";
import { client, profiles } from "./session";
import { openSettings } from "./Settings";
import {
  DND_ENDINGS,
  LINE_ENDINGS,
  STATE_NAMES,
  TEXT_MAX,
  fits,
  isDnd,
  lineOf,
  oneLine,
  stateOf,
  type Choice,
  type Ending,
  type Line,
  type OwnStatus,
} from "./status";
import { Avatar } from "./ui/Avatar";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";

import { Notice, say } from "./ui/Notice";
import { Popover } from "./ui/Popover";
import { StatusMark } from "./ui/StatusMark";
import "./status.css";

const own = () => client.screen()?.status ?? null;
/// This account's own status; null without an account.
export const useOwnStatus = () => useSyncExternalStore(client.subscribeScreen, own);
/// Whether nothing may sound or ring now.
export const isDndNow = () => isDnd(own());

/// What is shown of this account to itself.
export const ownState = (status: OwnStatus | null): Choice => (status?.away ? "away" : (status?.choice ?? "online"));

/// The state to show of `member`: this account's own as it chose it.
export function useStateOf(member: Member, me: string | undefined): Choice {
  const status = useOwnStatus();
  return member.id === me ? ownState(status) : stateOf(member);
}

/// What `member` says of themselves, if it is to be seen here.
export function useLine(member: Pick<Member, "id" | "address" | "status">): Line | null {
  const profile = useProfile(profiles, member.address)?.profile.status;
  const blocked = useBlocked();
  return blocked.has(member.id) ? null : lineOf(member.status, profile && visible(profile));
}

/// The line under a name, cut to its room.
export function StatusLine({ line }: { line: Line | null }) {
  if (!line) return null;
  const words = [line.emoji, line.text].filter(Boolean).join(" ");
  return (
    <small className="member-status" title={words}>
      {words}
    </small>
  );
}

/// The line in full, with when it ends, on someone's card.
export function StatusWords({ line }: { line: Line }) {
  return (
    <p className="profile-status">
      {[line.emoji, line.text].filter(Boolean).join(" ")}
      {line.until > 0 && <small className="muted"> until {time(line.until)}</small>}
    </p>
  );
}

/// How the other person in a direct conversation is, under their name.
export function PeerStatus({ member, known }: { member: Member; known: boolean }) {
  const line = useLine(member);
  const words = line && [line.emoji, line.text].filter(Boolean).join(" ");
  if (!known && !words) return null;
  const state = stateOf(member);
  return (
    <p className="muted peer-status" title={words ?? undefined}>
      {known && (
        <>
          <StatusMark state={state} />
          {STATE_NAMES[state]}
        </>
      )}
      {known && words && " · "}
      {words}
    </p>
  );
}

const wrong = (e: Error) => say(e.message);

// -- This account's own -----------------------------------------------------------------

/// Who is signed in, at the foot of the sidebar: it opens their status.
export function Foot({ name, address }: { name: string; address: string }) {
  const status = useOwnStatus();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const below = status?.line ? [status.line.emoji, status.line.text].filter(Boolean).join(" ") : address;
  return (
    <footer className="me">
      <button
        ref={anchor}
        type="button"
        className="me-open"
        aria-haspopup="dialog"
        aria-expanded={open}
        title="Set your status"
        onClick={() => setOpen(!open)}
      >
        <Avatar name={name} of={address} mark={ownState(status)} />
        <span>
          <span className="member-name">{name}</span>
          <span className="fine">{below}</span>
          <span className="visually-hidden">, {STATE_NAMES[ownState(status)]}</span>
        </span>
      </button>
      <button className="icon-button" onClick={() => openSettings()} aria-label="Settings" title="Settings">
        <SettingsIcon size={16} />
      </button>
      {open && <Panel anchor={anchor} name={name} address={address} onClose={() => setOpen(false)} />}
    </footer>
  );
}

/// The same where the sidebar gives way to a conversation.
export function RailFoot({ name, address }: { name: string; address: string }) {
  const status = useOwnStatus();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        ref={anchor}
        type="button"
        className="server own"
        aria-label={`Your status and settings, ${STATE_NAMES[ownState(status)]}`}
        title="Your status and settings"
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <Avatar name={name} of={address} mark={ownState(status)} />
      </button>
      {open && <Panel anchor={anchor} name={name} address={address} settings onClose={() => setOpen(false)} />}
    </>
  );
}

const CHOICES: { choice: Choice; name: string; about?: string }[] = [
  { choice: "online", name: STATE_NAMES.online },
  { choice: "away", name: STATE_NAMES.away },
  { choice: "dnd", name: STATE_NAMES.dnd, about: "No notifications, sounds or ringing on any device." },
  { choice: "offline", name: "Appear offline", about: "People still see you when you write, join a call or change your message." },
];

/// "A", "A and B", "A, B and C".
function list(names: string[]): string {
  return names.length < 2 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

function Panel({
  anchor,
  name,
  address,
  settings,
  onClose,
}: {
  anchor: RefObject<HTMLButtonElement | null>;
  name: string;
  address: string;
  /// Ends in the way to the settings, where nothing else leads there.
  settings?: boolean;
  onClose: () => void;
}) {
  const status = useOwnStatus();
  const id = useId();
  const [writing, setWriting] = useState(false);
  // Shown as chosen at once, until the worker says how it is now.
  const [picked, setPicked] = useState<{ choice: Choice; was: OwnStatus | null } | null>(null);
  if (!status) return null;
  if (writing) return <LineDialog onClose={onClose} />;
  const choose = (choice: Choice, until: number | null) => {
    setPicked({ choice, was: status });
    client.request({ op: "status", choice, until }).catch((e: Error) => {
      setPicked(null);
      wrong(e);
    });
  };
  const { line } = status;
  const choice = picked?.was === status ? picked.choice : status.choice;
  const old = status.old;
  const need = `${old.length > 1 ? "their servers need" : "its server needs"} an update.`;
  const one = `${old.length > 1 ? "they need" : "it needs"} an update.`;
  return (
    <Popover anchor={anchor} label="Your status" onClose={onClose} side="above" className="status-panel">
      <div className="status-who">
        <strong>{name}</strong>
        <small className="muted address">{address}</small>
      </div>
      {line ? (
        <div className="status-line">
          <span>
            <span>{[line.emoji, line.text].filter(Boolean).join(" ")}</span>
            {line.until > 0 && <small className="muted">Until {time(line.until)}</small>}
          </span>
          <button type="button" className="icon-button" aria-label="Change your status message" title="Change" onClick={() => setWriting(true)}>
            <PencilIcon size={16} />
          </button>
          <button
            type="button"
            className="icon-button"
            aria-label="Clear your status message"
            title="Clear"
            onClick={() => void client.request({ op: "statusLine", emoji: "", text: "", until: null }).catch(wrong)}
          >
            <CloseIcon size={16} />
          </button>
        </div>
      ) : (
        <button type="button" onClick={() => setWriting(true)}>
          Set a status message…
        </button>
      )}
      <fieldset>
        <legend className="visually-hidden">Your status</legend>
        {CHOICES.map((c) => (
          <div key={c.choice}>
            <label>
              <input
                type="radio"
                name={id}
                checked={choice === c.choice}
                data-autofocus={choice === c.choice || undefined}
                onChange={() => choose(c.choice, null)}
              />
              <StatusMark state={c.choice} />
              <span>
                {c.name}
                {c.about && <small className="muted">{c.about}</small>}
                {c.choice === "online" && status.away && <small className="muted">Away now, as no device is in use.</small>}
              </span>
            </label>
            {c.choice === "dnd" && choice === "dnd" && (
              <Until label="Until" endings={DND_ENDINGS} until={status.until} onPick={(until) => choose("dnd", until)} />
            )}
          </div>
        ))}
      </fieldset>
      {status.homeOld && <p className="fine">Devices whose app is closed may still notify you: your server needs an update.</p>}
      {old.length > 0 &&
        (choice === "offline" ? (
          <Notice kind="warning" still>
            {list(old)} still {old.length > 1 ? "show" : "shows"} you as online: {one}
          </Notice>
        ) : (
          <p className="fine">
            Not shown in {list(old)}: {need}
          </p>
        ))}
      {status.withheld.map((at) => (
        <p key={at.place} className="fine">
          {at.anyway ? `Your status is shown in ${at.name}, where someone you blocked is.` : `Your status isn't shown in ${at.name}: someone you blocked is there.`}
          <button type="button" className="link" onClick={() => void client.request({ op: "statusAnyway", place: at.place, on: !at.anyway }).catch(wrong)}>
            {at.anyway ? "Don't show it there" : "Show it there anyway"}
          </button>
        </p>
      ))}
      {settings && (
        <button
          type="button"
          onClick={() => {
            onClose();
            openSettings();
          }}
        >
          Settings
        </button>
      )}
    </Popover>
  );
}

/// `at` (Unix ms) as a field for a time takes it: in this device's zone.
const asField = (at: number) => new Date(at - new Date(at).getTimezoneOffset() * 60_000).toISOString().slice(0, 16);

/// When something ends: one of `endings`, the time it has now, or one typed.
function Until({ label, endings, until, onPick }: { label: string; endings: Ending[]; until: number | null; onPick: (until: number | null) => void }) {
  const [typing, setTyping] = useState(false);
  return (
    <div className="status-until">
      <label>
        <span>{label}</span>
        <select
          value={typing ? "typed" : until === null ? "never" : "now"}
          onChange={(e) => {
            const ending = endings.find((x) => x.key === e.target.value);
            setTyping(e.target.value === "typed");
            if (ending) onPick(ending.at(Date.now()));
          }}
        >
          {until !== null && <option value="now">{time(until / 1000)}</option>}
          {endings.map((e) => (
            <option key={e.key} value={e.key}>
              {e.name}
            </option>
          ))}
          <option value="typed">A time you choose…</option>
        </select>
      </label>
      {typing && (
        <input
          type="datetime-local"
          aria-label="The time"
          autoFocus
          min={asField(Date.now())}
          defaultValue={asField(until ?? Date.now() + 3_600_000)}
          onChange={(e) => {
            const at = new Date(e.target.value).getTime();
            if (at > Date.now()) onPick(at);
          }}
        />
      )}
    </div>
  );
}

/// Where the status message is written.
export function LineDialog({ onClose }: { onClose: () => void }) {
  const status = useOwnStatus();
  // As it was when this opened.
  const [before] = useState(status?.line ?? null);
  const [emoji, setEmoji] = useState(before?.emoji ?? "");
  const [text, setText] = useState(before?.text ?? "");
  const kept = !before ? "today" : before.until > 0 ? "kept" : "never";
  const [ending, setEnding] = useState(kept);
  const [typed, setTyped] = useState(() => asField(Date.now() + 3_600_000));
  const [picking, setPicking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const field = useId();
  async function save(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    const now = Date.now();
    const until =
      ending === "kept" ? before!.until * 1000 : ending === "typed" ? new Date(typed).getTime() : LINE_ENDINGS.find((e) => e.key === ending)!.at(now);
    if (until !== null && !(until > now)) return setError("Choose a time that is still to come.");
    if (!fits(emoji, oneLine(text))) return setError("That is too long. Use fewer words.");
    setBusy(true);
    setError(null);
    try {
      await client.request({ op: "statusLine", emoji, text, until });
      onClose();
    } catch (e) {
      setError((e as Error).message);
      setBusy(false);
    }
  }
  return (
    <Dialog title="Status message" onClose={onClose}>
      <form className="stack" onSubmit={(e) => void save(e)}>
        <div className="status-say">
          <label htmlFor={field}>What's going on?</label>
          <span className="status-field">
            <button ref={button} type="button" className="icon-button" aria-label={emoji ? `Emoji: ${emoji}` : "Add an emoji"} title="Emoji" onClick={() => setPicking(!picking)}>
              {emoji ? <span className="status-emoji">{emoji}</span> : <SmileIcon size={20} />}
            </button>
            <input id={field} value={text} onChange={(e) => setText(e.target.value)} maxLength={TEXT_MAX} autoComplete="off" />
            {emoji && (
              <button type="button" className="icon-button" aria-label="Remove the emoji" title="Remove the emoji" onClick={() => setEmoji("")}>
                <CloseIcon size={16} />
              </button>
            )}
          </span>
        </div>
        <label>
          <span>Clear after</span>
          <select value={ending} onChange={(e) => setEnding(e.target.value)}>
            {before && before.until > 0 && <option value="kept">{time(before.until)}</option>}
            {LINE_ENDINGS.map((e) => (
              <option key={e.key} value={e.key}>
                {e.name}
              </option>
            ))}
            <option value="typed">A time you choose…</option>
          </select>
        </label>
        {ending === "typed" && (
          <input type="datetime-local" aria-label="The time" min={asField(Date.now())} value={typed} onChange={(e) => setTyped(e.target.value)} />
        )}
        <p className="fine">
          End-to-end encrypted. People in your communities, groups and direct messages see it, but not where your app
          sees someone you blocked.
        </p>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Save" busy={busy && "Saving…"} disabled={!emoji && !text.trim() && !before} onCancel={onClose} />
      </form>
      {picking && (
        <EmojiPicker
          anchor={button}
          label="Emoji of your status"
          standard
          onPick={(picked) => {
            setEmoji(picked);
            setPicking(false);
          }}
          onClose={() => setPicking(false)}
        />
      )}
    </Dialog>
  );
}

/// The status message in the settings, which opens where it is written.
export function StatusRow() {
  const status = useOwnStatus();
  const [open, setOpen] = useState(false);
  const line = status?.line;
  return (
    <div className="setting">
      <span>
        <strong>Status message</strong>
        <small className="muted">{line ? [line.emoji, line.text].filter(Boolean).join(" ") : "None"}</small>
      </span>
      <button type="button" onClick={() => setOpen(true)}>
        {line ? "Change…" : "Set…"}
      </button>
      {open && <LineDialog onClose={() => setOpen(false)} />}
    </div>
  );
}
