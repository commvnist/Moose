// The audit log: who did what, to what, why and for how long.

import { Fragment, useEffect, useState } from "react";
import { Client } from "./client";
import { full, time } from "./dates";
import { RemoveDialog } from "./Moderate";
import { P, PERMISSIONS } from "./permissions";
import { Notice } from "./ui/Notice";
import { can, type Community } from "./Manage";
import type { AuditKind, AuditLine, AuditPage, AuditPart, Screen } from "./protocol";

const PAGE = 50;

const KINDS: [AuditKind | "", string][] = [
  ["", "All but devices"],
  ["people", "People"],
  ["channels", "Channels"],
  ["roles", "Roles"],
  ["messages", "Messages"],
  ["community", "Community, bots and webhooks"],
  ["devices", "Devices and keys"],
];

/// A length of time in its largest whole unit: "1 hour", "7 days".
export function lasting(seconds: number): string {
  const units: [string, number][] = [
    ["day", 86400],
    ["hour", 3600],
    ["minute", 60],
  ];
  for (const [unit, size] of units) {
    // A clock a few seconds off doesn't make an hour 59 minutes.
    const n = Math.round((seconds / size) * 10) / 10;
    if (n >= 1) return `${Math.round(n)} ${unit}${Math.round(n) === 1 ? "" : "s"}`;
  }
  return `${seconds} second${seconds === 1 ? "" : "s"}`;
}

function permissionNames(bits: number): string {
  const names = PERMISSIONS.filter((p) => (BigInt(bits) & p.bit) !== 0n).map((p) => `“${p.name}”`);
  if (names.length === 0) return "what no longer does anything";
  return names.length < 2 ? names.join() : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

export function Audit({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const [page, setPage] = useState<AuditPage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [person, setPerson] = useState("");
  const [kind, setKind] = useState<AuditKind | "">("");
  const [limit, setLimit] = useState(PAGE);
  const [cleaning, setCleaning] = useState<{ id: string; name: string } | null>(null);
  const removes = can(community.permissions, P.kickMembers) || can(community.permissions, P.banMembers);
  // Read again whenever the community changes while the log is open.
  useEffect(() => {
    let current = true;
    client.request<AuditPage>({ op: "audit", person: person || undefined, kind: kind || undefined, limit }).then(
      (p) => current && setPage(p),
      (e: Error) => current && setError(e.message),
    );
    return () => {
      current = false;
    };
  }, [client, community, person, kind, limit]);

  const who = (id: string, name: string | null) => {
    const m = community.members.find((x) => x.id === id);
    return (
      <strong dir="auto" title={m?.address}>
        {m ? m.nickname || m.name : (name ?? `someone (${id.slice(0, 8)})`)}
      </strong>
    );
  };
  const part = (p: AuditPart) => {
    if (typeof p === "string") return p;
    if ("name" in p && !("member" in p)) return <strong dir="auto">{p.name}</strong>;
    if ("member" in p) return who(p.member, p.name);
    if ("permissions" in p) return permissionNames(p.permissions);
    if ("until" in p) return <span title={full(p.until)}>{time(p.until)}</span>;
    return lasting(p.seconds);
  };
  const line = (e: AuditLine) => (
    <li key={e.sequence}>
      <p>
        {who(e.author, e.authorName)}{" "}
        {e.parts.map((p, i) => (
          <Fragment key={i}>{part(p)}</Fragment>
        ))}
      </p>
      {e.reason && (
        <p className="muted">
          Reason: <span dir="auto">{e.reason}</span>
        </p>
      )}
      <time className="muted" dateTime={new Date(e.time * 1000).toISOString()} title={full(e.time)}>
        {time(e.time)}
      </time>
      {removes && e.removed && !community.members.some((m) => m.id === e.removed) && cleanUp(e.removed, e.parts)}
    </li>
  );
  const cleanUp = (id: string, parts: AuditPart[]) => {
    const named = parts.find((p) => typeof p !== "string" && "member" in p && p.member === id) as { name: string | null } | undefined;
    const name = named?.name ?? id.slice(0, 8);
    return (
      <button type="button" className="link" aria-label={`Clean up after ${name}`} onClick={() => setCleaning({ id, name })}>
        Clean up…
      </button>
    );
  };

  return (
    <div className="stack">
      <div className="field-pair">
        <label>
          <span>Person</span>
          <select
            value={person}
            onChange={(e) => {
              setPerson(e.target.value);
              setLimit(PAGE);
            }}
          >
            <option value="">Everyone</option>
            {[...community.members.map((m) => ({ id: m.id, name: m.nickname || m.name })), ...community.bans.map((b) => ({ id: b.id, name: `${b.name ?? "Someone"} (banned)` }))]
              .sort((a, b) => a.name.localeCompare(b.name))
              .map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name}
                </option>
              ))}
          </select>
        </label>
        <label>
          <span>What</span>
          <select
            value={kind}
            onChange={(e) => {
              setKind(e.target.value as AuditKind | "");
              setLimit(PAGE);
            }}
          >
            {KINDS.map(([value, name]) => (
              <option key={value} value={value}>
                {name}
              </option>
            ))}
          </select>
        </label>
      </div>
      {cleaning && (
        <RemoveDialog client={client} screen={screen} community={community} member={cleaning} name={cleaning.name} onClose={() => setCleaning(null)} />
      )}
      {error && <Notice kind="error">{error}</Notice>}
      {!page ? (
        !error && <p className="muted">Loading…</p>
      ) : page.entries.length === 0 ? (
        <p className="muted">Nothing like that has happened here.</p>
      ) : (
        <>
          <ol className="audit plain" aria-label="Audit log">
            {page.entries.map(line)}
          </ol>
          {page.more && (
            <button type="button" onClick={() => setLimit(limit + 2 * PAGE)}>
              Show older entries
            </button>
          )}
        </>
      )}
    </div>
  );
}
