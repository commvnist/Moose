// Searching the messages this device keeps: what it found, how far it
// looked, and where else to look.

import { Fragment, memo, useEffect, useMemo, useRef, useState } from "react";
import { iso, time } from "./shared/dates";
import { fileName } from "./shared/clean";
import type { FoundMessage, SearchReply } from "./shared/protocol";
import { excerpt, terms } from "./shared/search";
import { client } from "./session";
import { Dialog } from "./ui/Dialog";
import { Notice } from "./ui/Notice";

/// How long a search waits for typing to pause before it runs.
const SEARCH_PAUSE_MS = 250;
/// Matches listed at first, and when more are asked for.
const FEW = 50;
const MANY = 300;

/// Searches the community shown, or conversation `conversation`, named
/// `scope`, and hands the match picked to `onPick`.
export function SearchDialog({
  scope,
  conversation,
  onPick,
  onClose,
}: {
  scope: string;
  conversation?: string;
  onPick: (hit: FoundMessage) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState("");
  const [everywhere, setEverywhere] = useState(false);
  const [limit, setLimit] = useState(FEW);
  const [result, setResult] = useState<SearchReply | null | undefined>(undefined);
  const [searched, setSearched] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(0);
  const typed = useRef("");

  useEffect(() => {
    const wanted = query.trim();
    const run = ++latest.current;
    setError(null);
    if (terms(wanted).length === 0) {
      typed.current = "";
      setResult(undefined);
      setSearched("");
      setBusy(false);
      return;
    }
    setBusy(true);
    // Only typing is waited for: a button's search starts at once.
    const pause = typed.current === wanted ? 0 : SEARCH_PAUSE_MS;
    const timer = setTimeout(() => {
      typed.current = wanted;
      client.request<SearchReply | null>({ op: "search", query: wanted, conversation, everywhere, limit }).then(
        (value) => {
          if (run !== latest.current) return;
          setResult(value);
          setSearched(wanted);
          setBusy(false);
        },
        (e: unknown) => {
          if (run !== latest.current) return;
          setError(e instanceof Error ? e.message : String(e));
          setBusy(false);
        },
      );
    }, pause);
    return () => clearTimeout(timer);
  }, [query, conversation, everywhere, limit]);

  // One that disappears or is deleted meanwhile goes from what was found.
  useEffect(
    () =>
      client.onNotice((n) => {
        if (n.type !== "unnotify") return;
        setResult((was) => was && { ...was, hits: was.hits.filter((h) => h.pending || h.where !== n.place || h.id !== n.message) });
      }),
    [client],
  );

  const marked = useMemo(() => terms(searched), [searched]);
  return (
    <Dialog title={everywhere ? "Search all your places" : `Search ${scope}`} onClose={onClose} wide>
      <form className="search" role="search" onSubmit={(e) => e.preventDefault()}>
        <label>
          Search messages
          <input
            type="search"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setLimit(FEW);
            }}
            autoFocus
            data-autofocus
            autoComplete="off"
            maxLength={200}
          />
        </label>
      </form>
      <div className="search-status" role="status">
        {error ? null : busy ? "Searching…" : status(result, everywhere)}
      </div>
      {error && <Notice kind="error">{error}</Notice>}
      {result && result.hits.length > 0 && (
        <ul className="search-results" aria-label="Matches" aria-busy={busy}>
          {result.hits.map((hit) => {
            // In a conversation of two, the sender may say it already.
            const place = everywhere && hit.place !== hit.name && hit.place;
            const from = [hit.channelName && `#${hit.channelName}`, place].filter(Boolean).join(" · ");
            return (
              <li key={hit.pending ? hit.pending.key : `${hit.where}:${hit.channel}:${hit.id}`}>
                <button type="button" className="search-hit" onClick={() => onPick(hit)}>
                  <span className="meta">
                    <strong>{hit.relayed ?? hit.name}</strong>
                    {hit.relayed && <small className="muted">relayed by {hit.name}</small>}
                    {from && <span className="muted">{from}</span>}
                    <time className="muted" dateTime={iso(hit.serverTime)}>
                      {time(hit.serverTime)}
                    </time>
                    {hit.pending && <small className="muted">{hit.pending.failed ? "Not sent" : "Sending…"}</small>}
                  </span>
                  {hit.title && (
                    <strong dir="auto">
                      <Marked text={hit.title} terms={marked} />
                    </strong>
                  )}
                  {hit.text && <Marked text={hit.text} terms={marked} />}
                  {hit.files.map((name, i) => (
                    <span key={i} className="file-name muted">
                      <Marked text={fileName(name)} terms={marked} />
                    </span>
                  ))}
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {result && (
        <div className="search-further">
          {result.capped && limit < MANY && (
            <button type="button" disabled={busy} onClick={() => setLimit(MANY)}>
              Show more matches
            </button>
          )}
          <button type="button" disabled={busy} onClick={() => setEverywhere(!everywhere)}>
            {everywhere ? `Only ${scope}` : "Look in all your places"}
          </button>
        </div>
      )}
    </Dialog>
  );
}

/// What was found, and how far the search could look.
function status(result: SearchReply | null | undefined, everywhere: boolean): string {
  if (result === undefined) return "Finds messages this device has kept, by the words they start with.";
  if (result === null) return "This device doesn't keep messages, so there is nothing to search.";
  const { hits, capped, partial, since, others } = result;
  const where = everywhere ? "in all your places" : "here";
  // Never ends a sentence: in some languages a time of day ends in a dot.
  const reach = since !== null && `${where} since ${time(since)}, as far back as this device keeps messages.`;
  const found = capped ? `The newest ${hits.length} matches` : hits.length === 1 ? "1 match" : `${hits.length} matches`;
  return [
    hits.length === 0
      ? reach ? `Nothing found ${reach}` : `This device keeps no messages ${where} yet.`
      : // Only one's own messages still on their way, before any is kept.
        reach ? `${found} ${reach}` : `${found} ${where}, among your messages still being sent.`,
    capped && hits.length >= MANY && "Add words to narrow it down.",
    partial && "Older messages are still being added to search, so some may be missing.",
    others && "Another of your devices may keep older ones.",
  ]
    .filter(Boolean)
    .join(" ");
}

/// `text` around what was found, with each word that begins with one of `terms`
/// marked.
const Marked = memo(function Marked({ text, terms }: { text: string; terms: string[] }) {
  return (
    <span className="search-text">
      {excerpt(text, terms).map((s, i) => (s.marked ? <mark key={i}>{s.text}</mark> : <Fragment key={i}>{s.text}</Fragment>))}
    </span>
  );
});
