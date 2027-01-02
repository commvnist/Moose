//! What files outside this server's community may take of the media cap: a
//! part is kept for the community, one of the rest for its members, and no
//! person takes more than a share of what is left, so that nobody's files,
//! meant to or not, leave the others no room.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moose_crypto::keys::PublicKey;
use sqlx::PgPool;

use crate::error::ServerError;
use crate::limits::Episodes;
use crate::media::hex;
use crate::sent::{Sent, megabytes};
use crate::uploaders::Uploaders;

/// The part of the cap files outside this server's community leave to it:
/// a quarter, so an owner whose people mostly write each other directly
/// still has most of the cap for that.
const COMMUNITY_PART: u64 = 4;
/// The part of the rest kept for members of the community, so accounts
/// anyone may open never leave them nothing for their conversations: a
/// quarter.
const MEMBERS_PART: u64 = 4;
/// What one member of the community may hold outside it, as a multiple of
/// what is free there then: one alone up to four fifths of it, two up to
/// 4/9 each.
const MEMBER_HOLDS: f64 = 4.0;
/// The same for someone who isn't a member (anyone who signed up), of what
/// isn't kept for members: a fifth alone, 2 GB at the default cap, and twenty
/// such accounts together leave a sixth.
const OTHER_HOLDS: f64 = 0.25;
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

/// Whose files outside the community are counted together: what this person
/// uploaded, sent or not.
pub struct Holder<'a> {
    pub who: &'a PublicKey,
    /// Whether they are in the community.
    pub member: bool,
}

/// Why a file outside the community isn't taken.
pub enum NoRoom {
    /// Everything there is used.
    Full,
    /// The holder's share is.
    Share,
}

/// What is held outside the community: by all, and by a holder.
#[derive(Clone, Copy, Default)]
struct Held {
    all: u64,
    own: u64,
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
    /// By what the rows hold of them ([`crate::uploaders`]), and what was
    /// taken since by the account.
    people: HashMap<Vec<u8>, Sum>,
    /// What was taken since that the next reading may miss.
    taken: Vec<Counted>,
    /// Whether rows are being read just now.
    reading: bool,
    /// Whether these may count a file twice, stored as they were read.
    doubtful: bool,
}

/// What a [`Taken`] counts in.
struct Counted {
    nth: u64,
    person: Vec<u8>,
    size: u64,
    /// Stored while rows were being read, which may not have found it.
    stored: bool,
}

/// The bytes of every [`Taken`] there is, and of all there ever were.
#[derive(Clone, Copy, Default)]
struct Storing {
    now: u64,
    ever: u64,
    /// How many of them.
    times: u64,
}

/// Bytes counted as a holder's, until they are kept or, dropped, taken
/// back: what wasn't stored in the end counts against no one.
pub struct Taken {
    shares: Arc<Shares>,
    /// Which of the sums' `taken` it is.
    nth: u64,
    size: u64,
    kept: bool,
}

impl Taken {
    /// They are stored.
    pub fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut sums = self.shares.sums.lock().expect("sums lock");
        self.shares.storing.lock().expect("storing lock").now -= self.size;
        let Some(at) = sums.taken.iter().position(|t| t.nth == self.nth) else {
            return;
        };
        if self.kept && sums.reading {
            sums.taken[at].stored = true;
            return;
        }
        let taken = sums.taken.swap_remove(at);
        if !self.kept {
            sums.change(&taken, |sum| sum.all = sum.all.saturating_sub(taken.size));
        }
    }
}

impl Sums {
    /// Does `change` to each sum that `taken` counts in.
    fn change(&mut self, taken: &Counted, change: impl Fn(&mut Sum)) {
        change(&mut self.all);
        change(self.people.entry(taken.person.clone()).or_default());
    }

    /// Rows are about to be read: they hold all that is stored by now.
    fn reading(&mut self) {
        self.taken.retain(|taken| !taken.stored);
        self.reading = true;
        self.doubtful = !self.taken.is_empty();
    }

