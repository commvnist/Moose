//! What files outside this server's community may take of the media cap: a
//! part is kept for the community, one of the rest for its members, and no
//! holder (a person, a server copied from) takes more than a share of what
//! is left, so that nobody's files, meant to or not, leave the others no
//! room.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moose_core::keys::PublicKey;
use sqlx::PgPool;

use crate::error::ServerError;
use crate::limits::Episodes;
use crate::media::hex;

/// The part of the cap files outside this server's community leave to it:
/// a quarter, so an owner whose people mostly write each other directly
/// still has most of the cap for that.
const COMMUNITY_PART: u64 = 4;
/// The part of the rest kept for members of the community, so accounts
/// anyone may open, or another server's copies, never leave them nothing
/// for their conversations: a quarter.
const MEMBERS_PART: u64 = 4;
/// What one member of the community may hold outside it, as a multiple of
/// what is free there then: one alone up to four fifths of it, two up to
/// 4/9 each.
const MEMBER_HOLDS: f64 = 4.0;
/// The same for someone who isn't a member (anyone who signed up, or a
/// contact from another server), of what isn't kept for members: a fifth
/// alone, 2 GB at the default cap, and twenty such accounts together leave
/// a sixth.
const OTHER_HOLDS: f64 = 0.25;
/// As `OTHER_HOLDS`, for all copies of conversations from one other server,
/// which may be the home of many people here: half alone.
const SERVER_HOLDS: f64 = 1.0;
/// How long the sums of files outside the community serve, and how long to
/// refuse by: over a million files, reading them takes a quarter of a
/// second.
const SUMS_KEPT: Duration = Duration::from_secs(10);
const SUMS_KEPT_TO_REFUSE: Duration = Duration::from_secs(3);
/// How long a server that already held more than the parts allow when it
/// first ran with them goes on taking files, so that its owner learns of it
/// first.
const FIRST_MONTH: Duration = Duration::from_secs(30 * 24 * 3600);
/// The file in the media folder noting since when there are parts.
const PARTS_SINCE: &str = ".parts-since";

/// Whose files outside the community are counted together.
pub enum Holder<'a> {
    /// What this person uploaded and hasn't sent yet, and whether they are
    /// in the community. In someone else's conversation, also what is in
    /// that one's conversations and whether they are: once sent, a file no
    /// longer says who uploaded it, and counts as theirs.
    Person(&'a PublicKey, bool, Option<(&'a PublicKey, bool)>),
    /// The files in copies from this server, as it sent them, and the
    /// member of the community the copy is charged to, if one is.
    Server(&'a str, Option<&'a PublicKey>),
}

impl Holder<'_> {
    /// Whether the files are a member's of this server's community.
    fn member(&self) -> bool {
        matches!(self, Self::Person(_, true, _) | Self::Server(_, Some(_)))
    }
}

impl std::fmt::Display for Holder<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Person(p, ..) => write!(f, "person {}", hex(p.as_bytes())),
            Self::Server(s, _) => write!(f, "server {s}"),
        }
    }
}

/// Why a file outside the community isn't taken.
pub enum NoRoom {
    /// Everything there is used.
    Full,
    /// The holder's share is.
    Share,
    /// The share of the person hosting the conversation is.
    HostsShare,
    /// What that share leaves to those who aren't members is, though the
    /// host is one.
    GuestsShare,
}

/// What is held outside the community: by all, by a holder, by the person
/// hosting the conversation, and by the account a copy is charged to.
#[derive(Clone, Copy, Default)]
struct Held {
    all: u64,
    own: u64,
    host: u64,
    account: u64,
}

/// What one holds, and of it what they held before there were parts.
#[derive(Clone, Copy, Default)]
struct Sum {
    all: u64,
    before: u64,
}

impl Sum {
    fn add(&mut self, size: u64, before: bool) {
        self.all += size;
        if before {
            self.before += size;
        }
    }
}

/// What files outside the community hold, as last read and with what was
/// taken since.
#[derive(Default)]
struct Sums {
    read_at: Option<Instant>,
    all: Sum,
    people: HashMap<Vec<u8>, Sum>,
    servers: HashMap<String, Sum>,
    accounts: HashMap<Vec<u8>, Sum>,
}

/// Bytes counted as a holder's, until they are kept or, dropped, taken
/// back: what wasn't stored in the end counts against no one.
pub struct Taken {
    shares: Arc<Shares>,
    /// The uploader, and the host where that is someone else.
    people: Vec<Vec<u8>>,
    server: Option<String>,
    account: Option<Vec<u8>>,
    size: u64,
    /// When the sums they were counted in were read.
    read_at: Option<Instant>,
}

