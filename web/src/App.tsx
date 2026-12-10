import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { Client, WorkerError } from "./client";
import { Cancelled, NoPrf, makePasskey, passkeysLikely } from "./passkey";
import {
  CategorySettings,
  ChannelSettings,
  CommunitySettings,
  CreateCategory,
  CreateChannel,
  Dialog,
  InviteDialog,
  MemberCard,
  P,
  act,
  can,
  colorOf,
  mayManage,
  type Community,
} from "./Manage";
import { domainOf, joinLink, parseHost, parseInvite, serverName } from "./links";
import type { Admission, Channel, ChatMessage, Member, Screen, ServerTab } from "./protocol";

const client = new Client();

type Route =
  | { page: "claim"; token: string }
  | { page: "invite"; code: string }
  | { page: "join"; host: string; code: string }
  | { page: "home" };

function route(): Route {
  const fragment = location.hash.slice(1);
  if (location.pathname === "/claim" && fragment) return { page: "claim", token: fragment };
  if (location.pathname === "/invite" && fragment) return { page: "invite", code: fragment };
  const host = parseHost(new URLSearchParams(location.search).get("server") ?? "");
  if (location.pathname === "/join" && fragment && host) return { page: "join", host, code: fragment };
  return { page: "home" };
}

/// Leaves a link's secret out of the address bar and history once it has
/// done its job.
function forgetLink() {
  history.replaceState(null, "", "/");
}

export function App() {
  const [account, setAccount] = useState<boolean | null>(null);
  const [screen, setScreen] = useState<Screen | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const here = useMemo(route, []);

  useEffect(() => {
    const stop = client.onScreen(setScreen);
    client
      .request<{ account: boolean }>({ op: "init" })
      .then((r) => setAccount(r.account))
      .catch((e: Error) => setFailure(e.message));
    return stop;
  }, []);

  if (failure) {
    return (
      <Centered>
        <h1>Something went wrong</h1>
        <p className="muted">{failure}</p>
        <button className="primary" onClick={() => location.reload()}>
          Reload
        </button>
      </Centered>
    );
  }
  if (account === null) {
    return (
      <Centered>
        <p className="muted">Loading…</p>
      </Centered>
    );
  }
  if (account && screen) return <Shell screen={screen} join={here.page === "join" ? here : null} />;
  if (here.page === "join") {
    return (
      <Centered>
        <Logo />
        <h1>Your account isn't on this browser</h1>
        <p className="muted">
          Open the invite link on the device where you use ComVOIP, and join from there.
        </p>
      </Centered>
    );
  }
  if (here.page === "claim" || here.page === "invite") {
    return (
      <Onboarding
        route={here}
        onDone={() => {
          forgetLink();
          setAccount(true);
        }}
      />
    );
  }
  return (
    <Centered>
      <Logo />
      <h1>Welcome to ComVOIP</h1>
      <p className="muted">
        Private chat and calls for your community. To join, open the invite link someone sent you.
      </p>
    </Centered>
  );
}

function Centered({ children }: { children: React.ReactNode }) {
  return (
    <main className="centered">
      <div className="card">{children}</div>
    </main>
  );
}

function Logo() {
  return (
    <div className="logo" aria-hidden="true">
      <svg viewBox="0 0 48 48" width="48" height="48">
        <rect x="2" y="2" width="44" height="44" rx="14" className="logo-bg" />
        <path d="M14 18h20a4 4 0 0 1 4 4v8a4 4 0 0 1-4 4H22l-6 5v-5h-2a4 4 0 0 1-4-4v-8a4 4 0 0 1 4-4z" className="logo-fg" />
      </svg>
    </div>
  );
}

// -- Onboarding ---------------------------------------------------------------

type Stage =
  | { step: "form" }
  | { step: "passkey" }
  | { step: "working" }
  | { step: "password"; reason: string };

