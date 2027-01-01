// Where the person is: the place shown is a step of the page's history, so
// back and forward move between places, and the device remembers it, so the
// app opens where it was left.

import { useEffect, useSyncExternalStore } from "react";
import { goToChannel, lastChannel } from "./Keyboard";
import type { Remembered, Spot } from "./shared/protocol";
import { client } from "./session";
import { onStep, showStep, stepAtStart } from "./ui/back";
import { quietly } from "./ui/Notice";

const places = new Map<string, Spot>();
let step: string | null = null;
/// The step was reached by going back, or by opening the app: whatever shows
/// is its place, even where that is another one (a channel since deleted).
let returning = false;

/// As styles.css: room for one pane, where the list is what a place opens
/// from. Back leads to that list there, not from channel to channel.
const onePane = matchMedia("(max-width: 37.5em), (max-height: 31.25em) and (max-width: 62.5em)");

export function useOnePane(): boolean {
  return useSyncExternalStore(
    (changed) => {
      onePane.addEventListener("change", changed);
      return () => onePane.removeEventListener("change", changed);
    },
    () => onePane.matches,
  );
}

const same = (a: Spot | undefined, b: Spot) => JSON.stringify(a) === JSON.stringify(b);

/// Opens `place`, switching to its server or conversation first.
function open(place: Spot) {
  if ("host" in place) goToChannel(client, null, place.host, place.channel);
  else client.request({ op: "home", conversation: place.conversation }).catch(() => {});
}

onStep((to) => {
  const place = places.get(to);
  if (!place) return false;
  step = to;
  returning = true;
  open(place);
  return true;
});

/// What the worker remembered, before the first place shows.
export function seedSteps(kept: Remembered) {
  for (const [id, place] of kept.steps) {
    places.set(id, place);
    if ("host" in place) lastChannel.set(place.host, place.channel);
  }
  const at = stepAtStart();
  if (at && places.has(at)) {
    step = at;
    returning = true;
    showStep(at);
  }
  // The worker shows the server; its channel is the page's to choose.
  if (kept.place && "host" in kept.place) goToChannel(client, null, kept.place.host, kept.place.channel, false);
}

/// `place` is what the page shows now; null while that isn't known.
export function usePlace(place: Spot | null) {
  const key = place && JSON.stringify(place);
  useEffect(() => {
    if (!key) return;
    const now = JSON.parse(key) as Spot;
    if ("host" in now) lastChannel.set(now.host, now.channel);
    const back = returning;
    returning = false;
    if (step && same(places.get(step), now)) return;
    if (!step || !(back || onePane.matches)) step = crypto.randomUUID();
    places.set(step, now);
    showStep(step);
    quietly(client.request({ op: "remember", step, place: now }));
  }, [key]);
}