impl Taken {
    /// They are stored.
    pub fn keep(mut self) {
        self.size = 0;
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut sums = self.shares.sums.lock().expect("sums lock");
        // Sums read since hold only what is stored.
        if self.size > 0 && sums.read_at == self.read_at {
            sums.change(self, |sum| sum.all = sum.all.saturating_sub(self.size));
        }
    }
}

impl Sums {
    /// Does `change` to each sum that `taken` counts in.
    fn change(&mut self, taken: &Taken, change: impl Fn(&mut Sum)) {
        change(&mut self.all);
        for person in &taken.people {
            change(self.people.entry(person.clone()).or_default());
        }
        if let Some(server) = &taken.server {
            change(self.servers.entry(server.clone()).or_default());
        }
        if let Some(account) = &taken.account {
            change(self.accounts.entry(account.clone()).or_default());
        }
    }

    /// What `holder` holds, where what was held before the parts doesn't
    /// count if `spared`.
    fn held(&self, holder: &Holder<'_>, spared: bool) -> Held {
        let of = |sum: Option<&Sum>| {
            let sum = sum.copied().unwrap_or_default();
            if spared {
                sum.all - sum.before
            } else {
                sum.all
            }
        };
        let person = |p: &PublicKey| of(self.people.get(p.as_bytes().as_slice()));
        let account = |a: &PublicKey| of(self.accounts.get(a.as_bytes().as_slice()));
        Held {
            all: self.all.all,
            own: match holder {
                Holder::Person(p, ..) => person(p),
                Holder::Server(s, _) => of(self.servers.get(*s)),
            },
            host: match holder {
                Holder::Person(_, _, Some((host, _))) => person(host),
                _ => 0,
            },
            account: match holder {
                Holder::Server(_, Some(a)) => account(a),
                _ => 0,
            },
        }
    }
}

/// The shares, and what is held of them.
pub struct Shares {
    pool: PgPool,
    /// All files together, sealed.
    cap: u64,
    /// When this server first ran with parts of the cap.
    since: Duration,
    sums: Mutex<Sums>,
    reading: tokio::sync::Mutex<()>,
    /// Who was refused for holding their share, so the owner is told once.
    refused: Episodes<String>,
}

impl Shares {
    pub async fn new(pool: PgPool, dir: &Path, cap: u64) -> Result<Arc<Self>, ServerError> {
        Ok(Arc::new(Self {
            pool,
            cap,
            since: parts_since(dir).await?,
            sums: Mutex::default(),
            reading: tokio::sync::Mutex::default(),
            refused: Episodes::default(),
        }))
    }

    /// Counts `size` more bytes outside the community as `holder`'s, if they
    /// fit beside what is there and within what `holder` may hold of it:
    /// from now on, so that of many at once no more are taken than fit.
    pub async fn take(
        self: &Arc<Self>,
        holder: &Holder<'_>,
        size: u64,
    ) -> Result<Result<Taken, NoRoom>, ServerError> {
        self.room(holder, size, |sums| self.count(sums, holder, size))
            .await
    }

    fn count(self: &Arc<Self>, sums: &mut Sums, holder: &Holder<'_>, size: u64) -> Taken {
        let key = |k: &PublicKey| k.as_bytes().to_vec();
        let (people, server, account) = match holder {
            Holder::Person(p, _, host) => {
                let host = host.map(|(host, _)| host);
                (
                    std::iter::once(*p).chain(host).map(key).collect(),
                    None,
                    None,
                )
            }
            Holder::Server(s, account) => (vec![], Some((*s).to_owned()), account.map(key)),
        };
        let taken = Taken {
            shares: self.clone(),
            people,
            server,
            account,
            size,
            read_at: sums.read_at,
        };
        sums.change(&taken, |sum| sum.add(size, false));
        taken
    }

    /// Whether [`Shares::take`] would take `size` more bytes of `holder`'s.
    pub async fn fit(
        self: &Arc<Self>,
        holder: &Holder<'_>,
        size: u64,
    ) -> Result<bool, ServerError> {
        Ok(self.room(holder, size, |_| ()).await?.is_ok())
    }