function Onboarding({ route, onDone }: { route: Route & { page: "claim" | "invite" }; onDone: () => void }) {
  const founding = route.page === "claim";
  const admission: Admission = founding ? { claimToken: route.token } : { inviteCode: route.code };
  const [preview, setPreview] = useState<{ name: string; member_count: number } | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [displayName, setDisplayName] = useState("");
  const [communityName, setCommunityName] = useState("");
  const [password, setPassword] = useState("");
  const [stage, setStage] = useState<Stage>({ step: "form" });
  const [error, setError] = useState<string | null>(null);
  const [usePassword, setUsePassword] = useState(false);

  useEffect(() => {
    if (route.page === "invite") {
      client
        .request<{ name: string; member_count: number }>({ op: "preview", inviteCode: route.code })
        .then(setPreview)
        .catch((e: Error) => setPreviewError(e.message));
    }
    passkeysLikely().then((likely) => setUsePassword(!likely));
  }, [route]);

  const name = displayName.trim();
  const community = communityName.trim();
  const ready = name.length > 0 && (!founding || community.length > 0);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!ready) return;
    setError(null);
    const extra = founding ? { communityName: community } : {};
    if (usePassword || stage.step === "password") {
      if (password.length < 8) {
        setError("Use at least 8 characters.");
        return;
      }
      setStage({ step: "working" });
      try {
        await client.request({ op: "passwordRegister", displayName: name, admission, password, ...extra });
        onDone();
      } catch (e) {
        setStage({ step: "password", reason: "" });
        setError((e as Error).message);
      }
      return;
    }
    try {
      setStage({ step: "working" });
      const options = await client.request<Parameters<typeof makePasskey>[0]>({
        op: "passkeyStart",
        displayName: name,
        admission,
        ...extra,
      });
      setStage({ step: "passkey" });
      const made = await makePasskey(options);
      setStage({ step: "working" });
      await client.request({ op: "passkeyFinish", ...made });
      onDone();
    } catch (e) {
      if (e instanceof NoPrf) {
        setUsePassword(true);
        setStage({ step: "password", reason: "Your browser's passkeys can't protect an encrypted account here." });
      } else if (e instanceof Cancelled) {
        setStage({ step: "form" });
        setError("The passkey prompt was closed. Try again, or use a password instead.");
      } else {
        setStage({ step: "form" });
        setError(e instanceof WorkerError || e instanceof Error ? e.message : String(e));
      }
    }
  }

  if (previewError) {
    return (
      <Centered>
        <Logo />
        <h1>This invite doesn't work</h1>
        <p className="muted">{previewError}</p>
        <p className="muted">Ask whoever sent it for a new link.</p>
      </Centered>
    );
  }

  const busy = stage.step === "working" || stage.step === "passkey";
  const passwordMode = usePassword || stage.step === "password";
  return (
    <Centered>
      <Logo />
      {founding ? (
        <>
          <h1>Set up your community</h1>
          <p className="muted">Name it and say who you are. You can change both later.</p>
        </>
      ) : (
        <>
          <p className="eyebrow">You're invited to join</p>
          <h1>{preview ? preview.name : "…"}</h1>
          {preview && (
            <p className="muted">
              {preview.member_count} {preview.member_count === 1 ? "member" : "members"}
            </p>
          )}
        </>
      )}
      <form onSubmit={submit} className="stack">
        {founding && (
          <label>
            <span>Community name</span>
            <input
              value={communityName}
              onChange={(e) => setCommunityName(e.target.value)}
              placeholder="e.g. Book club"
              maxLength={100}
              disabled={busy}
              autoFocus
            />
          </label>
        )}
        <label>
          <span>What should people call you?</span>
          <input
            value={displayName}
            onChange={(e) => setDisplayName(e.target.value)}
            placeholder="Your name"
            maxLength={64}
            disabled={busy}
            autoFocus={!founding}
            autoComplete="nickname"
          />
        </label>
        {passwordMode && (
          <label>
            <span>Choose a password</span>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="At least 8 characters"
              autoComplete="new-password"
              disabled={busy}
            />
            <small className="muted">
              {stage.step === "password" && stage.reason ? `${stage.reason} ` : ""}
              It unlocks your account on other devices; nobody else can see it, not even the server.
            </small>
          </label>
        )}
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <button className="primary" type="submit" disabled={!ready || busy}>
          {stage.step === "passkey"
            ? "Waiting for your passkey…"
            : stage.step === "working"
              ? "Setting things up…"
              : founding
                ? "Create community"
                : `Join${preview ? ` ${preview.name}` : ""}`}
        </button>
        {!passwordMode && !busy && (
          <button type="button" className="link" onClick={() => setUsePassword(true)}>
            Use a password instead
          </button>
        )}
      </form>
      <p className="fine">
        Your account lives on <strong>{location.hostname}</strong>. Messages are end-to-end encrypted.
      </p>
      {route.page === "invite" && !busy && <ElsewhereAccount code={route.code} />}
    </Centered>
  );
}