    /// Takes `read`, what the rows held, for these, with what was being
    /// stored meanwhile.
    fn now(&mut self, mut read: Sums) {
        for taken in &self.taken {
            read.change(taken, |sum| sum.add(taken.size, false));
        }
        read.taken = std::mem::take(&mut self.taken);
        read.taken.retain(|taken| !taken.stored);
        read.doubtful = self.doubtful;
        *self = read;
    }

    /// What the person whose uploads the rows hold as `theirs` holds, where
    /// what was held before the parts doesn't count if `spared`.
    fn held(&self, theirs: &[Vec<u8>], spared: bool) -> Held {
        let of = |sum: Option<&Sum>| {
            let sum = sum.copied().unwrap_or_default();
            if spared {
                sum.all.saturating_sub(sum.before)
            } else {
                sum.all
            }
        };
        Held {
            all: self.all.all,
            own: theirs.iter().map(|mark| of(self.people.get(mark))).sum(),
        }
    }
}

/// Files on their way from what their sender hasn't sent to what they sent,
/// as their message is stored: they count as the sender's meanwhile.
/// Dropped, the message wasn't stored, and they are unsent again.
pub struct Sending {
    shares: Arc<Shares>,
    who: PublicKey,
    size: u64,
    /// What of it the sums held as unsent, as read then, and by which mark.
    unsent: Vec<(Vec<u8>, u64)>,
    read_at: Option<Instant>,
}

impl Sending {
    /// The message is stored, at `now`, and goes at `expires_at`. Nobody
    /// waits for the sum to be added to.
    pub fn stored(mut self, expires_at: Option<i64>, now: u64) {
        let size = std::mem::take(&mut self.size);
        let (shares, who) = (self.shares.clone(), self.who);
        tokio::spawn(async move {
            let sum = megabytes(size, u64::from_le_bytes(crate::random_bytes()));
            let goes = crate::sent::goes(now, expires_at);
            shares.sent.add(&who, sum, goes, now).await;
            // Whoever read the sum before this has judged by it first.
            let _alone = shares.judging.write().await;
            shares.arrived(&who, size);
        });
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        if self.size == 0 {
            return;
        }
        self.shares.arrived(&self.who, self.size);
        let mut sums = self.shares.sums.lock().expect("sums lock");
        if sums.read_at == self.read_at {
            for (mark, unsent) in std::mem::take(&mut self.unsent) {
                sums.people.entry(mark).or_default().all += unsent;
            }
        }
    }
}

/// The files of a message its sender deleted.
#[derive(Debug)]
pub struct Freed {
    pub bytes: u64,
    /// When the message was stored, and when it would have gone by itself.
    pub stored_at: u64,
    pub expires_at: Option<i64>,
}

/// The shares, and what is held of them.
pub struct Shares {
    pool: PgPool,
    /// All files together, sealed.
    cap: u64,
    /// When this server first ran with parts of the cap.
    since: Duration,
    sums: Mutex<Sums>,
    storing: Mutex<Storing>,
    /// What each person sent in conversations, whose files no longer say so.
    pub sent: Sent,
    /// Whose the uploads are that aren't sent.
    pub uploaders: Uploaders,
    /// Bytes of each person's on their way there ([`Sending`]). Changed and
    /// read under the lock of `sums`.
    on_the_way: Mutex<HashMap<PublicKey, u64>>,
    /// Held from reading what someone sent until they are judged by it, so
    /// that nothing leaves `on_the_way` in between and counts nowhere.
    judging: tokio::sync::RwLock<()>,
    reading: tokio::sync::Mutex<()>,
    /// Who was refused for holding their share, so the owner is told once.
    /// Never logged.
    refused: Episodes<String>,
}