    /// Reads without the `media_usage` row's lock, so uploads never wait for
    /// each other's sums.
    async fn room<T>(
        self: &Arc<Self>,
        holder: &Holder<'_>,
        size: u64,
        take: impl Fn(&mut Sums) -> T,
    ) -> Result<Result<T, NoRoom>, ServerError> {
        // Most uploads stop here: were every file here this holder's, they
        // would still be within their share.
        let used: i64 = sqlx::query_scalar("SELECT bytes FROM media_usage")
            .fetch_one(&self.pool)
            .await?;
        let used = used as u64;
        let all_theirs = Held {
            all: used,
            own: used,
            host: used,
            account: used,
        };
        if self.fits(holder, size, used, all_theirs, false).is_ok() {
            let mut sums = self.sums.lock().expect("sums lock");
            return Ok(Ok(take(&mut sums)));
        }
        let mut no = NoRoom::Full;
        let mut held = Held::default();
        // A refusal goes by sums as they are now.
        for to_refuse in [false, true] {
            match self.age() {
                Some(age) if !to_refuse => {
                    if age >= SUMS_KEPT {
                        self.read_behind();
                    }
                }
                _ => self.read(SUMS_KEPT_TO_REFUSE).await?,
            }
            let mut sums = self.sums.lock().expect("sums lock");
            let past = self.was_past(&sums, holder.member());
            held = sums.held(holder, self.first_month());
            match self.fits(holder, size, used, held, past) {
                Ok(()) => return Ok(Ok(take(&mut sums))),
                Err(e) => no = e,
            }
        }
        let full = matches!(no, NoRoom::Full);
        let (whose, holds) = match (&no, holder) {
            (NoRoom::Full, _) => (String::new(), held.all),
            (
                NoRoom::HostsShare | NoRoom::GuestsShare,
                Holder::Person(_, _, Some((host, member))),
            ) => (Holder::Person(host, *member, None).to_string(), held.host),
            _ => (holder.to_string(), held.own),
        };
        if self.refused.first(whose.clone(), Instant::now()) {
            if full {
                tracing::warn!(
                    used = held.all,
                    of = self.part(holder.member()),
                    "files outside the community are refused: the media cap (MOOSE_MEDIA_MAX_GB) has no room left for them beside what is kept for the community and its members"
                );
            } else {
                tracing::warn!(
                    holder = whose,
                    holds,
                    used = held.all,
                    of = self.part(holder.member()),
                    "files outside the community are refused for one holder, who has their share of what is left; raise MOOSE_MEDIA_MAX_GB for more room"
                );
            }
        }
        Ok(Err(no))
    }

    /// What of the cap files outside the community may fill: a member's, or
    /// anyone else's.
    fn part(&self, member: bool) -> u64 {
        let outside = self.cap - self.cap / COMMUNITY_PART;
        if member {
            outside
        } else {
            outside - outside / MEMBERS_PART
        }
    }

    /// Whether the first month with parts is still under way: what anyone
    /// held before it doesn't count against them until it is over.
    fn first_month(&self) -> bool {
        since_epoch() < self.since + FIRST_MONTH
    }

    /// Whether the files outside the community filled more than the part
    /// for members, or for others, before there was one, and still may.
    fn was_past(&self, sums: &Sums, member: bool) -> bool {
        self.first_month() && sums.all.before > self.part(member)
    }

    /// Whether `size` more bytes of `holder`'s fit beside what is `held`
    /// outside the community, of `used` in all. Where that was `past` its
    /// part when the parts came, they have the whole cap for now.
    fn fits(
        &self,
        holder: &Holder<'_>,
        size: u64,
        used: u64,
        held: Held,
        past: bool,
    ) -> Result<(), NoRoom> {
        let part = if past {
            self.cap
        } else {
            // What would stay free, of the cap too: the community may have
            // filled more than the part kept for it.
            self.part(holder.member()).saturating_sub(held.all)
        };
        let free = part
            .min(self.cap.saturating_sub(used))
            .checked_sub(size)
            .ok_or(NoRoom::Full)? as f64;
        let within = |own: u64, holds: f64| own.saturating_add(size) as f64 <= free * holds;
        let person =
            |own: u64, member: bool| within(own, if member { MEMBER_HOLDS } else { OTHER_HOLDS });
        let fits = match holder {
            Holder::Person(_, member, host) => {
                if !person(held.own, *member) {
                    return Err(NoRoom::Share);
                }
                if let Some((_, host_member)) = host {
                    if !person(held.host, *host_member) {
                        return Err(NoRoom::HostsShare);
                    }
                    // Once sent, a file is only the host's: someone who
                    // isn't a member fills no more through a member's
                    // conversation than they may themselves.
                    if !*member && !person(held.host, false) {
                        return Err(NoRoom::GuestsShare);
                    }
                }
                true
            }
            // A stranger may have had a member's conversation copied: what
            // is charged to one member leaves the others room too.
            Holder::Server(_, account) => {
                within(held.own, SERVER_HOLDS)
                    && (account.is_none() || within(held.account, SERVER_HOLDS))
            }
        };
        if fits { Ok(()) } else { Err(NoRoom::Share) }
    }