/// For people with an account on another server: their own app, which
/// holds their keys, does the joining.
function ElsewhereAccount({ code }: { code: string }) {
  const [open, setOpen] = useState(false);
  const [address, setAddress] = useState("");
  const [error, setError] = useState<string | null>(null);
  if (!open) {
    return (
      <button type="button" className="link" onClick={() => setOpen(true)}>
        Already have a ComVOIP account?
      </button>
    );
  }
  function go(event: FormEvent) {
    event.preventDefault();
    const domain = domainOf(address);
    if (!domain) {
      setError("Enter your address, like ada@chat.example.");
      return;
    }
    if (domain === location.hostname) {
      setError("Your account is on this server, but not on this browser. Open the invite where you use ComVOIP.");
      return;
    }
    location.assign(joinLink(domain, location.host, code));
  }
  return (
    <form onSubmit={go} className="stack elsewhere">
      <label>
        <span>Your address</span>
        <input
          value={address}
          onChange={(e) => setAddress(e.target.value)}
          placeholder="you@your.server"
          autoComplete="username"
          autoFocus
        />
        <small className="muted">You'll join from your own app, with the account you already have.</small>
      </label>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <button type="submit">Continue</button>
    </form>
  );
}

// -- Servers ------------------------------------------------------------------

/// The server rail beside the shown server's community, and a join the
/// page was opened for.
function Shell({ screen, join }: { screen: Screen; join: { host: string; code: string } | null }) {
  const [joining, setJoining] = useState(join);
  const [adding, setAdding] = useState(false);
  useEffect(() => {
    // The invite's code is held here now; keep it out of the address bar.
    if (join) forgetLink();
  }, [join]);
  return (
    <div className="shell">
      <ServerRail screen={screen} onAdd={() => setAdding(true)} />
      <Chat key={screen.host} screen={screen} />
      {joining && (
        <JoinDialog
          host={joining.host}
          code={joining.code}
          onClose={() => setJoining(null)}
        />
      )}
      {adding && <AddServer onClose={() => setAdding(false)} />}
    </div>
  );
}

function initials(name: string): string {
  const words = name.split(/[\s.]+/).filter(Boolean);
  return (words.length > 1 ? words[0][0] + words[1][0] : name.slice(0, 2)).toUpperCase();
}

function ServerRail({ screen, onAdd }: { screen: Screen; onAdd: () => void }) {
  return (
    <nav className="rail" aria-label="Servers">
      <ul>
        {screen.servers.map((s: ServerTab) => {
          const name = s.name ?? serverName(s.host);
          const label = `${name}${s.unread ? ", new messages" : ""}${s.connection === "offline" ? ", offline" : ""}`;
          return (
            <li key={s.host}>
              <button
                className={s.host === screen.host ? "server active" : "server"}
                aria-label={label}
                aria-current={s.host === screen.host ? "page" : undefined}
                title={`${name} (${serverName(s.host)})`}
                onClick={() => void client.request({ op: "switch", host: s.host })}
              >
                <span aria-hidden="true">{initials(name)}</span>
                {s.unread && <span className="dot" aria-hidden="true" />}
              </button>
            </li>
          );
        })}
      </ul>
      <button className="server add" onClick={onAdd} aria-label="Add a server" title="Add a server">
        +
      </button>
    </nav>
  );
}

