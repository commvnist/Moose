// The call this device is in, for the parts of the screen that show it.
// Each reads only what it shows, so someone speaking draws that person
// again and nothing else.

import { useEffect, useRef, useSyncExternalStore } from "react";
import { Calls } from "../call";
import { callSounds } from "../callSounds";
import { sameList, WAY_ON, type CallParticipant, type CallStats, type CallView } from "../callState";
import { keepOnPhone } from "../phoneCall";
import { client } from "../session";
import { play } from "../sounds";

export const calls = new Calls(client);
keepOnPhone(calls);

/// What `select` takes from the shown call. A component draws again only
/// when that changes, by `same`.
export function useCall<T>(select: (view: CallView) => T, same: (a: T, b: T) => boolean = Object.is): T {
  const kept = useRef<{ value: T } | null>(null);
  return useSyncExternalStore(calls.store.subscribe, () => {
    const value = select(calls.store.snapshot());
    if (!kept.current || !same(kept.current.value, value)) kept.current = { value };
    return kept.current.value;
  });
}

export const useInCall = () => useCall((v) => v.call !== null);

/// Whether this device is in the call of `channel` at `where`.
export const useHere = (where: string, channel: number) => useCall((v) => v.call?.where === where && v.call.channel === channel);

/// Whether the bar, which says how the last call ended, offers the way
/// back to the call of `channel` at `where`. Nothing else does then.
export const useWayOn = (where: string, channel: number) =>
  useCall(({ ended }) => !!ended && !ended.place.test && WAY_ON[ended.how] !== null && ended.place.where === where && ended.place.channel === channel);

/// The conversation whose call is ringing on this screen.
let rings: string | null = null;
const ringWatchers = new Set<() => void>();
export function setRings(where: string | null) {
  if (rings === where) return;
  rings = where;
  for (const tell of ringWatchers) tell();
}

/// Whether a ringing call's own card offers to answer the call at `where`.
export const useRings = (where: string) =>
  useSyncExternalStore(
    (tell) => {
      ringWatchers.add(tell);
      return () => void ringWatchers.delete(tell);
    },
    () => rings === where,
  );

/// How many are in the call.
export const useCount = (): number => useCall((v) => v.call?.participants.length ?? 0);

/// Who is in the call, by device, in the order they came.
export const useDevices = (): string[] => useCall((v) => v.call?.participants.map((p) => p.device) ?? [], sameList);

export const usePerson = (device: string): CallParticipant | undefined =>
  useCall((v) => v.call?.participants.find((p) => p.device === device));

/// A connection's figures, read while something shows them.
export function useStats(device: string | undefined): CallStats | null {
  return useSyncExternalStore(calls.store.watchStats, () => (device ? calls.store.stats(device) : null));
}

/// Sounds for the call: joining and leaving it, others joining and
/// leaving (unless deafened), mute and deafen.
export function useCallSounds() {
  useEffect(() => {
    let was = calls.snapshot().call;
    return calls.subscribe(() => {
      const now = calls.snapshot().call;
      for (const sound of callSounds(was, now)) play(sound);
      was = now;
    });
  }, []);
}

// -- Names ----------------------------------------------------------------------

/// A person in the call, as the place it belongs to names them.
export interface Named {
  name: string;
  address: string;
  /// The key they have everywhere, hex, not the one they take part here by.
  identity: string;
}

/// The names of the people in the call, asked of the worker once for each
/// newcomer: the call goes on while the app shows another place, whose
/// members are others.
let names: { where: string; known: Record<string, Named>; asked: Set<string> } = { where: "", known: {}, asked: new Set() };
const readers = new Set<() => void>();

calls.subscribe(() => {
  const { call } = calls.snapshot();
  if (!call) return;
  if (names.where !== call.where) names = { where: call.where, known: {}, asked: new Set() };
  const of = names;
  const shown = call.participants.map((p) => p.identity);
  const unknown = shown.filter((identity) => identity !== null).filter((identity) => !of.known[identity] && !of.asked.has(identity));
  if (unknown.length === 0) return;
  for (const identity of unknown) of.asked.add(identity);
  client.request<Record<string, Named>>({ op: "callNames", where: call.where }).then(
    (known) => {
      of.known = known;
      for (const reader of readers) reader();
    },
    (e: unknown) => console.error("the names of the people in the call couldn't be read", e),
  );
});

/// The names of everybody known so far, by identity.
export function useNames(): Record<string, Named> {
  return useSyncExternalStore(
    (reader) => {
      readers.add(reader);
      return () => {
        readers.delete(reader);
      };
    },
    () => names.known,
  );
}

/// Who `person` is: null while they are still joining or not yet known.
export function useNamed(person: CallParticipant | undefined): Named | null {
  const known = useNames();
  return person?.identity ? (known[person.identity] ?? null) : null;
}