    /// How long ago the sums were read, if they were.
    fn age(&self) -> Option<Duration> {
        let sums = self.sums.lock().expect("sums lock");
        sums.read_at.map(|at| at.elapsed())
    }

    /// Reads the sums again while those known serve on.
    fn read_behind(self: &Arc<Self>) {
        if self.reading.try_lock().is_err() {
            return;
        }
        let shares = self.clone();
        tokio::spawn(async move {
            if let Err(e) = shares.read(SUMS_KEPT).await {
                tracing::warn!(error = %e, "reading what files outside the community hold failed; tried again at the next upload");
            }
        });
    }

    /// Has the sums read within the last `within`, reading them if not.
    pub async fn read(&self, within: Duration) -> Result<(), ServerError> {
        let _reading = self.reading.lock().await;
        if self.age().is_some_and(|age| age < within) {
            return Ok(());
        }
        // A copied file never had an upload token; who the other server
        // says uploaded it, and when, is only its word. One with neither is
        // a copy's note of a file it lacks, and takes no room. A file in a
        // conversation is its host's, and until it is sent its uploader's too.
        type Row = (
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            Option<String>,
            Option<Vec<u8>>,
            bool,
            i64,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT CASE WHEN b.token_expires <> 0 AND (b.attached_at IS NULL OR coalesce(s.kind, 0) = 0)
                    THEN b.uploader END,
               CASE WHEN b.token_expires <> 0 AND s.kind <> 0 THEN s.creator END,
               CASE WHEN b.token_expires = 0 THEN s.moved_from END,
               CASE WHEN b.token_expires = 0 THEN s.creator END,
               CASE WHEN b.token_expires <> 0 THEN b.created_at
                    ELSE coalesce(extract(epoch FROM s.created_at)::bigint, 0) END < $1,
               sum(b.size)::bigint
             FROM blobs b LEFT JOIN spaces s ON s.id = b.space
             WHERE b.space <> 0 AND NOT b.removed AND NOT b.doomed
               AND (b.complete OR b.token_expires <> 0)
             GROUP BY 1, 2, 3, 4, 5",
        )
        .bind(self.since.as_secs() as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut sums = Sums {
            read_at: Some(Instant::now()),
            ..Sums::default()
        };
        for (person, host, server, account, before, size) in rows {
            let size = size as u64;
            sums.all.add(size, before);
            let host = host.filter(|host| person.as_ref() != Some(host));
            for person in person.into_iter().chain(host) {
                sums.people.entry(person).or_default().add(size, before);
            }
            if let Some(server) = server {
                sums.servers.entry(server).or_default().add(size, before);
            }
            if let Some(account) = account {
                sums.accounts.entry(account).or_default().add(size, before);
            }
        }
        *self.sums.lock().expect("sums lock") = sums;
        Ok(())
    }

    /// Tells the owner, at start and each day, where the files outside the
    /// community filled more than their part before there was one.
    pub async fn tell(&self) -> Result<(), ServerError> {
        self.read(SUMS_KEPT).await?;
        let (all, past) = {
            let sums = self.sums.lock().expect("sums lock");
            (sums.all.all, self.was_past(&sums, false))
        };
        let of = self.part(false);
        if past && all > of {
            let left = (self.since + FIRST_MONTH).saturating_sub(since_epoch());
            tracing::warn!(
                used = all,
                of,
                days_left = left.as_secs().div_ceil(86_400),
                "files in conversations fill more of the media cap than they may from this version on: three quarters, and nine sixteenths before those of people outside the community and copies from other servers are refused. They are still taken for the days left, and refused after that until they fit: raise MOOSE_MEDIA_MAX_GB if the disk has room"
            );
        }
        Ok(())
    }
}

fn since_epoch() -> Duration {
    Duration::from_secs(crate::gateway::now_seconds())
}

/// Since when this server has had parts of the cap, noted in its media
/// folder by the first version with them: there is nowhere else to tell it
/// from without changing the database.
async fn parts_since(dir: &Path) -> Result<Duration, ServerError> {
    let path = dir.join(PARTS_SINCE);
    let now = since_epoch();
    if let Ok(noted) = tokio::fs::read_to_string(&path).await
        && let Ok(at) = noted.trim().parse()
    {
        return Ok(Duration::from_secs(at).min(now));
    }
    tokio::fs::write(&path, now.as_secs().to_string()).await?;
    Ok(now)
}