impl Shares {
    pub async fn new(pool: PgPool, dir: &Path, cap: u64) -> Result<Arc<Self>, ServerError> {
        Ok(Arc::new(Self {
            sent: Sent::new(pool.clone()),
            pool,
            cap,
            since: parts_since(dir).await?,
            sums: Mutex::default(),
            storing: Mutex::default(),
            uploaders: Uploaders::new(),
            on_the_way: Mutex::default(),
            judging: tokio::sync::RwLock::default(),
            reading: tokio::sync::Mutex::default(),
            refused: Episodes::default(),
        }))
    }

    /// Counts `size` more bytes outside the community as `holder`'s, if they
    /// fit at `now` beside what is there and within what `holder` may hold of it:
    /// from now on, so that of many at once no more are taken than fit. Reads
    /// without the `media_usage` row's lock, so uploads never wait for each
    /// other's sums.
    pub async fn take(
        self: &Arc<Self>,
        holder: &Holder<'_>,
        size: u64,
        now: u64,
    ) -> Result<Result<Taken, NoRoom>, ServerError> {
        // Most uploads stop here: were every file here this holder's, they
        // would still be within their share, those being stored included.
        let before = *self.storing.lock().expect("storing lock");
        let used: i64 = sqlx::query_scalar("SELECT bytes FROM media_usage")
            .fetch_one(&self.pool)
            .await?;
        let used = used as u64;
        {
            let mut sums = self.sums.lock().expect("sums lock");
            let since = self.storing.lock().expect("storing lock").ever - before.ever;
            let most = used + before.now + since;
            let all_theirs = Held {
                all: most,
                own: most,
            };
            if self.fits(holder, size, used, all_theirs, false).is_ok() {
                return Ok(Ok(self.count(&mut sums, holder, size)));
            }
        }
        let mut no = NoRoom::Full;
        let mut held = Held::default();
        // A refusal goes by sums as they are now.
        for within in [None, Some(SUMS_KEPT_TO_REFUSE), Some(Duration::ZERO)] {
            match (within, self.age()) {
                (None, Some(age)) => {
                    if age >= SUMS_KEPT {
                        self.read_behind();
                    }
                }
                _ => self.read(within.unwrap_or(SUMS_KEPT_TO_REFUSE)).await?,
            }
            let theirs = self.uploaders.marks(holder.who).theirs;
            let _judging = self.judging.read().await;
            let sent = self.sent.by(holder.who, now).await;
            let mut sums = self.sums.lock().expect("sums lock");
            let past = self.was_past(&sums, holder.member, now);
            held = sums.held(&theirs, self.first_month(now));
            let way = self.way().get(holder.who).copied().unwrap_or_default();
            held.own = held.own.saturating_add(sent).saturating_add(way);
            // What they sent may be gone, deleted by others: they are
            // refused for no more than conversations hold just now.
            let most = held.all.saturating_add(way);
            let again = held.own > most || sums.doubtful;
            if within == Some(Duration::ZERO) {
                held.own = held.own.min(most);
            }
            match self.fits(holder, size, used, held, past) {
                Ok(()) => return Ok(Ok(self.count(&mut sums, holder, size))),
                Err(e) => no = e,
            }
            if within.is_some() && !again {
                break;
            }
        }
        let full = matches!(no, NoRoom::Full);
        let whose = match full {
            true => String::new(),
            false => hex(holder.who.as_bytes()),
        };
        if self.refused.first(whose, Instant::now()) {
            if full {
                tracing::warn!(
                    used = held.all,
                    of = self.part(holder.member),
                    "files outside the community are refused: the media cap (MOOSE_MEDIA_MAX_GB) has no room left for them beside what is kept for the community and its members"
                );
            } else {
                tracing::warn!(
                    used = held.all,
                    of = self.part(holder.member),
                    "files outside the community are refused for one person, who has their share of what is left; raise MOOSE_MEDIA_MAX_GB for more room"
                );
            }
        }
        Ok(Err(no))
    }

