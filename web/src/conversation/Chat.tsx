// A community's screen: its channels and members beside the conversation.

import { useCallback, useEffect, useMemo, useState } from "react";
import { BlockSetting } from "../Blocking";
import { CallBar } from "../calls/CallBar";
import { CallSide } from "../calls/CallStage";
import { VoiceChannel } from "../calls/CallStart";
import { useOnePane, usePlace } from "../steps";
import { CommunityNotices } from "../TakenOver";
import { WentOn } from "../WentOn";
import { useBack } from "../ui/back";
import { goToMessage, lastChannel, useChannelKeys, useWantedChannel } from "../Keyboard";
import { useTitle } from "../title";
import { NamedAnew, NameHere, NamesUnread } from "../NamesAnew";
import { CallAround, type Around } from "../Opened";
import { unreadCount } from "../appBadge";
import { client } from "../session";
import { ErrorBoundary, Part, Row } from "../ErrorBoundary";
import { ask, withdraw } from "../ui/ask";
import { Centered, Logo } from "../ui/Card";
import { Dialog, DialogPart } from "../ui/Dialog";
import { Notice, Told, orSay, quietly } from "../ui/Notice";
import { HelpSetting } from "../HelpFromFriends";
import { CategorySettings, ChannelSettings, CommunitySettings, CreateCategory, CreateChannel, MemberCard, takeOver } from "../Manage";
import { can } from "../community";
import { FlagIcon, FolderPlusIcon, PlusIcon, SettingsIcon, ShieldCheckIcon, UsersIcon } from "../icons/index";
import { channelPlace } from "../shared/levels";
import { FriendSetting } from "../Befriend";
import { InviteDialog } from "../Invites";
import { SetupCard } from "../Setup";
import { RemoveDialog } from "../Moderate";
import { ReportDialog, ReportsDialog } from "../Reports";
import { WaitingDialog, waitingIn } from "../Waiting";
import { P } from "../shared/permissions";
import { useNamed } from "../memberGroups";
import { serverName } from "../shared/links";
import { SearchDialog } from "../SearchDialog";
import { nameExactly } from "../unnamed";
import type { Badge, ChatMessage, Member, Screen } from "../shared/protocol";
import { label, former } from "../memberLabel";
import { Count, plural } from "../counts";
import { sortedChannels, TextChannel, OutOfCommunity, RemoveServer } from "./ChannelList";
import { useMembersBeside, MemberList, Me, MemberProfile } from "./MemberList";
import { useIncomingSound, useViewing } from "./arrivals";
import { type Pane, usePaneFocus, BackButton } from "../ui/pane";
import { ConnectionBanner } from "../shell/ConnectionBanner";
import { setOpenReport } from "./reporting";
import { NO_WEBHOOKS, Conversation, NO_MESSAGES, type Focus } from "./Conversation";

/// A channel's unread state in words, for its label.
function unreadWords(b: Badge): string {
  return b.mentions ? `, ${plural(b.mentions, "mention")}, unread` : ", unread";
}

type Open =
  | { dialog: "settings" }
  | { dialog: "invite" }
  | { dialog: "createChannel"; category: number | null }
  | { dialog: "createCategory" }
  | { dialog: "category"; id: number }
  | { dialog: "channel"; id: number; start?: "permissions" }
  | { dialog: "member"; id: string }
  // `card`: from their card, which not going on leads back to.
  | { dialog: "remove"; id: string; name: string; card?: boolean }
  | { dialog: "members" }
  | { dialog: "search" }
  | { dialog: "reports" }
  | { dialog: "waiting" }
  | { dialog: "report"; message: ChatMessage; name: string; what?: string }
  | null;

/// Asks, then leaves the open community.
async function leaveCommunity(name: string) {
  const yes = await ask({
    title: `Leave ${name}?`,
    about: "You can come back with an invite, but the messages your devices kept of it are deleted.",
    act: "Leave",
  });
  if (yes) orSay(client.request({ op: "leave" }));
}

