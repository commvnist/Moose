// The one dialog that asks for the password or recovery key before power over
// the community is given or handed over. The worker asks (worker/grave.ts), so
// that no screen can forget to.

import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import type { WayAsked } from "./client";
import { client } from "./session";
import type { GraveKind } from "./shared/protocol";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice } from "./ui/Notice";
import { useWayIn } from "./WayIn";

const WORDS: Record<GraveKind, { title: string; about: string; act: string }> = {
  power: {
    title: "Give these rights?",
    about: "Whoever gets them can change who may do what here. Your password shows that it's you, and not just someone with your device.",
    act: "Give rights",
  },
  offer: {
    title: "Offer the community?",
    about: "Your password shows that it's you who gives it away, and not just someone with your device.",
    act: "Offer",
  },
  deputy: {
    title: "Name your deputy?",
    about: "If the server goes back to an older state while you're away, they can say how the community goes on. Your password shows that it's you.",
    act: "Name deputy",
  },
  noDeputy: {
    title: "Have no deputy?",
    about: "Nobody else can then start over for you. Your password shows that it's you.",
    act: "End it",
  },
  newAddress: {
    title: "Move the server there?",
    about: "Everybody's app goes to this address once the server here is closed. Your password shows that it's you who says so, and not just someone with your device or the server.",
    act: "Sign the address",
  },
  sameAddress: {
    title: "Stay at this address?",
    about: "Nobody's app goes to the other one then. Your password shows that it's you.",
    act: "Stay here",
  },
  startOver: {
    title: "Start over with your password",
    about: "Everybody's app then follows what you chose. Your password shows that it's you.",
    act: "Start over",
  },
};

/// Where the worker asks; once, at the app's root.
export function Grave() {
  const asked = useSyncExternalStore(client.wayAsked.subscribe, client.wayAsked.now);
  return asked && <Asks key={asked.id} asked={asked} />;
}

function Asks({ asked: { id, kind, wrong, times } }: { asked: WayAsked }) {
  const way = useWayIn();
  const [busy, setBusy] = useState(false);
  const { title, about, act } = WORDS[kind];
  useEffect(() => setBusy(false), [times]);
  const answer = (given: Parameters<typeof client.answerWay>[1]) => {
    way.clear();
    client.answerWay(id, given);
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (busy || !way.ready) return;
    setBusy(true);
    answer(way.way());
  };
  return (
    <Dialog title={title} onClose={() => !busy && answer(null)}>
      <form className="stack" onSubmit={submit}>
        <p>{about}</p>
        {way.fields(busy)}
        {wrong && !busy && <Notice kind="error">{wrong}</Notice>}
        <FormEnd action={act} busy={busy && "Checking…"} disabled={!way.ready} onCancel={() => answer(null)} />
      </form>
    </Dialog>
  );
}
