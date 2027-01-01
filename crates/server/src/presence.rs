//! Who is connected, as members of a space are told of it, and which
//! accounts are in use.
//!
//! Everything that tells members who is here goes through this file, which
//! leaves out whoever appears offline (status.rs).

pub mod status;

use std::sync::Arc;
use std::time::Duration;

use moose_crypto::keys::PublicKey;
use moose_proto::v1::{self as pb, Hidden};

use crate::community::CommunityService;
use crate::{App, Outgoing};

/// How long members wait to be told of someone whose app may have yet to
/// say whether they appear offline.
const UNDECIDED: Duration = Duration::from_secs(10);
/// The same where the app said they do, and this server holds that they
/// don't: the app says so again once it is through reading.
const CONTRADICTED: Duration = Duration::from_secs(60);

/// One identity's signed-in connections to this process.
#[derive(Default)]
pub struct Here {
    connections: usize,
    /// Members are told of it, but where it appears offline.
    shown: bool,
    /// Its app said, signing in, that it appears offline.
    hidden: bool,
}

impl Here {
    pub fn connections(&self) -> usize {
        self.connections
    }

    pub(crate) fn shown(&self) -> bool {
        self.shown
    }
}

/// Whether `identity`'s app said, signing in to this process, that they
/// appear offline.
pub(crate) fn said_hidden(app: &App, identity: &PublicKey) -> bool {
    let here = app.presence.lock().expect("presence lock");
    here.get(identity).is_some_and(|h| h.hidden)
}

/// One signed-in connection, counted toward its identity's presence:
/// members hear when an identity's first connection opens and its last
/// one closes.
pub(crate) struct Connected {
    app: Arc<App>,
    identity: PublicKey,
    /// What lets members be told of it later, while that waits.
    undecided: Option<tokio::task::AbortHandle>,
}

impl Connected {
    /// `said`: what its app said, signing in, of appearing offline.
    pub(crate) async fn new(app: &Arc<App>, identity: PublicKey, said: Hidden) -> Self {
        let wait = undecided(app, &identity, said).await;
        {
            let mut all = app.presence.lock().expect("presence lock");
            let here = all.entry(identity).or_default();
            here.connections += 1;
            here.hidden |= said == Hidden::Yes;
            if !here.shown {
                app.events.withhold(identity, true);
            }
        }
        let undecided = match wait {
            None => {
                show(app, identity).await;
                None
            }
            Some(wait) => {
                let app = app.clone();
                let decided = tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    if !status::hides(&app, &identity).await {
                        for space in status::hosted(&app, &identity).await {
                            space.statuses.note_shown(&identity);
                        }
                    }
                    show(&app, identity).await;
                });
                Some(decided.abort_handle())
            }
        };
        Self {
            app: app.clone(),
            identity,
            undecided,
        }
    }
}

/// How long members aren't told yet of `identity`, signing in, if at all.
/// Stores that they appear offline where nothing is known.
async fn undecided(app: &App, identity: &PublicKey, said: Hidden) -> Option<Duration> {
    let spaces = status::hosted(app, identity).await;
    match said {
        Hidden::No => {
            if !status::hides(app, identity).await {
                for space in &spaces {
                    space.statuses.note_shown(identity);
                }
            }
            None
        }
        Hidden::Yes => {
            let mut contradicted = false;
            for space in &spaces {
                contradicted |= match space.statuses.hidden(identity) {
                    Some(hidden) => !hidden,
                    // Not stored: nothing may be told until it is.
                    None => !status::hide(app, space, identity).await.unwrap_or(false),
                };
            }
            contradicted.then_some(CONTRADICTED)
        }
        Hidden::NotKnown => {
            let known =
                !spaces.is_empty() && spaces.iter().all(|s| s.statuses.hidden(identity).is_some());
            (!known && !status::hides(app, identity).await).then_some(UNDECIDED)
        }
    }
}

/// Lets members be told of `identity` from now on, where that waited.
async fn show(app: &Arc<App>, identity: PublicKey) {
    let first = {
        let mut all = app.presence.lock().expect("presence lock");
        match all.get_mut(&identity) {
            Some(here) if !here.shown => {
                here.shown = true;
                app.events.withhold(identity, false);
                true
            }
            _ => false,
        }
    };
    if first {
        crate::bus::connection_opened(app, identity).await;
    }
}

/// `identity`'s app says that they don't appear offline.
pub(crate) async fn said_shown(app: &Arc<App>, identity: PublicKey) {
    if let Some(here) = (app.presence.lock().expect("presence lock")).get_mut(&identity) {
        here.hidden = false;
    }
    show(app, identity).await;
}

impl Drop for Connected {
    fn drop(&mut self) {
        if let Some(undecided) = &self.undecided {
            undecided.abort();
        }
        let told = {
            let mut all = self.app.presence.lock().expect("presence lock");
            match all.get_mut(&self.identity) {
                Some(here) if here.connections == 1 => {
                    let shown = here.shown;
                    all.remove(&self.identity);
                    self.app.events.withhold(self.identity, false);
                    shown
                }
                Some(here) => {
                    here.connections -= 1;
                    false
                }
                None => false,
            }
        };
        if told {
            let app = self.app.clone();
            let identity = self.identity;
            tokio::spawn(async move { crate::bus::connection_closed(&app, identity).await });
        }
    }
}

/// Whether `identity` is connected to this process, and members may know.
fn is_shown_here(app: &App, identity: &PublicKey) -> bool {
    let all = app.presence.lock().expect("presence lock");
    all.get(identity).is_some_and(Here::shown)
}