export function Chat({ screen, onJoin }: { screen: Screen; onJoin: () => void }) {
  const [open, setOpen] = useState<Open>(null);
  /// The community, by its root, whose owner's offer to hand it over was
  /// looked at.
  const [offerRead, setOfferRead] = useState<string | null>(null);
  // What was asked of this community isn't answered in the next one.
  useEffect(() => withdraw, []);
  const community = screen.view?.community ?? null;
  const manageChannels = community ? can(community.permissions, P.manageChannels) : false;
  const editChannels = community ? manageChannels || can(community.permissions, P.manageRoles) : false;
  const groups = useMemo(
    () => (community ? sortedChannels(community.channels, community.categories, manageChannels) : []),
    [community?.channels, community?.categories, manageChannels],
  );
  const firstText = groups.flatMap((g) => g.channels).find((c) => c.kind === "text");
  const [selected, setSelected] = useState<number | null>(() => lastChannel.get(screen.host) ?? null);
  // On a screen with room for one pane, which one shows (see `.app[data-pane]`).
  const [pane, setPane] = useState<Pane>("main");
  const paneApp = usePaneFocus(pane);
  const [beside, membersRef] = useMembersBeside();
  const [focus, setFocus] = useState<Focus | null>(null);
  /// The thread open in place of its channel, by its root's id.
  const [thread, setThread] = useState<{ channel: number; root: number } | null>(null);
  const channel =
    community?.channels.find((c) => c.id === selected && c.canView && c.kind === "text") ?? firstText ?? null;
  const people = community?.members;
  const members = useMemo(() => new Map((people ?? []).map((m) => [m.id, m])), [people]);
  const calledNow = useNamed(people ?? NOBODY);
  const toLetIn = useMemo(() => (community ? waitingIn(community.verification, calledNow).length : 0), [community?.verification, calledNow]);
  // With those no longer here, whose messages keep their names.
  const left = JSON.stringify(screen.former);
  const everyone = useMemo(() => {
    const people = Object.entries(JSON.parse(left) as Screen["former"]);
    return people.length ? new Map([...people.map(([id, p]) => [id, former(id, p)] as const), ...members]) : members;
  }, [members, left]);
  useIncomingSound(screen.host, screen.messages, screen.view, channel?.id ?? null);
  useViewing(screen.host, channel?.id ?? null);
  const showChannel = (id: number) => {
    setSelected(id);
    setPane("main");
    setFocus(null);
    setThread(null);
  };
  const onChannel = useCallback(showChannel, []);
  const onSearch = useCallback(() => setOpen({ dialog: "search" }), []);
  const onPerson = useCallback((id: string) => setOpen({ dialog: "member", id }), []);
  useWantedChannel(screen.host, (id, message) => {
    showChannel(id);
    if (message !== undefined) setFocus({ channel: id, id: message });
  });
  usePlace(channel ? { host: screen.host, channel: channel.id } : null);
  useBack(useOnePane() && pane === "main", () => setPane("list"));
  useBack(thread !== null, () => setThread(null));
  // While it shows, the worker brings its first message wherever that is.
  useEffect(() => {
    if (!thread) return;
    return () => quietly(client.request({ op: "closeThread", community: screen.host, ...thread }));
  }, [thread?.channel, thread?.root]);
  useTitle(community ? (channel ? `#${channel.name} · ${community.name}` : community.name) : null, unreadCount(screen));
  useChannelKeys(
    useMemo(() => groups.flatMap((g) => g.channels).filter((c) => c.kind === "text").map((c) => c.id), [groups]),
    channel?.id ?? null,
    (id) => !!screen.badges[id] && !screen.badges[id].muted,
    showChannel,
  );

  if (!community && screen.halted) {
    const home = screen.servers.find((s) => s.host === screen.host)?.home ?? true;
    return (
      <Centered>
        <Logo />
        <h1>This server can't be opened</h1>
        <Notice kind="error">{screen.halted}</Notice>
        {!home && (
          <div className="row">
            <RemoveServer host={screen.host} name={serverName(screen.host)} />
          </div>
        )}
      </Centered>
    );
  }
  const tab = screen.servers.find((s) => s.host === screen.host);
  if (tab?.out) return <OutOfCommunity screen={screen} tab={tab} onJoin={onJoin} />;
  if (!community) {
    return (
      <Centered>
        <p className="muted">
          {screen.connection === "online" ? "Loading your community…" : "Connecting…"}
        </p>
        <Told notice={screen.notice} />
        {screen.joinsAgain && (
          <button type="button" className="primary" onClick={() => orSay(client.request({ op: "joinAgain" }))}>
            Try again
          </button>
        )}
      </Centered>
    );
  }
  const owner = community.members.find((m) => m.id === screen.view?.me)?.owner ?? false;
  const mutedChannel = (id: number) => (screen.places[channelPlace(screen.host, id)]?.muted ?? null) !== null;
  const close = () => setOpen(null);
  setOpenReport((message, name, what) => setOpen({ dialog: "report", message, name, what }));
  const approves = community.verification === "approval" && can(community.permissions, P.timeoutMembers);
  const waiting = approves ? toLetIn : 0;
  const offeredBy = community.offeredTo === screen.view?.me ? community.members.find((m) => m.owner) : undefined;
  const invites = can(community.permissions, P.createInvite) ? () => setOpen({ dialog: "invite" }) : undefined;
  const banners = (
    <>
      {/* Each server its own: a lost connection is one that server had. */}
      {!screen.storageFails && <ConnectionBanner key={screen.host} connection={screen.connection} shutOut={screen.shutOut} />}
      <WentOn key={`went on ${screen.host}`} where={screen.host} view={screen.view} />
      <CommunityNotices key={`open ${screen.host}`} screen={screen} onInvite={invites} />
    </>
  );
  const remove =
    can(community.permissions, P.kickMembers) || can(community.permissions, P.banMembers)
      ? (id: string) => setOpen({ dialog: "remove", id, name: exactly(everyone.get(id)) })
      : undefined;
  const around: Around = {
    where: screen.host,
    channels: community.channels,
    me: screen.view?.me,
    nameOf: (id) => label(everyone.get(id)),
    access: can(community.permissions, P.manageRoles) ? (id) => setOpen({ dialog: "channel", id, start: "permissions" }) : undefined,
    remove,
  };
  return (
    <div className="app" data-pane={pane} ref={paneApp}>
      <aside className="sidebar">
        <Part what="the sidebar">
          <header className="community">
            <h2>{community.name}</h2>
            <button className="icon-button" onClick={() => setOpen({ dialog: "settings" })} aria-label="Community settings" title="Community settings">
              <SettingsIcon size={16} />
            </button>
          </header>
          {(can(community.permissions, P.createInvite) || approves || community.moderates || offeredBy) && (
            <ul className="sidebar-actions">
              {offeredBy && (
                <li className="channel-row">
                  <button
                    className={offerRead === community.root ? "channel" : "channel unread"}
                    onClick={() => {
                      setOfferRead(community.root);
                      void takeOver(client, community, offeredBy);
                    }}
                  >
                    <span className="sigil" aria-hidden="true">
                      <ShieldCheckIcon size={16} />
                    </span>
                    <span className="channel-name">Become the owner…</span>
                  </button>
                </li>
              )}
              {can(community.permissions, P.createInvite) && (
                <li className="channel-row">
                  <button className="channel" onClick={() => setOpen({ dialog: "invite" })}>
                    <span className="sigil" aria-hidden="true">
                      <UsersIcon size={16} />
                    </span>
                    <span className="channel-name">Invite people</span>
                  </button>
                </li>
              )}
              {approves && (
                <li className="channel-row">
                  <button className={waiting ? "channel unread" : "channel"} onClick={() => setOpen({ dialog: "waiting" })}>
                    <span className="sigil" aria-hidden="true">
                      <ShieldCheckIcon size={16} />
                    </span>
                    <span className="channel-name">New members</span>
                    {waiting > 0 && (
                      <>
                        <span className="visually-hidden">{` (${waiting} waiting)`}</span>
                        <Count n={waiting} />
                      </>
                    )}
                  </button>
                </li>
              )}
              {community.moderates && (
                <li className="channel-row">
                  <button className={screen.reports?.length ? "channel unread" : "channel"} onClick={() => setOpen({ dialog: "reports" })}>
                    <span className="sigil" aria-hidden="true">
                      <FlagIcon size={16} />
                    </span>
                    <span className="channel-name">Reports</span>
                    {!!screen.reports?.length && (
                      <>
                        <span className="visually-hidden">{` (${screen.reports.length})`}</span>
                        <Count n={screen.reports.length} />
                      </>
                    )}
                  </button>
                </li>
              )}
            </ul>
          )}
          <NamesUnread client={client} screen={screen} community={community} />
          <NamedAnew community={community} former={screen.former} />
          <nav aria-label="Channels">
            {(manageChannels || groups[0]?.id === null) && (
              <h3 className="category">
                <span>Channels</span>
                {manageChannels && (
                  <span className="row-actions">
                    <button
                      className="icon-button small"
                      onClick={() => setOpen({ dialog: "createChannel", category: null })}
                      aria-label="Create channel"
                      title="Create channel"
                    >
                      <PlusIcon size={16} />
                    </button>
                    <button
                      className="icon-button small"
                      onClick={() => setOpen({ dialog: "createCategory" })}
                      aria-label="Create category"
                      title="Create category"
                    >
                      <FolderPlusIcon size={16} />
                    </button>
                  </span>
                )}
              </h3>
            )}
            {groups.map((g) => (
              <section key={g.id ?? "loose"}>
                {g.name && g.id !== null && (
                  <h3 className="category">
                    <span>
                      <NameHere name={g.name} />
                    </span>
                    {manageChannels && (
                      <span className="row-actions">
                        <button
                          className="icon-button small"
                          onClick={() => setOpen({ dialog: "createChannel", category: g.id })}
                          aria-label={`Create channel in ${g.name}`}
                          title="Create channel"
                        >
                          <PlusIcon size={16} />
                        </button>
                        <button
                          className="icon-button small"
                          onClick={() => setOpen({ dialog: "category", id: g.id! })}
                          aria-label={`Edit category ${g.name}`}
                          title="Edit category"
                        >
                          <SettingsIcon size={16} />
                        </button>
                      </span>
                    )}
                  </h3>
                )}
                <ul>
                  {g.channels.map((c) => (
                    <li key={c.id} className="channel-row">
                      <Row what={`channel ${c.id}`} reset={c}>
                        {c.kind === "text" ? (
                          <TextChannel
                            id={c.id}
                            name={c.name}
                            forum={c.forum}
                            library={c.library}
                            host={screen.host}
                            community={community.name}
                            active={c.id === channel?.id}
                            unread={c.id !== channel?.id && !!screen.badges[c.id] && !screen.badges[c.id].muted}
                            says={c.id !== channel?.id && screen.badges[c.id] ? unreadWords(screen.badges[c.id]) : ""}
                            mentions={c.id !== channel?.id ? (screen.badges[c.id]?.mentions ?? 0) : 0}
                            muted={mutedChannel(c.id)}
                            onShow={onChannel}
                          />
                        ) : (
                          <VoiceChannel channel={c} host={screen.host} members={members} />
                        )}
                      </Row>
                      {editChannels && (
                        <button
                          className="icon-button small edit"
                          onClick={() => setOpen({ dialog: "channel", id: c.id })}
                          aria-label={`Edit ${c.kind === "text" ? "#" : ""}${c.name}`}
                          title="Edit channel"
                        >
                          <SettingsIcon size={16} />
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              </section>
            ))}
          </nav>
          <ErrorBoundary what="the setup card" fallback={() => null}>
            <SetupCard screen={screen} onInvite={invites} />
          </ErrorBoundary>
          <CallAround value={around}>
            <Part what="the call's bar">
              <CallBar />
            </Part>
          </CallAround>
          <Me screen={screen} members={members} />
        </Part>
      </aside>
      <main className="conversation">
        <CallAround value={around}>
          <Part what="the call">
            <CallSide where={screen.host} />
          </Part>
        </CallAround>
        <Part
          what="a conversation"
          reset={`${channel?.id}:${thread?.root}`}
          beside={<BackButton label="Channels" onClick={() => setPane("list")} />}
        >
          {channel ? (
            <Conversation
              key={`${channel.id}:${thread?.channel === channel.id ? thread.root : ""}`}
              channel={channel}
              screen={screen}
              where={screen.host}
              members={everyone}
              roles={community.roles}
              me={screen.view?.me}
              reportAs={screen.view?.me}
              communityName={community.name}
              verification={screen.view?.community?.verification}
              verifyWait={screen.view?.community?.verifyWait}
              webhooks={screen.view?.community?.webhooks ?? NO_WEBHOOKS}
              onMembers={() => setOpen({ dialog: "members" })}
              onBack={() => setPane("list")}
              backLabel="Channels"
              banners={banners}
              onSearch={onSearch}
              onAccess={can(community.permissions, P.manageRoles) ? () => setOpen({ dialog: "channel", id: channel.id, start: "permissions" }) : undefined}
              onRemove={remove}
              onPerson={onPerson}
              focus={focus?.channel === channel.id ? focus : null}
              // The count is the channel's; a thread shows only some of it.
              unread={thread?.channel === channel.id ? 0 : (screen.badges[channel.id]?.count ?? 0)}
              community={{
                pins: screen.pins[channel.id] ?? null,
                loaded: screen.loaded[channel.id] ?? NO_MESSAGES,
                root: thread?.channel === channel.id ? thread.root : null,
                gone: thread !== null && screen.goneThread === `${thread.channel}:${thread.root}`,
                onThread: (root, message) => {
                  setFocus(root !== null && message !== undefined ? { channel: channel.id, id: message } : null);
                  setThread(root === null ? null : { channel: channel.id, root });
                  if (root !== null) orSay(client.request({ op: "openThread", channel: channel.id, root }));
                },
              }}
            />
          ) : (
            <div className="empty">
              <BackButton label="Channels" onClick={() => setPane("list")} />
              {banners}
              No text channels you can see yet.
              <Told notice={screen.notice} />
            </div>
          )}
        </Part>
      </main>
      <aside ref={membersRef} className="members" aria-label="Members">
        {beside && (
          <Part what="the members" reset={community}>
            <MemberList
              community={community}
              channel={channel}
              contacts={screen.contacts}
              me={screen.view?.me}
              onPick={onPerson}
            />
          </Part>
        )}
      </aside>
      <DialogPart reset={open} onClose={close}>
        {open?.dialog === "members" && (
          <Dialog title="Members" onClose={close}>
            <div className="members-dialog">
              <MemberList
                community={community}
                channel={channel}
                contacts={screen.contacts}
                me={screen.view?.me}
                onPick={onPerson}
              />
            </div>
          </Dialog>
        )}
        {open?.dialog === "search" && (
          <SearchDialog
            scope={community.name}
            onPick={(hit) => {
              close();
              goToMessage(client, screen, hit);
            }}
            onClose={close}
          />
        )}
        {open?.dialog === "settings" && (
          <CommunitySettings
            client={client}
            screen={screen}
            community={community}
            onLeave={owner ? undefined : () => void leaveCommunity(community.name)}
            onClose={close}
          />
        )}
        {open?.dialog === "report" && <ReportDialog message={open.message} name={open.name} what={open.what} onClose={close} />}
        {open?.dialog === "reports" && (
          <ReportsDialog
            screen={screen}
            community={community}
            onMember={(id) => setOpen({ dialog: "member", id })}
            onOpen={(channel, root, message) => {
              close();
              showChannel(channel);
              setThread({ channel, root });
              if (message !== root) setFocus({ channel, id: message });
              orSay(client.request({ op: "openThread", channel, root }));
            }}
            onClose={close}
          />
        )}
        {open?.dialog === "waiting" && (
          <WaitingDialog screen={screen} community={community} onMember={(id) => setOpen({ dialog: "member", id })} onClose={close} />
        )}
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
            return c ? <ChannelSettings client={client} screen={screen} community={community} channel={c} start={open.start} onClose={close} /> : null;
          })()}
        {open?.dialog === "member" &&
          (() => {
            const m = members.get(open.id);
            return m ? (
              <MemberCard
                client={client}
                screen={screen}
                community={community}
                member={m}
                onRemove={() => setOpen({ dialog: "remove", id: m.id, name: nameExactly(m), card: true })}
                onClose={close}
                profile={<MemberProfile member={m} me={screen.view?.me} />}
                first={screen.home && <FriendSetting member={m} name={label(m)} home={screen.home} onClose={close} />}
                between={
                  <>
                    {screen.home && <HelpSetting hex={m.identity} home={screen.home} />}
                    <BlockSetting person={{ identity: m.id, name: label(m), address: m.address }} />
                  </>
                }
              />
            ) : null;
          })()}
        {open?.dialog === "remove" && (
          <RemoveDialog
            client={client}
            screen={screen}
            community={community}
            member={open}
            name={open.name}
            onClose={close}
            onCancel={() => setOpen(open.card && members.has(open.id) ? { dialog: "member", id: open.id } : null)}
          />
        )}
      </DialogPart>
    </div>
  );
}

const NOBODY: Member[] = [];

const exactly = (m: Member | undefined) => (m ? nameExactly(m) : "Someone");
