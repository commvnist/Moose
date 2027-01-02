// Invite links: making one, and those a community has, with who made
// each, who came by it and how to cancel it. The links of others aren't
// known here: the log holds only what tells a right code from a wrong one.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Client } from "./client";
import { dayOf, full, time } from "./shared/dates";
import { act, can, type Community } from "./community";
import { splitDoor } from "./shared/links";
import { useNamed } from "./memberGroups";
import { P } from "./shared/permissions";
import { listed } from "./Moderate";
import { ask } from "./ui/ask";
import { CopyButton, useCopy } from "./ui/Copy";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { LongList } from "./ui/LongList";
import { Notice, Told } from "./ui/Notice";
import type { Invite, Screen } from "./shared/protocol";
import { nameOf } from "./unnamed";

/// The community's invites as they are now, newest first; null until read.
function useInvites(client: Client, screen: Screen): Invite[] | null {
  const [invites, setInvites] = useState<Invite[] | null>(null);
  useEffect(() => {
    let current = true;
    void client.request<Invite[]>({ op: "invites" }).then(
      (list) => current && setInvites(list),
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [client, screen.view]);
  return invites;
}

const OVER: Record<Exclude<Invite["state"], "open">, string> = {
  cancelled: "Cancelled",
  banned: "Stopped: its maker is banned",
  removed: "Stopped: its maker was removed",
  used: "Used up",
  expired: "Expired",
};

/// Every link for whoever manages the community, one's own for others.
export function Invites({ client, screen, community }: { client: Client; screen: Screen; community: Community }) {
  const invites = useInvites(client, screen);
  const [over, setOver] = useState(false);
  const me = screen.view?.me;
  const all = can(community.permissions, P.manageServer);
  // An invite for one person is how a conversation's server lets them in,
  // not a link to hand out.
  const shown = invites?.filter((i) => !i.invitee && (all || i.maker === me)) ?? [];
  const open = shown.filter((i) => i.state === "open");
  const closed = shown.filter((i) => i.state !== "open");
  const members = useNamed(community.members);
  const names = useMemo(() => new Map(members.map((m) => [m.id, nameOf(m)])), [members]);
  const maker = useCallback((i: Invite) => (i.maker === me ? "you" : names.get(i.maker) || i.makerName || "someone who left"), [names, me]);
  const words = (i: Invite) => (i.maker === me ? "Your link" : `Link by ${maker(i)}`);
  const row = useCallback((i: Invite) => {
    const mine = i.maker === me;
    const by = maker(i);
    const uses = i.joined.length;
    return (
      <>
        <div className="row spread">
          <span>
            <strong dir="auto">{mine ? "Your link" : `Link by ${by}`}</strong>{" "}
            {i.made !== null && (
              <small className="muted" title={full(i.made)}>
                {time(i.made)}
              </small>
            )}
            <small className="muted line">
              {i.maxUses ? `${uses} of ${i.maxUses} uses` : uses === 1 ? "1 use" : `${uses} uses`}
              {" · "}
              {i.state !== "open" ? OVER[i.state] : i.expiresAt ? `expires ${time(i.expiresAt)}` : "doesn't expire"}
              {uses > 0 && ` · ${listed(i.joined.map((j) => j.name ?? "someone"))} came by it`}
            </small>
          </span>
          {i.state === "open" && (
            <button
              aria-label={`Cancel link by ${by}${i.made !== null ? `, ${time(i.made)}` : ""}`}
              onClick={async () => {
                const yes = await ask({
                  title: mine ? "Cancel your link?" : `Cancel the link by ${by}?`,
                  about: "Nobody can join by it from now on. Those who already did stay.",
                  act: "Cancel link",
                  keep: "Keep it",
                });
                if (yes) void act(client, { kind: "revokeInvite", invite: i.id });
              }}
            >
              Cancel link
            </button>
          )}
        </div>
        {i.state === "open" && i.revealing && (
          <Notice kind="warning" still>Members can read this link. Cancel it and make a new one.</Notice>
        )}
        {i.state === "open" && i.link && <CopyLink link={i.link} label={`Link by ${by}`} />}
      </>
    );
  }, [client, me, maker]);
  return (
    <div className="stack">
      <Told fresh notice={screen.notice} failures={screen.failures} />
      {invites === null ? (
        <p className="muted">Loading links…</p>
      ) : open.length === 0 ? (
        <p className="muted">No link lets anyone in now. Make one with “Invite people”.</p>
      ) : (
        <>
          <p className="muted">
            Anyone who has one of these links can join. A link can be copied only on the device that made it.
          </p>
          <LongList items={open} row={row} words={words} search="Search links" height={5} className="stack" list="links" />
        </>
      )}
      {closed.length > 0 && (
        <>
          <button type="button" className="link start" aria-expanded={over} onClick={() => setOver(!over)}>
            {over ? "Hide links that no longer work" : `Show links that no longer work (${closed.length})`}
          </button>
          {over && <LongList items={closed} row={row} words={words} search="Search links" height={4} className="stack" list="links" />}
        </>
      )}
    </div>
  );
}

const EXPIRY: [string, number][] = [
  ["1 hour", 1],
  ["1 day", 24],
  ["7 days", 7 * 24],
  ["Never", 0],
];
const USES: [string, number][] = [
  ["No limit", 0],
  ["1 use", 1],
  ["5 uses", 5],
  ["10 uses", 10],
  ["25 uses", 25],
  ["100 uses", 100],
];

/// How long the link offered first works, in hours.
const OFFERED_HOURS = 7 * 24;
/// One made here is offered again while nearly all of that is left, so that
/// opening the dialog twice in a day doesn't make two.
const STILL_NEW_SECONDS = 6 * 24 * 3600;

/// A link of one's own that ends after 7 days: one made here lately, or a
/// new one.
async function offered(client: Client, view: Screen["view"]): Promise<{ link: string; until: number }> {
  const now = Math.floor(Date.now() / 1000);
  const invites = await client.request<Invite[]>({ op: "invites" });
  // One from before the names' key changed wouldn't show newcomers the names.
  const names = view?.community?.namesKey ?? "";
  const has = invites.find(
    (i) =>
      i.link?.includes(names) && i.maker === view?.me && i.state === "open" && !i.revealing && !i.invitee && !i.maxUses &&
      i.expiresAt > now + STILL_NEW_SECONDS && i.expiresAt <= now + OFFERED_HOURS * 3600,
  );
  if (has) return { link: has.link!, until: has.expiresAt };
  const link = await client.request<string>({ op: "createInvite", hours: OFFERED_HOURS, maxUses: 0 });
  return { link, until: now + OFFERED_HOURS * 3600 };
}

/// Offers a link that ends after 7 days at once. Under Options, a link with
/// another end or a set number of joins, and `standing`, the link the
/// community was founded with, which doesn't lapse.
export function InviteDialog({
  client,
  screen,
  standing: founding,
  onClose,
}: {
  client: Client;
  screen: Screen;
  standing: string | null;
  onClose: () => void;
}) {
  const [first, setFirst] = useState<{ link: string; until: number } | null>(null);
  const [firstError, setFirstError] = useState<string | null>(null);
  const [options, setOptions] = useState(false);
  const [hours, setHours] = useState(OFFERED_HOURS);
  const [uses, setUses] = useState(0);
  // The link, and the failures counted when it was made: a later failure
  // may be the server refusing it, so the link is no longer offered.
  const [made, setMade] = useState<{ link: string; failures: number } | null>(null);
  const shown = made && made.failures === screen.failures ? made.link : null;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Not offered once it no longer works, as when it was cancelled.
  const works = useInvites(client, screen)?.find((i) => i.link === founding)?.state ?? "open";
  const standing = works === "open" ? founding : null;
  const asked = useRef(false);
  function offer() {
    asked.current = true;
    setFirst(null);
    setFirstError(null);
    void offered(client, screen.view).then(setFirst, (e: Error) => setFirstError(e.message));
  }
  useEffect(() => {
    if (!asked.current) offer();
  }, []);
  async function make() {
    setBusy(true);
    setError(null);
    try {
      const link = await client.request<string>({ op: "createInvite", hours, maxUses: uses });
      setMade({ link, failures: screen.failures });
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog title="Invite people" onClose={onClose}>
      <div className="stack">
        {first ? (
          <>
            <p className="muted">Send this link to people you want in the community. It works until {dayOf(first.until)}.</p>
            <CopyLink link={first.link} label="Community invite link" main={!shown} />
          </>
        ) : firstError ? (
          <>
            {firstError !== screen.notice && <Notice kind="error">{firstError}</Notice>}
            <button type="button" onClick={offer}>
              Try again
            </button>
          </>
        ) : (
          <p className="muted">Making a link…</p>
        )}
        {/* Not before the link: that comes over it, and a press as it moved would be lost. */}
        {(first || firstError || options) && (
          <button type="button" className="link start" aria-expanded={options} onClick={() => setOptions(!options)}>
            Options
          </button>
        )}
        {options && standing && (
          <section className="stack">
            <h3 className="dialog-section">A link that doesn't expire</h3>
            <p className="muted">
              Anyone who gets hold of it can join, until you cancel it in the community settings, under Invites.
            </p>
            <CopyLink link={standing} label="Link that doesn't expire" />
          </section>
        )}
        {options && (
          <section className="stack">
            <h3 className="dialog-section">A link of your choice</h3>
            <div className="field-pair">
              <label>
                <span>Expires after</span>
                <select value={hours} onChange={(e) => setHours(Number(e.target.value))}>
                  {EXPIRY.map(([text, h]) => (
                    <option key={h} value={h}>
                      {text}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                <span>Can be used</span>
                <select value={uses} onChange={(e) => setUses(Number(e.target.value))}>
                  {USES.map(([text, n]) => (
                    <option key={n} value={n}>
                      {text}
                    </option>
                  ))}
                </select>
              </label>
            </div>
            {error && error !== screen.notice && <Notice kind="error">{error}</Notice>}
            {shown && <CopyLink link={shown} label="Invite link" main />}
            <FormEnd action="Create link" busy={busy && "Making a link…"} quiet onAction={() => void make()} />
          </section>
        )}
        <Told fresh notice={screen.notice} failures={screen.failures} />
      </div>
    </Dialog>
  );
}

/// `main` marks the link the dialog was opened for, so its button is the
/// dialog's main one.
export function CopyLink({ link, label, main = false, onCopied }: { link: string; label: string; main?: boolean; onCopied?: () => void }) {
  const copying = useCopy(link, "link");
  const { copied } = copying;
  useEffect(() => {
    if (copied) onCopied?.();
  }, [copied]);
  return (
    <>
      <div className="row">
        <input readOnly value={link} aria-label={label} onFocus={(e) => e.target.select()} />
        <CopyButton copying={copying} className={main ? "primary" : undefined} />
      </div>
      {copying.failure}
      {splitDoor(link).door && (
        <p className="muted">This link also opens the server. Share it only with people you want to know about it.</p>
      )}
    </>
  );
}
