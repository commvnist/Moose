// The members of a community in the groups their list shows: those online
// under their highest role that stands apart, then the others online, then
// those offline, each by name. A community may have thousands, and somebody
// comes online all the time: only what that changes is looked at again.

import { useMemo } from "react";
import { same } from "./shared/changes";
import type { Channel, Member, Role } from "./shared/protocol";
import { newStood, put, putIn, runAt, runsOf, type RunOf, type Stood } from "./ui/runs";
import { shownName } from "./shared/names";

export interface MemberGroup {
  key: string;
  title: string;
  role?: Role;
  count: number;
  runs: RunOf<Member>[];
}

export interface Listed {
  members: Member[];
  roles: Role[];
  /// Who sees the channel, where not everybody does.
  viewers: Channel["viewers"] | undefined;
  here: (m: Member) => boolean;
}

/// More changes at once than this are quicker looked at all anew.
const FEW = 40;

/// By name, as people read names; one for all, since making one takes long.
const names = new Intl.Collator();
const byName = (a: Member, b: Member) => Number(b.owner) - Number(a.owner) || names.compare(shownName(a), shownName(b));
const idOf = (m: Member) => m.id;

export class Grouped {
  private last: Listed | null = null;
  private groups: MemberGroup[] = [];
  private hoisted: Role[] = [];
  private seeing: Set<string> | null = null;
  private stood = new Map<string, Stood>();

  /// The groups that have anyone. One that nothing changed in is the same
  /// object as before, and so is a run, but for where it begins.
  of(now: Listed): MemberGroup[] {
    const changed = this.changed(now);
    if (!changed) this.anew(now);
    else for (const [was, m] of changed) this.move(was, m, now);
    this.last = now;
    return this.groups.filter((g) => g.count > 0);
  }

  /// Who changed since the last time, as they were and are; null where that is
  /// more than a few members, or others.
  private changed(now: Listed): [Member, Member][] | null {
    const { last } = this;
    if (!last || last.roles !== now.roles || last.viewers !== now.viewers || last.here !== now.here || last.members.length !== now.members.length) return null;
    const out: [Member, Member][] = [];
    for (let i = 0; i < now.members.length; i++) {
      const was = last.members[i];
      const m = now.members[i];
      if (was === m) continue;
      if (was.id !== m.id || out.length === FEW) return null;
      out.push([was, m]);
    }
    return out;
  }

  private groupOf(m: Member, here: Listed["here"]): number {
    if (!here(m)) return this.groups.length - 1;
    const top = this.hoisted.findIndex((r) => m.roles.includes(r.id));
    return top >= 0 ? top : this.groups.length - 2;
  }

  private anew({ members, roles, viewers, here }: Listed) {
    this.seeing = viewers ? new Set(viewers) : null;
    this.hoisted = roles.filter((r) => r.hoist && !r.everyone);
    this.groups = [
      ...this.hoisted.map((role) => ({ key: `r${role.id}`, title: role.name, role, count: 0, runs: [] })),
      { key: "online", title: "Online", count: 0, runs: [] },
      { key: "offline", title: "Offline", count: 0, runs: [] },
    ];
    const lists: Member[][] = this.groups.map(() => []);
    for (const m of members) if (!this.seeing || this.seeing.has(m.id)) lists[this.groupOf(m, here)].push(m);
    this.groups.forEach((g, i) => {
      g.count = lists[i].length;
      g.runs = runsOf(lists[i].sort(byName), idOf, this.stoodIn(g.key));
    });
  }

  private stoodIn(key: string): Stood {
    let stood = this.stood.get(key);
    if (!stood) this.stood.set(key, (stood = newStood()));
    return stood;
  }

  private move(was: Member, m: Member, { here }: Listed) {
    if (this.seeing && !this.seeing.has(m.id)) return;
    const from = this.groupOf(was, here);
    const to = this.groupOf(m, here);
    const at = this.placeOf(this.groups[from], was, true);
    if (from === to && byName(was, m) === 0) return this.set(from, 0, put(this.groups[from].runs, at, m));
    this.set(from, -1, put(this.groups[from].runs, at));
    const g = this.groups[to];
    this.set(to, 1, putIn(g.runs, this.placeOf(g, m), m, idOf, this.stoodIn(g.key)));
  }

  private set(i: number, more: number, runs: RunOf<Member>[]) {
    this.groups[i] = { ...this.groups[i], count: this.groups[i].count + more, runs };
  }

  /// Where `m` stands in `g`, or would, after all of the same name.
  private placeOf(g: MemberGroup, m: Member, stands = false): number {
    const at = (i: number) => {
      const run = g.runs[runAt(g.runs, i)];
      return run.items[i - run.from];
    };
    let low = 0;
    for (let high = g.count; low < high; ) {
      const middle = (low + high) >> 1;
      const order = byName(at(middle), m);
      if (order < 0 || (order === 0 && !stands)) low = middle + 1;
      else high = middle;
    }
    if (stands) while (at(low).id !== m.id) low++;
    return low;
  }
}

/// `members`, the same list for as long as nobody came, went or changed but
/// for being online and what they say of it: for what doesn't mind that.
export class Named {
  // Compared with those seen last, not with the list given out: everyone who
  // came online since that was made would be looked at each time.
  private seen: Member[] = [];
  private given: Member[] = [];
  of(members: Member[]): Member[] {
    const { seen } = this;
    const alike = (m: Member, i: number) => m === seen[i] || same({ ...m, online: seen[i].online, status: seen[i].status }, seen[i]);
    if (members.length !== seen.length || !members.every(alike)) this.given = members;
    this.seen = members;
    return this.given;
  }
}

export function useNamed(members: Member[]): Member[] {
  const named = useMemo(() => new Named(), []);
  return useMemo(() => named.of(members), [named, members]);
}