    fn count(self: &Arc<Self>, sums: &mut Sums, holder: &Holder<'_>, size: u64) -> Taken {
        let nth = {
            let mut storing = self.storing.lock().expect("storing lock");
            storing.now += size;
            storing.ever += size;
            storing.times += 1;
            storing.times
        };
        let counted = Counted {
            nth,
            person: holder.who.as_bytes().to_vec(),
            size,
            stored: false,
        };
        sums.change(&counted, |sum| sum.add(size, false));
        sums.taken.push(counted);
        Taken {
            shares: self.clone(),
            nth,
            size,
            kept: false,
        }
    }

    /// Counts `size` bytes `who` uploaded as sent in a conversation, from
    /// before the message with them is stored ([`Sending::stored`]).
    pub fn sending(self: &Arc<Self>, who: &PublicKey, size: u64) -> Sending {
        let mut sums = self.sums.lock().expect("sums lock");
        let read_at = sums.read_at;
        let mut left = size;
        let mut unsent = Vec::new();
        for mark in self.uploaders.marks(who).theirs {
            if let Some(sum) = sums.people.get_mut(&mark) {
                let of_it = left.min(sum.all.saturating_sub(sum.before));
                sum.all -= of_it;
                left -= of_it;
                unsent.push((mark, of_it));
            }
        }
        *self.way().entry(*who).or_default() += size;
        Sending {
            shares: self.clone(),
            who: *who,
            size,
            unsent,
            read_at,
        }
    }

    /// The bytes of what `who` is sending that no sum counts yet.
    pub fn on_the_way(&self, who: &PublicKey) -> u64 {
        self.way().get(who).copied().unwrap_or_default()
    }

