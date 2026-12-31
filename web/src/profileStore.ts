// The profiles the worker could open, kept for the page: each picture made an
// object URL once and released when it changes or goes. The UI reads them
// through useProfile; nothing here knows about the components that show one.

import { useSyncExternalStore } from "react";
import { smallUrl } from "./paint";
import type { Profile } from "./shared/protocol";

/// What the store reads profiles from: the client's notification of them.
interface ProfileSource {
  onProfiles(listener: (next: Record<string, Profile>) => void): () => void;
}

/// A profile as shown: its picture as an object URL.
export interface Shown {
  profile: Profile;
  picture: string | null;
}

function sameBytes(a: Uint8Array | null, b: Uint8Array | null): boolean {
  if (a === null || b === null) return a === b;
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

function same(a: Profile, b: Profile): boolean {
  return (
    a.status === b.status &&
    a.about === b.about &&
    a.pictureType === b.pictureType &&
    sameBytes(a.picture, b.picture)
  );
}

export class Profiles {
  private shown: Record<string, Shown> = {};
  private listeners = new Set<() => void>();

  constructor(client: ProfileSource) {
    client.onProfiles((next) => this.take(next));
  }

  private take(next: Record<string, Profile>) {
    const shown: Record<string, Shown> = {};
    for (const [address, profile] of Object.entries(next)) {
      const before = this.shown[address];
      if (before && same(before.profile, profile)) {
        shown[address] = before;
        continue;
      }
      const picture = profile.picture && smallUrl(profile.picture as Uint8Array<ArrayBuffer>);
      shown[address] = { profile, picture };
    }
    for (const [address, before] of Object.entries(this.shown)) {
      if (before.picture && shown[address]?.picture !== before.picture) URL.revokeObjectURL(before.picture);
    }
    this.shown = shown;
    for (const listener of this.listeners) listener();
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  snapshot = () => this.shown;
}

export function useProfile(profiles: Profiles, address: string | undefined): Shown | null {
  // Its own alone: a page may show thousands of people, and theirs come one
  // after another.
  return useSyncExternalStore(profiles.subscribe, () => (address && profiles.snapshot()[address]) || null);
}
