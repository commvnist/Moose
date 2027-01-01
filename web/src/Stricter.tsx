// "Make this stricter…": what people at risk can hold tighter, each choice
// with its cost, alone or all at once (strict.ts). A list and no level, so
// nothing changes out of sight.

import { useEffect, useState, useSyncExternalStore } from "react";
import { useNotice } from "./notices";
import type { LockState, Screen } from "./shared/protocol";
import { client } from "./session";
import { LOCK_CHANGED, openSettings, useRun } from "./settingsState";
import { STRICT_CHOICES, type StrictChoice } from "./shared/strict";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice } from "./ui/Notice";

/// What each is called, and what it costs.
const WORDS: Record<StrictChoice, { name: string; cost: string }> = {
  ownerAway: {
    name: "Don't send while nobody in charge is around",
    cost: "When the owner hasn't been seen for a week, private channels and groups stop until they're back. You're warned after a day.",
  },
  anyKeyChange: {
    name: "Hold messages after any friend's key change",
    cost: "More interruptions, and nearly all are harmless. Without this, only friends you verified are held.",
  },
  password90: { name: "Ask for my password every 90 days", cost: "You sign in again on each device." },
  lockAway: { name: "Lock Moose when I'm away from it", cost: "After 5 minutes without use. Calls don't ring while it's locked." },
  remoteWipe: {
    name: "Remote wipe",
    cost: "A device you remove can't be unlocked any more. But none can be unlocked while your server is down.",
  },
  hidePush: { name: "Hide text and sender in notifications", cost: "They say only that something came." },
  noStrangers: {
    name: "No friend requests from strangers",
    cost: "Only people you share a community or group with can ask. Others need another way to reach you.",
  },
  stripMusic: { name: "Remove hidden data from songs too", cost: "Songs arrive without title and cover." },
  vanishing: { name: "Start new direct chats with disappearing messages", cost: "Messages go after 30 days, for both. Either of you can change it in the chat." },
};

export const useStrict = (choice: StrictChoice) =>
  useSyncExternalStore(client.subscribeScreen, () => client.screen()?.strict[choice] ?? false);

export function StrictToggle({ choice }: { choice: StrictChoice }) {
  const on = useStrict(choice);
  const { busy, error, run } = useRun();
  const { name, cost } = WORDS[choice];
  return (
    <>
      <label className="toggle">
        <input
          type="checkbox"
          checked={on}
          disabled={busy}
          onChange={(e) => {
            const on = e.target.checked;
            void run(() => client.request({ op: "strict", choices: [choice], on }));
          }}
        />
        <span>
          <strong>{name}</strong>
          <small className="muted">{cost}</small>
        </span>
      </label>
      {error && <Notice kind="error">{error}</Notice>}
    </>
  );
}

export function StricterDialog({ screen, onClose }: { screen: Screen; onClose: () => void }) {
  const { busy, error, run } = useRun();
  const all = STRICT_CHOICES.every((choice) => screen.strict[choice]);
  return (
    <Dialog title="Make this stricter" onClose={onClose}>
      <div className="stack">
        <p className="muted">For people at higher risk. Each one costs you something, and counts on all your devices.</p>
        {STRICT_CHOICES.map((choice) => (
          <StrictToggle key={choice} choice={choice} />
        ))}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action="Done"
          onAction={onClose}
          cancel={all ? "Turn all off" : "Turn all on"}
          onCancel={() => void run(() => client.request({ op: "strict", choices: [...STRICT_CHOICES], on: !all }))}
          busy={busy && "Saving…"}
        />
      </div>
    </Dialog>
  );
}

/// How this device locks, read again whenever that changes; undefined until
/// it is known.
export function useLockState(): LockState | null | undefined {
  const [state, setState] = useState<LockState | null>();
  useEffect(() => {
    const read = () => void client.request<LockState>({ op: "lockState" }).then(setState, () => setState(null));
    read();
    addEventListener(LOCK_CHANGED, read);
    return () => removeEventListener(LOCK_CHANGED, read);
  }, []);
  return state;
}

/// The two choices about the lock need something of the person on each device:
/// a PIN is theirs alone to choose, and proves a change of the lock.
export function StrictLock({ screen }: { screen: Screen }) {
  const { lockAway, remoteWipe } = screen.strict;
  const lock = useLockState();
  const unlocked = lock && !lock.asks && (lockAway || remoteWipe);
  const unwiped = lock?.asks && remoteWipe && !lock.remote && lock.remoteOffered;
  useNotice(
    (unlocked || unwiped) && {
      id: "strict-lock",
      level: "ask",
      name: "Finish making this device stricter",
      text: unlocked
        ? `You chose ${lockAway ? "to lock Moose when you're away" : "remote wipe"}. This device needs a PIN or password for that.`
        : "You chose remote wipe. Turn it on for this device too.",
      actions: [{ label: "Set it up…", run: () => openSettings("device") }],
      later: () => 7 * 24 * 3600 * 1000,
    },
  );
  return null;
}