/// Joining a server from an invite link someone sent.
function AddServer({ onClose }: { onClose: () => void }) {
  const [link, setLink] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [invite, setInvite] = useState<{ host: string; code: string } | null>(null);
  if (invite) return <JoinDialog host={invite.host} code={invite.code} onClose={onClose} />;
  function next(event: FormEvent) {
    event.preventDefault();
    const parsed = parseInvite(link);
    if (!parsed) {
      setError(`That isn't an invite link. They look like ${location.protocol}//chat.example/invite#…`);
      return;
    }
    setInvite(parsed);
  }
  return (
    <Dialog title="Add a server" onClose={onClose}>
      <form onSubmit={next} className="stack">
        <label>
          <span>Invite link</span>
          <input value={link} onChange={(e) => setLink(e.target.value)} placeholder="Paste the link you were sent" autoFocus />
        </label>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <button className="primary" type="submit" disabled={!link.trim()}>
          Continue
        </button>
      </form>
    </Dialog>
  );
}

/// An invite's community, and joining it with this account.
function JoinDialog({ host, code, onClose }: { host: string; code: string; onClose: () => void }) {
  const [preview, setPreview] = useState<{ name: string; member_count: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  useEffect(() => {
    client
      .request<{ name: string; member_count: number }>({ op: "preview", inviteCode: code, host })
      .then(setPreview)
      .catch((e: Error) => setError(e.message));
  }, [host, code]);
  async function join() {
    setWorking(true);
    setError(null);
    try {
      await client.request({ op: "join", host, inviteCode: code });
      onClose();
    } catch (e) {
      setWorking(false);
      setError((e as Error).message);
    }
  }
  return (
    <Dialog title={preview ? `Join ${preview.name}` : "Join a server"} onClose={onClose}>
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
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="row end">
          <button onClick={onClose}>Not now</button>
          <button className="primary" onClick={() => void join()} disabled={!preview || working}>
            {working ? "Joining…" : preview ? `Join ${preview.name}` : "Join"}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

// -- Chat ---------------------------------------------------------------------

/// Channels the member can see, grouped by category; a category with
/// nothing visible in it shows only to those who can add channels to it.
function sortedChannels(
  channels: Channel[],
  categories: { id: number; name: string; position: number }[],
  showEmpty: boolean,
) {
  const groups: { id: number | null; name: string | null; channels: Channel[] }[] = [];
  const visible = channels.filter((c) => c.canView).sort((a, b) => a.position - b.position || a.id - b.id);
  const loose = visible.filter((c) => c.category === null || !categories.some((k) => k.id === c.category));
  if (loose.length) groups.push({ id: null, name: null, channels: loose });
  for (const k of [...categories].sort((a, b) => a.position - b.position || a.id - b.id)) {
    const inside = visible.filter((c) => c.category === k.id);
    if (inside.length || showEmpty) groups.push({ id: k.id, name: k.name, channels: inside });
  }
  return groups;
}

type Open =
  | { dialog: "settings" }
  | { dialog: "invite" }
  | { dialog: "createChannel"; category: number | null }
  | { dialog: "createCategory" }
  | { dialog: "category"; id: number }
  | { dialog: "channel"; id: number }
  | { dialog: "member"; id: string }
  | { dialog: "members" }
  | null;

function Chat({ screen }: { screen: Screen }) {
  const [open, setOpen] = useState<Open>(null);
  const community = screen.view?.community ?? null;
  const manageChannels = community ? can(community.permissions, P.manageChannels) : false;
  const editChannels = community ? manageChannels || can(community.permissions, P.manageRoles) : false;
  const groups = useMemo(
    () => (community ? sortedChannels(community.channels, community.categories, manageChannels) : []),
    [community, manageChannels],
  );
  const firstText = groups.flatMap((g) => g.channels).find((c) => c.kind === "text");
  const [selected, setSelected] = useState<number | null>(null);
  const channel =
    community?.channels.find((c) => c.id === selected && c.canView && c.kind === "text") ?? firstText ?? null;
  const members = useMemo(() => new Map((community?.members ?? []).map((m) => [m.id, m])), [community]);

  if (!community && screen.halted) {
    const home = screen.servers.find((s) => s.host === screen.host)?.home ?? true;
    return (
      <Centered>
        <Logo />
        <h1>This server can't be opened</h1>
        <p className="error">{screen.halted}</p>
        {!home && (
          <button className="primary" onClick={() => void client.request({ op: "forget", host: screen.host })}>
            Remove it from your servers
          </button>
        )}
      </Centered>
    );
  }
  if (!community) {
    return (
      <Centered>
        <p className="muted">
          {screen.connection === "online" ? "Loading your community…" : "Connecting…"}
        </p>
        {screen.notice && <p className="error">{screen.notice}</p>}
      </Centered>
    );
  }
  const home = screen.servers.find((s) => s.host === screen.host)?.home ?? true;
  if (screen.view?.removed) {
    return (
      <Centered>
        <Logo />
        <h1>You're no longer in {community.name}</h1>
        <p className="muted">
          You were removed from this community. To come back, ask someone in it for a new invite link.
        </p>
        {!home && (
          <button className="primary" onClick={() => void client.request({ op: "forget", host: screen.host })}>
            Remove it from your servers
          </button>
        )}
      </Centered>
    );
  }
  const owner = community.members.find((m) => m.id === screen.view?.me)?.owner ?? false;
  const close = () => setOpen(null);
  return (
    <div className="app">
      <aside className="sidebar">
        <header className="community">
          <h2>{community.name}</h2>
          {mayManage(community.permissions) && (
            <button className="icon-button" onClick={() => setOpen({ dialog: "settings" })} aria-label="Community settings" title="Community settings">
              <GearIcon />
            </button>
          )}
          {!owner && (
            <button
              className="icon-button"
              onClick={() => {
                if (confirm(`Leave ${community.name}? You can come back with an invite.`)) void client.request({ op: "leave" });
              }}
              aria-label={`Leave ${community.name}`}
              title="Leave community"
            >
              <LeaveIcon />
            </button>
          )}
        </header>
        {(can(community.permissions, P.createInvite) || manageChannels) && (
          <div className="sidebar-actions">
            {can(community.permissions, P.createInvite) && (
              <button className="invite" onClick={() => setOpen({ dialog: "invite" })}>
                Invite people
              </button>
            )}
            {manageChannels && (
              <>
                <button className="icon-button" onClick={() => setOpen({ dialog: "createChannel", category: null })} aria-label="Create channel" title="Create channel">
                  +
                </button>
                <button className="icon-button" onClick={() => setOpen({ dialog: "createCategory" })} aria-label="Create category" title="Create category">
                  <FolderIcon />
                </button>
              </>
            )}
          </div>
        )}
        <nav aria-label="Channels">
          {groups.map((g) => (
            <section key={g.id ?? "loose"}>
              {g.name && g.id !== null && (
                <h3 className="category">
                  <span>{g.name}</span>
                  {manageChannels && (
                    <span className="row-actions">
                      <button
                        className="icon-button small"
                        onClick={() => setOpen({ dialog: "createChannel", category: g.id })}
                        aria-label={`Create channel in ${g.name}`}
                        title="Create channel"
                      >
                        +
                      </button>
                      <button
                        className="icon-button small"
                        onClick={() => setOpen({ dialog: "category", id: g.id! })}
                        aria-label={`Edit category ${g.name}`}
                        title="Edit category"
                      >
                        <GearIcon />
                      </button>
                    </span>
                  )}
                </h3>
              )}
              <ul>
                {g.channels.map((c) => (
                  <li key={c.id} className="channel-row">
                    {c.kind === "text" ? (
                      <button
                        className={c.id === channel?.id ? "channel active" : "channel"}
                        onClick={() => setSelected(c.id)}
                        aria-current={c.id === channel?.id ? "page" : undefined}
                      >
                        <span className="sigil" aria-hidden="true">
                          #
                        </span>
                        {c.name}
                      </button>
                    ) : (
                      <button className="channel" disabled title="Voice calls are coming soon">
                        <span className="sigil" aria-hidden="true">
                          <SpeakerIcon />
                        </span>
                        {c.name}
                      </button>
                    )}
                    {editChannels && (
                      <button
                        className="icon-button small edit"
                        onClick={() => setOpen({ dialog: "channel", id: c.id })}
                        aria-label={`Edit ${c.kind === "text" ? "#" : ""}${c.name}`}
                        title="Edit channel"
                      >
                        <GearIcon />
                      </button>
                    )}
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </nav>
        <Me screen={screen} members={members} />
      </aside>
      <main className="conversation">
        {screen.connection !== "online" && (
          <div className="banner" role="status">
            {screen.connection === "connecting" ? "Connecting…" : "Offline. Reconnecting…"}
          </div>
        )}
        {screen.recovery && <RecoveryBanner recovery={screen.recovery} />}
        {screen.warning && (
          <div className="banner" role="status">
            {screen.warning}
          </div>
        )}
        {channel ? (
          <Conversation
            key={channel.id}
            channel={channel}
            screen={screen}
            members={members}
            onMembers={() => setOpen({ dialog: "members" })}
          />
        ) : (
          <div className="empty">
            No text channels you can see yet.
            {screen.notice && (
              <p className="notice" role="alert">
                {screen.notice}
              </p>
            )}
          </div>
        )}
      </main>
      <aside className="members" aria-label="Members">
        <MemberList community={community} channel={channel} onPick={(id) => setOpen({ dialog: "member", id })} />
      </aside>
      {open?.dialog === "members" && (
        <Dialog title="Members" onClose={close}>
          <div className="members-dialog">
            <MemberList community={community} channel={channel} onPick={(id) => setOpen({ dialog: "member", id })} />
          </div>
        </Dialog>
      )}
      {open?.dialog === "settings" && <CommunitySettings client={client} screen={screen} community={community} onClose={close} />}
      {open?.dialog === "invite" && <InviteDialog client={client} screen={screen} standing={screen.inviteLink} onClose={close} />}
      {open?.dialog === "createChannel" && (
        <CreateChannel client={client} screen={screen} community={community} category={open.category} onClose={close} />
      )}
      {open?.dialog === "createCategory" && <CreateCategory client={client} screen={screen} onClose={close} />}
      {open?.dialog === "category" &&
        (() => {
          const k = community.categories.find((x) => x.id === open.id);
          return k ? <CategorySettings client={client} screen={screen} community={community} category={k} onClose={close} /> : null;
        })()}
      {open?.dialog === "channel" &&
        (() => {
          const c = community.channels.find((x) => x.id === open.id);
          return c ? <ChannelSettings client={client} screen={screen} community={community} channel={c} onClose={close} /> : null;
        })()}
      {open?.dialog === "member" &&
        (() => {
          const m = members.get(open.id);
          return m ? <MemberCard client={client} screen={screen} community={community} member={m} onClose={close} /> : null;
        })()}
    </div>
  );
}

/// Who can see `channel`, as the member list shows them: online members
/// under their highest hoisted role, then the other online members, then
/// those offline.
function memberGroups(community: Community, channel: Channel | null) {
  const listed = community.members.filter((m) => !channel?.viewers || channel.viewers.includes(m.id));
  const hoisted = community.roles.filter((r) => r.hoist && !r.everyone);
  const groups: { key: string; title: string; members: Member[] }[] = hoisted.map((r) => ({
    key: `r${r.id}`,
    title: r.name,
    members: [],
  }));
  const online: Member[] = [];
  const offline: Member[] = [];
  for (const m of listed) {
    if (!m.online) {
      offline.push(m);
      continue;
    }
    const top = hoisted.findIndex((r) => m.roles.includes(r.id));
    (top >= 0 ? groups[top].members : online).push(m);
  }
  groups.push({ key: "online", title: "Online", members: online }, { key: "offline", title: "Offline", members: offline });
  const byName = (a: Member, b: Member) => Number(b.owner) - Number(a.owner) || label(a).localeCompare(label(b));
  return groups.filter((g) => g.members.length).map((g) => ({ ...g, members: g.members.sort(byName) }));
}

function MemberList({
  community,
  channel,
  onPick,
}: {
  community: Community;
  channel: Channel | null;
  onPick: (id: string) => void;
}) {
  const groups = memberGroups(community, channel);
  return (
    <>
      {groups.map((g) => (
        <section key={g.key} aria-label={`${g.title}, ${g.members.length}`}>
          <h3>
            {g.title} — {g.members.length}
          </h3>
          <ul>
            {g.members.map((m) => {
              const color = roleColor(community.roles, m.roles);
              return (
                <li key={m.id}>
                  <button
                    className={m.online ? "member" : "member offline"}
                    title={m.address}
                    onClick={() => onPick(m.id)}
                  >
                    <Avatar name={label(m)} />
                    <span className="member-name">{label(m)}</span>
                    {color && <span className="swatch" aria-hidden="true" ref={(el) => el?.style.setProperty("--swatch", color)} />}
                    {m.owner && (
                      <span className="badge" title="Owner">
                        owner
                      </span>
                    )}
                  </button>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </>
  );
}

/// The colour of a member's highest coloured role, shown as a dot beside
/// their name rather than as the name's colour, which a chosen colour
/// could make unreadable.
function roleColor(roles: { id: number; color: number }[], held: number[]): string | null {
  const top = roles.find((r) => r.color && held.includes(r.id));
  return top ? colorOf(top.color) : null;
}

function GearIcon() {
  return (
    <svg viewBox="0 0 16 16" width="16" height="16" className="icon" aria-hidden="true">
      <path
        d="M8 5.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5zM6.9 1h2.2l.4 1.9 1.3.6 1.7-1 1.5 1.5-1 1.7.6 1.3 1.9.4v2.2l-1.9.4-.6 1.3 1 1.7-1.5 1.5-1.7-1-1.3.6-.4 1.9H6.9l-.4-1.9-1.3-.6-1.7 1-1.5-1.5 1-1.7-.6-1.3L1 9.1V6.9l1.9-.4.6-1.3-1-1.7 1.5-1.5 1.7 1 1.3-.6z"
        fillRule="evenodd"
      />
    </svg>
  );
}

function LeaveIcon() {
  return (
    <svg viewBox="0 0 16 16" width="16" height="16" className="icon" aria-hidden="true">
      <path d="M9.5 2.5h-6v11h6M7 8h7M11.5 5.5 14 8l-2.5 2.5" className="icon-line" />
    </svg>
  );
}

function TrashIcon() {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" className="icon" aria-hidden="true">
      <path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.7 9h5.6l.7-9" className="icon-line" />
    </svg>
  );
}

function FolderIcon() {
  return (
    <svg viewBox="0 0 16 16" width="16" height="16" className="icon" aria-hidden="true">
      <path d="M1.5 3.5h5l1.5 1.5h6.5v8h-13z" className="icon-line" />
    </svg>
  );
}

function SpeakerIcon() {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" className="icon">
      <path d="M2 6h3l4-3v10l-4-3H2z" />
      <path d="M11 5.5a3.5 3.5 0 0 1 0 5M12.5 3.5a6 6 0 0 1 0 9" className="icon-line" />
    </svg>
  );
}

function label(m: Member | undefined): string {
  return m ? m.nickname || m.name : "Someone";
}

function Avatar({ name }: { name: string }) {
  let hash = 0;
  for (const ch of name) hash = (hash * 31 + ch.codePointAt(0)!) >>> 0;
  const hue = hash % 360;
  return (
    <span className="avatar" data-hue={hue} aria-hidden="true" ref={(el) => el?.style.setProperty("--hue", String(hue))}>
      {[...name][0]?.toUpperCase() ?? "?"}
    </span>
  );
}

function Me({ screen, members }: { screen: Screen; members: Map<string, Member> }) {
  const me = screen.view ? members.get(screen.view.me) : undefined;
  if (!me) return null;
  return (
    <footer className="me">
      <Avatar name={label(me)} />
      <div>
        <div className="member-name">{label(me)}</div>
        <div className="fine">{me.address}</div>
      </div>
    </footer>
  );
}

function RecoveryBanner({ recovery }: { recovery: string }) {
  const [open, setOpen] = useState(false);
  const [hidden, setHidden] = useState(false);
  if (hidden) return null;
  return (
    <div className="banner recovery" role="region" aria-label="Recovery key">
      {open ? (
        <>
          <p>Keep this somewhere safe, like a password manager. It's the only way back in if this device is lost.</p>
          <code className="recovery-key">{recovery}</code>
          <div className="row">
            <button onClick={() => navigator.clipboard?.writeText(recovery).catch(() => undefined)}>Copy</button>
            <button className="primary" onClick={() => client.request({ op: "recoverySaved" })}>
              I've saved it
            </button>
          </div>
        </>
      ) : (
        <>
          <p>Save your recovery key, so you can get back in if you lose this device.</p>
          <div className="row">
            <button className="primary" onClick={() => setOpen(true)}>
              Show key
            </button>
            <button onClick={() => setHidden(true)}>Later</button>
          </div>
        </>
      )}
    </div>
  );
}

function time(seconds: number): string {
  const date = new Date(seconds * 1000);
  const today = new Date();
  const sameDay = date.toDateString() === today.toDateString();
  return sameDay
    ? date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })
    : date.toLocaleString([], { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}

function Conversation({
  channel,
  screen,
  members,
  onMembers,
}: {
  channel: Channel;
  screen: Screen;
  members: Map<string, Member>;
  onMembers: () => void;
}) {
  const messages = screen.messages[channel.id] ?? [];
  const pending = screen.pending.filter((p) => p.channel === channel.id);
  const [draft, setDraft] = useState("");
  const end = useRef<HTMLDivElement>(null);
  const ready = screen.ready.includes(channel.id);

  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [messages.length, pending.length]);

  function send() {
    const text = draft.trim();
    if (!text) return;
    setDraft("");
    void client.request({ op: "send", channel: channel.id, text });
  }

  function onKey(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      send();
    }
  }

  return (
    <>
      <header className="channel-header">
        <h2>
          <span className="sigil" aria-hidden="true">
            #
          </span>
          {channel.name}
        </h2>
        {channel.topic && <p className="muted">{channel.topic}</p>}
        <span className="lock" title="End-to-end encrypted">
          Encrypted
        </span>
        <button className="narrow-only" onClick={onMembers}>
          Members
        </button>
      </header>
      <div className="messages" role="log" aria-label={`Messages in ${channel.name}`}>
        {messages.length === 0 && pending.length === 0 && (
          <div className="empty">
            {ready ? `This is the start of #${channel.name}. Say hello!` : "Setting up encryption for this channel…"}
          </div>
        )}
        {messages.map((m, i) => (
          <MessageRow
            key={m.id}
            message={m}
            previous={messages[i - 1]}
            members={members}
            onDelete={channel.canManageMessages ? () => deleteMessage(m, label(members.get(m.sender))) : undefined}
          />
        ))}
        {pending.map((p) => (
          <div key={p.key} className={p.failed ? "message pending failed" : "message pending"}>
            <div className="body">
              <p>{p.text}</p>
              <small className="muted">{p.failed ? "Not sent" : "Sending…"}</small>
            </div>
          </div>
        ))}
        <div ref={end} />
      </div>
      {screen.banner && (
        <p className="banner" role="status">
          {screen.banner}
        </p>
      )}
      {screen.notice && (
        <p className="notice" role="alert">
          {screen.notice}
        </p>
      )}
      <form
        className="composer"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        <textarea
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKey}
          placeholder={channel.canSend ? `Message #${channel.name}` : "You can't send messages here"}
          disabled={!channel.canSend}
          rows={1}
          aria-label={`Message #${channel.name}`}
          maxLength={4000}
        />
        <button className="primary" type="submit" disabled={!channel.canSend || !draft.trim()}>
          Send
        </button>
      </form>
    </>
  );
}

function deleteMessage(m: ChatMessage, sender: string) {
  if (!confirm(`Delete this message from ${sender} for everyone?`)) return;
  void act(client, { kind: "deleteMessage", channel: m.channel, id: m.id });
}

function MessageRow({
  message,
  previous,
  members,
  onDelete,
}: {
  message: ChatMessage;
  previous: ChatMessage | undefined;
  members: Map<string, Member>;
  onDelete?: () => void;
}) {
  const sender = members.get(message.sender);
  const grouped =
    previous && previous.sender === message.sender && message.serverTime - previous.serverTime < 300;
  return (
    <div className={grouped ? "message grouped" : "message"}>
      {grouped ? <span className="gutter" /> : <Avatar name={label(sender)} />}
      <div className="body">
        {!grouped && (
          <div className="meta">
            <strong>{label(sender)}</strong>
            <time className="muted">{time(message.serverTime)}</time>
          </div>
        )}
        <p>{message.text}</p>
        {message.invalidState && (
          <small className="warning">Sent with an invalid community state</small>
        )}
      </div>
      {onDelete && (
        <button className="icon-button small message-action" onClick={onDelete} aria-label="Delete message" title="Delete message">
          <TrashIcon />
        </button>
      )}
    </div>
  );
}
