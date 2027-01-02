// Adding a server, and joining a community.

import { useEffect, useState, type FormEvent } from "react";
import { appServers } from "../appServers";
import { WorkerError } from "../client";
import { useInCall } from "../calls/live";
import { client } from "../session";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice, quietly, wordsOf } from "../ui/Notice";
import { INVITE_AGAIN_MS, isRefusedInvite, isToWait } from "../shared/refusal";
import { behindDoor, domainOf, isServer, originOf, parseInvite, parseServer, parseServerLink, serverName, suggesting, typedUrl } from "../shared/links";

interface Invite {
  host: string;
  code: string;
  door: string | null;
}

/// Joining the community here, or opening another server beside this one, from
/// a link someone sent.
export function AddServer({ waits, onClose }: { waits: string | null; onClose: () => void }) {
  const [link, setLink] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [invite, setInvite] = useState<Invite | null>(null);
  /// Another server's own address or link, which joins nothing.
  const [bare, setBare] = useState<{ server: string; link: string } | null>(null);
  const [asking, setAsking] = useState(false);
  if (invite && invite.host !== location.host) return <OtherServer invite={invite} onClose={onClose} />;
  if (invite) return <JoinDialog code={invite.code} waits={waits} onClose={onClose} />;
  async function next(event: FormEvent) {
    event.preventDefault();
    if (asking) return;
    setError(null);
    setBare(null);
    const own = parseServerLink(typedUrl(link));
    if (own && own.host !== location.host) {
      return setBare({ server: serverName(own.host), link: behindDoor(`${originOf(own.host)}/`, own.door) });
    }
    if (own) {
      // For a device that this private server shut out.
      const { leads, refused } = await client.request<{ leads: boolean; refused: boolean }>({ op: "door", door: own.door, wait: true });
      if (leads) onClose();
      else
        setError(
          refused
            ? `${serverName(own.host)} didn't let this device in with that link. Ask its owner for the newest one.`
            : `${serverName(own.host)} can't be reached right now. Check your connection, then try again.`,
        );
      return;
    }
    const parsed = parseInvite(typedUrl(link));
    if (!parsed) {
      const server = parseServer(link) ?? domainOf(link);
      if (server) {
        setAsking(true);
        const found = await isServer(server);
        setAsking(false);
        if (found === "yes") return setBare({ server, link: originOf(server) });
        if (found === "away") return setError(`${server} can't be reached right now. Check your connection, then try again.`);
        setError(
          `No Moose server answers at ${server}. To join a community, paste the invite link you were sent, like ${location.protocol}//chat.example/invite#…, also for a private server.${link.includes("@") ? " An e-mail address doesn't lead to one." : ""}`,
        );
        return;
      }
      setError(`That isn't an invite link. They look like ${location.protocol}//chat.example/invite#…`);
      return;
    }
    if (parsed.host === location.host && parsed.door) await client.request({ op: "door", door: parsed.door });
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
            {bare.server} is another server. To join a community there, you need an invite link from
            someone in it, like {originOf(bare.server)}/invite#…{" "}
            {appServers ? (
              <>
                If you have another account there,{" "}
                <button type="button" className="link" onClick={() => appServers!.show(bare.server)}>
                  sign in to it
                </button>
                .
              </>
            ) : (
              <>
                If you have another account there, sign in to it at{" "}
                <a href={bare.link} target="_blank" rel="noreferrer">
                  {bare.server}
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

/// An invite to a server this account isn't at. An account of its own is made
/// there, on that server's own page. Nothing is asked of it from here, as each
/// request names the server this page is of.
function OtherServer({ invite, onClose }: { invite: Invite; onClose: () => void }) {
  const inCall = useInCall();
  const domain = serverName(invite.host);
  const name = client.screen()?.home?.displayName ?? "";
  const plain = `${originOf(invite.host)}/invite#${invite.code}`;
  const link = suggesting(invite.door ? behindDoor(plain, invite.door) : plain, name);
  return (
    <Dialog title="An invite to another server" onClose={onClose}>
      <div className="stack">
        <p>
          <strong>{domain}</strong> is another server. You'll have an account of its own there, beside the one here.
        </p>
        <p className="muted">
          {domain} isn't told of this account.{name && ` Your name, ${name}, is filled in there, and you can change it.`}
          {appServers && inCall && " Opening it ends the call you're in."}
        </p>
        {!appServers && (
          <a className="to-app" href={link} target="_blank" rel="noopener noreferrer" data-autofocus>
            Open {domain} in a new tab
          </a>
        )}
        {appServers ? (
          <FormEnd action={`Open ${domain}`} onAction={() => appServers!.open(link)} onCancel={onClose} />
        ) : (
          <div className="actions">
            <button type="button" onClick={onClose}>
              Close
            </button>
          </div>
        )}
      </div>
    </Dialog>
  );
}

/// An invite's community, and joining it with this account. `waits` says why
/// the join isn't through yet, while it is tried again.
export function JoinDialog({
  code,
  waits,
  onJoin,
  onClose,
}: {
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
      .request<{ name: string; member_count: number }>({ op: "preview", inviteCode: code })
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
  useEffect(look, [code]);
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
      await client.request({ op: "join", inviteCode: code });
      onClose();
    } catch (e) {
      setWorking(false);
      setAgain((e as WorkerError).code === "JOIN_WAITED");
      setError((e as Error).message);
    }
  }
  function cancel() {
    if (working) quietly(client.request({ op: "cancelJoin" }));
    onClose();
  }
  return (
    <Dialog title={preview ? `Join ${preview.name}` : "Join a community"} onClose={cancel}>
      <div className="stack">
        {preview && (
          <p className="muted">
            {preview.name} is on <strong>{location.hostname}</strong> and has {preview.member_count}{" "}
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
