// Adding a server, and joining a community.

import { useEffect, useState, type FormEvent } from "react";
import { appServers } from "../appServers";
import { WorkerError } from "../client";
import { client } from "../session";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice, quietly, wordsOf } from "../ui/Notice";
import { INVITE_AGAIN_MS, isRefusedInvite, isToWait } from "../shared/refusal";
import { domainOf, isServer, originOf, parseInvite, parseServer, parseServerLink, serverName, typedUrl } from "../shared/links";

/// Joining a server from an invite link someone sent.
export function AddServer({ waits, onClose }: { waits: string | null; onClose: () => void }) {
  const [link, setLink] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [invite, setInvite] = useState<{ host: string; code: string } | null>(null);
  /// A server's bare address, which joins nothing.
  const [bare, setBare] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  if (invite) return <JoinDialog host={invite.host} code={invite.code} waits={waits} onClose={onClose} />;
  async function next(event: FormEvent) {
    event.preventDefault();
    if (asking) return;
    setError(null);
    setBare(null);
    const own = parseServerLink(typedUrl(link));
    if (own) {
      // A private server's link: for one the account is on that shut it out.
      const { leads, known, refused } = await client.request<{ leads: boolean; known: boolean; refused: boolean }>({ op: "door", ...own, wait: true });
      if (leads && known) onClose();
      else
        setError(
          leads
            ? `That link opens ${serverName(own.host)}. To join a community there, you need an invite link. You can now add friends there by their address.`
            : refused
              ? `${serverName(own.host)} didn't let this device in with that link. Ask its owner for the newest one.`
              : `${serverName(own.host)} can't be reached right now. Check your connection, then try again.`,
        );
      return;
    }
    const parsed = parseInvite(typedUrl(link));
    if (parsed?.door) await client.request({ op: "door", host: parsed.host, door: parsed.door });
    if (!parsed) {
      const server = parseServer(link) ?? domainOf(link);
      if (server) {
        setAsking(true);
        const found = await isServer(server);
        setAsking(false);
        if (found === "yes") return setBare(server);
        if (found === "away") return setError(`${server} can't be reached right now. Check your connection, then try again.`);
        setError(
          `No Moose server answers at ${server}. To join a community, paste the invite link you were sent, like ${location.protocol}//chat.example/invite#…, also for a private server.${link.includes("@") ? " An e-mail address doesn't lead to one." : ""}`,
        );
        return;
      }
      setError(`That isn't an invite link. They look like ${location.protocol}//chat.example/invite#…`);
      return;
    }
    setInvite(parsed);
  }
  return (
    <Dialog title="Add a server" onClose={onClose}>
      <form onSubmit={(e) => void next(e).catch((e: unknown) => setError(wordsOf(e)))} className="stack">
        <label>
          <span>Invite link</span>
          <input value={link} onChange={(e) => setLink(e.target.value)} placeholder="Paste the link you were sent" autoFocus data-autofocus />
        </label>
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        {bare && (
          <Notice kind="info">
            {bare} is a server's address. To join a community there with the account you have, you need an invite link from
            someone in it, like {originOf(bare)}/invite#…{" "}
            {appServers ? (
              <>
                If you have another account there,{" "}
                <button type="button" className="link" onClick={() => appServers!.show(bare)}>
                  sign in to it
                </button>
                .
              </>
            ) : (
              <>
                If you have another account there, sign in to it at{" "}
                <a href={originOf(bare)} target="_blank" rel="noreferrer">
                  {bare}
                </a>
                .
              </>
            )}
          </Notice>
        )}
        <FormEnd action="Continue" busy={asking && "Looking for it…"} disabled={!link.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// An invite's community, and joining it with this account. `waits` says why
/// the join isn't through yet, while it is tried again.
export function JoinDialog({
  host,
  code,
  waits,
  onJoin,
  onClose,
}: {
  host: string;
  code: string;
  waits: string | null;
  onJoin?: () => void;
  onClose: () => void;
}) {
  const [preview, setPreview] = useState<{ name: string; member_count: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const [again, setAgain] = useState(false);
  const [looking, setLooking] = useState(false);
  const [toWait, setToWait] = useState<Error | null>(null);
  function look() {
    setLooking(true);
    client
      .request<{ name: string; member_count: number }>({ op: "preview", inviteCode: code, host })
      .then(
        (p) => {
          setError(null);
          setToWait(null);
          setPreview(p);
        },
        (e: Error) => {
          setAgain(!isRefusedInvite(e));
          setToWait(isToWait(e) ? e : null);
          setError(e.message);
        },
      )
      .finally(() => setLooking(false));
  }
  useEffect(look, [host, code]);
  useEffect(() => {
    if (!toWait) return;
    const timer = setTimeout(look, INVITE_AGAIN_MS);
    return () => clearTimeout(timer);
  }, [toWait]);
  async function join() {
    onJoin?.();
    setWorking(true);
    setError(null);
    try {
      await client.request({ op: "join", host, inviteCode: code });
      onClose();
    } catch (e) {
      setWorking(false);
      setAgain((e as WorkerError).code === "JOIN_WAITED");
      setError((e as Error).message);
    }
  }
  function cancel() {
    if (working) quietly(client.request({ op: "cancelJoin", host, inviteCode: code }));
    onClose();
  }
  return (
    <Dialog title={preview ? `Join ${preview.name}` : "Join a server"} onClose={cancel}>
      <div className="stack">
        {preview && (
          <p className="muted">
            {preview.name} is on <strong>{serverName(host)}</strong> and has {preview.member_count}{" "}
            {preview.member_count === 1 ? "member" : "members"}. You'll join with the account you have; your messages there are
            end-to-end encrypted.
          </p>
        )}
        {!preview && !error && <p className="muted">Looking up the invite…</p>}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        {working && waits && <Notice kind="info">{waits}</Notice>}
        <FormEnd
          action={error && again ? "Try again" : preview ? `Join ${preview.name}` : "Join"}
          busy={working ? "Joining…" : looking && again && "Trying…"}
          disabled={!preview && !again}
          onAction={() => (preview ? void join() : look())}
          onCancel={cancel}
          stops
        />
      </div>
    </Dialog>
  );
}