/// Tells the members, connected to this process, of the community and of
/// every conversation that `identity` belongs to that it came online or
/// went offline, but where it appears offline. The community's members
/// learn nothing of who uses the server's conversations.
pub(crate) async fn announce(app: &App, identity: PublicKey, online: bool) {
    let hides = status::hides(app, &identity).await;
    for space in status::hosted(app, &identity).await {
        app.events.room().await;
        // Meanwhile it may have come or gone again, which is told by itself:
        // this, told later, would be what members go on seeing. What Valkey
        // announces comes one after the other.
        if app.bus.is_none() && is_shown_here(app, &identity) != online {
            return;
        }
        tell(app, &space, identity, online, hides, false).await;
    }
}

/// Tells `space`'s members of `identity`, unless it appears offline there;
/// `everywhere`: on the other processes too.
async fn tell(
    app: &App,
    space: &CommunityService,
    identity: PublicKey,
    online: bool,
    hides: bool,
    everywhere: bool,
) {
    status::settle(app, space).await;
    let send = |out| {
        space.statuses.tell(&identity, online, hides, || {
            if everywhere {
                app.events.send(out);
            } else {
                app.events.send_here(out);
            }
        });
    };
    space.tell_members(event(identity, online), send).await;
}

/// `identity`, connected here, became a member of `space`: shown to its
/// members from now, unless it appears offline or that is yet to be said.
pub(crate) async fn joined(app: &App, space: &CommunityService, identity: PublicKey) {
    if status::opened(app, space, &identity).await {
        return;
    }
    let shown = {
        let all = app.presence.lock().expect("presence lock");
        all.get(&identity).is_some_and(Here::shown)
    };
    if shown {
        space.statuses.note_shown(&identity);
        tell(app, space, identity, true, false, true).await;
    }
}

/// The members of `space` who are connected and don't appear offline; none
/// where this server only keeps a copy, since who is there is its hub's to
/// tell.
pub(crate) async fn online(app: &App, space: &CommunityService) -> Vec<PublicKey> {
    if space.moved_refusal().await.is_some() {
        return Vec::new();
    }
    status::settle(app, space).await;
    let connected = crate::bus::connected(app).await.into_iter().collect();
    let mut online = space.members_among(&connected).await;
    let unknown = online.iter().copied();
    let unknown = unknown.filter(|m| space.statuses.hidden(m).is_none());
    let hiding = status::hiding(app, unknown.collect()).await;
    online.retain(|m| space.statuses.listed(m, hiding.contains(m)));
    online
}

// -- Accounts in use -----------------------------------------------------------

/// How long a connection that says nothing is waited for before it counts
/// as in use, and one that closed goes on counting as it did: one that is
/// made again meanwhile changes nothing for the account's other devices.
const USE_SETTLES: Duration = Duration::from_secs(5);

/// Whether one device of an account at home here is in use, as its
/// connection says (`SetIdle`). One that never says is, while connected.
pub(crate) struct InUse {
    app: Arc<App>,
    identity: PublicKey,
    counted: bool,
    /// When it counts, unless it says that it is idle.
    due: Option<tokio::time::Instant>,
}

impl InUse {
    pub(crate) fn new(app: &Arc<App>, identity: PublicKey) -> Self {
        Self {
            app: app.clone(),
            identity,
            counted: false,
            due: Some(tokio::time::Instant::now() + USE_SETTLES),
        }
    }

    pub(crate) fn set(&mut self, used: bool) {
        self.due = None;
        if used != self.counted {
            self.counted = used;
            count_use(&self.app, self.identity, used);
        }
    }

    /// Resolves once it counts for having said nothing.
    pub(crate) async fn settled(&self) {
        match self.due {
            Some(due) => tokio::time::sleep_until(due).await,
            None => std::future::pending().await,
        }
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        if self.counted {
            let (app, identity) = (self.app.clone(), self.identity);
            tokio::spawn(async move {
                tokio::time::sleep(USE_SETTLES).await;
                count_use(&app, identity, false);
            });
        }
    }
}

fn count_use(app: &App, identity: PublicKey, used: bool) {
    let mut all = app.in_use.lock().expect("in use lock");
    let count = all.entry(identity).or_insert(0);
    let before = *count;
    *count = if used {
        before + 1
    } else {
        before.saturating_sub(1)
    };
    let after = *count;
    if after == 0 {
        all.remove(&identity);
    }
    // Under the lock, so that changes go out as they were made.
    if (before == 0) != (after == 0) {
        crate::bus::use_changed(app, identity, used);
    }
}

/// The identities whose accounts are in use on this process.
pub(crate) fn in_use(app: &App) -> Vec<PublicKey> {
    let all = app.in_use.lock().expect("in use lock");
    all.keys().copied().collect()
}

/// Tells `identity`'s devices connected here whether any device of theirs
/// is in use.
pub(crate) fn tell_use(app: &App, identity: PublicKey, active: bool) {
    app.events.send_here(use_event(identity, active));
}

pub(crate) fn use_event(identity: PublicKey, active: bool) -> Arc<Outgoing> {
    let event = pb::event::Event::AccountActivity(pb::AccountActivity { active });
    Outgoing::to_identity(identity, event)
}

pub(crate) fn event(identity: PublicKey, online: bool) -> pb::event::Event {
    pb::event::Event::Presence(pb::Presence {
        identity: identity.as_bytes().to_vec(),
        online,
    })
}

/// Deletes what presence stored for `space`, in the caller's transaction.
pub(crate) async fn purge_space(
    tx: &mut sqlx::PgConnection,
    space: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM member_statuses WHERE space = $1")
        .bind(space)
        .execute(tx)
        .await?;
    Ok(())
}
