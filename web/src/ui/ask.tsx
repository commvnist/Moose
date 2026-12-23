// The one way to ask before doing what can't be taken back, or what takes
// something from someone.

import { useId, useSyncExternalStore } from "react";
import { Dialog } from "./Dialog";
import { FormEnd } from "./FormEnd";

interface Question {
  /// The question, naming what it is about: "Ban Sam?"
  title: string;
  /// One line on what follows, and whether it can be undone.
  about: string;
  /// The button, named for the act: "Ban".
  act: string;
  /// What not going on says, where "Cancel" would read as the act.
  keep?: string;
}

let asked: { question: Question; answer: (yes: boolean) => void } | null = null;
const listeners = new Set<() => void>();

function put(next: typeof asked) {
  asked?.answer(false);
  asked = next;
  for (const listener of listeners) listener();
}

/// Asks, and answers whether to go on.
///
///     if (await ask({ title: "Ban Sam?", about: "…", act: "Ban" })) ban();
export function ask(question: Question): Promise<boolean> {
  return new Promise((answer) => put({ question, answer }));
}

/// Takes the question away, unanswered: what it was about is no longer shown.
export const withdraw = () => put(null);

/// The question, over everything else. Focus starts on Cancel.
export function ConfirmDialog({ title, about, act, keep, onAnswer }: Question & { onAnswer: (yes: boolean) => void }) {
  const id = useId();
  return (
    <Dialog title={title} onClose={() => onAnswer(false)} asks={id}>
      <div className="stack">
        <p id={id}>{about}</p>
        <FormEnd action={act} danger onAction={() => onAnswer(true)} cancel={keep} onCancel={() => onAnswer(false)} />
      </div>
    </Dialog>
  );
}

/// Where `ask` asks; once, at the app's root.
export function Questions() {
  const now = useSyncExternalStore(
    (changed) => {
      listeners.add(changed);
      return () => {
        listeners.delete(changed);
      };
    },
    () => asked,
  );
  if (!now) return null;
  return (
    <ConfirmDialog
      {...now.question}
      onAnswer={(yes) => {
        now.answer(yes);
        if (asked === now) put(null);
      }}
    />
  );
}