    fn way(&self) -> std::sync::MutexGuard<'_, HashMap<PublicKey, u64>> {
        self.on_the_way.lock().expect("on the way lock")
    }

    fn arrived(&self, who: &PublicKey, size: u64) {
        let _sums = self.sums.lock().expect("sums lock");
        let mut way = self.way();
        if let Some(left) = way.get_mut(who) {
            *left = left.saturating_sub(size);
            if *left == 0 {
                way.remove(who);
            }
        }
    }

    /// `who` deleted `files` they had sent in a conversation, at `now`.
    pub fn deleted(self: &Arc<Self>, who: &PublicKey, files: Vec<Freed>, now: u64) {
        let (shares, who) = (self.clone(), *who);
        tokio::spawn(async move {
            for file in files {
                let sum = megabytes(file.bytes, u64::from_le_bytes(crate::random_bytes()));
                let goes = crate::sent::goes(file.stored_at, file.expires_at);
                shares.sent.add(&who, -sum, goes, now).await;
            }
        });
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
    fn first_month(&self, now: u64) -> bool {
        Duration::from_secs(now) < self.since + FIRST_MONTH
    }

    /// Whether the files outside the community filled more than the part
    /// for members, or for others, before there was one, and still may.
    fn was_past(&self, sums: &Sums, member: bool, now: u64) -> bool {
        self.first_month(now) && sums.all.before > self.part(member)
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
            self.part(holder.member).saturating_sub(held.all)
        };
        let free = part
            .min(self.cap.saturating_sub(used))
            .checked_sub(size)
            .ok_or(NoRoom::Full)? as f64;
        let holds = match holder.member {
            true => MEMBER_HOLDS,
            false => OTHER_HOLDS,
        };
        let fits = held.own.saturating_add(size) as f64 <= free * holds;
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
        // One sent in a conversation names nobody, and is among all of them
        // alone.
        type Row = (Option<Vec<u8>>, bool, i64);
        self.sums.lock().expect("sums lock").reading();
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT nullif(uploader, ''), created_at < $1, sum(size)::bigint FROM blobs
             WHERE space <> 0 AND NOT removed AND NOT doomed GROUP BY 1, 2",
        )
        .bind(self.since.as_secs() as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut sums = Sums {
            read_at: Some(Instant::now()),
            ..Sums::default()
        };
        for (person, before, size) in rows {
            let size = size as u64;
            sums.all.add(size, before);
            if let Some(person) = person {
                sums.people.entry(person).or_default().add(size, before);
            }
        }
        self.sums.lock().expect("sums lock").now(sums);
        Ok(())
    }

    /// Tells the owner, at start and each day, where the files outside the
    /// community filled more than their part before there was one.
    pub async fn tell(&self) -> Result<(), ServerError> {
        self.read(SUMS_KEPT).await?;
        let (all, past) = {
            let sums = self.sums.lock().expect("sums lock");
            (
                sums.all.all,
                self.was_past(&sums, false, crate::gateway::now_seconds()),
            )
        };
        let of = self.part(false);
        if past && all > of {
            let left = (self.since + FIRST_MONTH).saturating_sub(since_epoch());
            tracing::warn!(
                used = all,
                of,
                days_left = left.as_secs().div_ceil(86_400),
                "files in conversations fill more of the media cap than they may from this version on: three quarters, and nine sixteenths before those of people outside the community are refused. They are still taken for the days left, and refused after that until they fit: raise MOOSE_MEDIA_MAX_GB if the disk has room"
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Files from before there were parts that were taken off again leave
    /// less than what is noted as from before.
    #[tokio::test]
    async fn less_than_was_there_before_the_parts_counts_as_nothing() {
        let shares = shares().await;
        let who = moose_crypto::keys::SigningKey::from_seed(&[1; 32]).public();
        let sum = Sum { all: 5, before: 9 };
        let key = who.as_bytes().to_vec();
        shares.sums.lock().unwrap().people.insert(key, sum);
        let sending = shares.sending(&who, 3);
        assert_eq!(sending.unsent, [(who.as_bytes().to_vec(), 0)]);
        let held = |sums: &Sums| sums.held(&[who.as_bytes().to_vec()], true).own;
        assert_eq!(held(&shares.sums.lock().unwrap()), 0);
    }

    /// Files are stored while the rows are read, which may find them or not:
    /// they count either way, until taken back or read again.
    #[tokio::test]
    async fn a_file_taken_while_the_sums_are_read_counts() {
        let shares = shares().await;
        let who = moose_crypto::keys::SigningKey::from_seed(&[1; 32]).public();
        let holder = Holder {
            who: &who,
            member: false,
        };
        let sums = || shares.sums.lock().unwrap();
        let take = |size| shares.count(&mut sums(), &holder, size);
        let (before, dropped) = (take(1), take(2));
        take(4).keep();
        sums().reading();
        before.keep();
        take(8).keep();
        let storing = take(16);
        // Only the 4 were there when the rows were read.
        let mut read = Sums::default();
        read.all.add(4, false);
        sums().now(read);
        assert_eq!(sums().all.all, 4 + 1 + 2 + 8 + 16);
        drop(dropped);
        assert_eq!(sums().all.all, 4 + 1 + 8 + 16);
        storing.keep();
        assert!(sums().taken.is_empty());
        assert_eq!(sums().people[who.as_bytes().as_slice()].all, 1 + 8 + 16);
    }

    async fn shares() -> Arc<Shares> {
        // No database answers there: what asks it fails soon.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(100))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .unwrap();
        let dir = std::env::temp_dir().join(hex(&crate::random_bytes::<8>()));
        std::fs::create_dir(&dir).unwrap();
        let shares = Shares::new(pool, &dir, 1_000_000_000).await.unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        shares
    }

    /// Whoever read the sum of what someone sent before a file was added to
    /// it finds the file still on its way.
    #[tokio::test]
    async fn a_sent_file_stays_on_its_way_while_its_sender_is_judged() {
        let shares = shares().await;
        let who = moose_crypto::keys::SigningKey::from_seed(&[1; 32]).public();
        let judging = shares.judging.read().await;
        shares.sending(&who, 20_000_000).stored(None, 0);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(shares.way().get(&who), Some(&20_000_000));
        drop(judging);
        for _ in 0..100 {
            if shares.way().is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("still on its way");
    }
}
