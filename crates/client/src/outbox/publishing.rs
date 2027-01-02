//! Publishing in libraries without saying who does: opening a release set,
//! uploading its files and finding one's own sets again.
//!
//! A set is opened by one PUBLISH token and two of this person's places
//! ([`tokens::place_info`]), which each of their devices draws anew from the
//! account secret. Its id and its secret are made here. The app keeps both as
//! one name, [`key`], so nothing of it has to be kept here. What is asked about
//! a set shows the secret, beside a pass that goes on as it is sent.
//!
//! UPLOAD_LARGE tokens are asked for as files are chosen, for more than they
//! need, so that their number says less. The first upload of a set pays for as
//! much of all its files as there are tokens for: what a set was paid stays
//! with it, while tokens end with the hour or with the next ban. Once an
//! hour's are used up, uploads wait for more.
//!
//! Nothing here goes signed in. A server that gives no tokens can only keep
//! people from publishing.

use std::collections::{BTreeMap, VecDeque};

use moose_core::community::Id;
use moose_core::permissions::Permissions;
use moose_core::secrets::{Secret, Secrets};
use moose_core::sets;
use moose_core::tokens::{self, Blinded, Class, LARGE_TOKEN_BYTES, Token};
use moose_core::wait;
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

use super::sealed::Upload;
use super::wallet::{Held, WINDOW_MS, in_batches};
use super::{Around, Outbox};
use crate::out::Out;
use crate::{Event, MAX_UNFINISHED_SETS, Pending, random_below};

/// Tokens that one upload shows at most: what one request holds.
const MOST_SHOWN: usize = 768;
/// How many of the newest account secrets places are asked by.
const PLACE_SECRETS: usize = 4;
/// Times the server may refuse what pays for a set or a file before the person
/// is told.
const REFUSALS: u8 = 3;

const WITHHELD: &str =
    "The server gives no anonymous publishing right now. Try again in a few minutes.";
const TOO_MANY: &str = "Finish or delete one of your unfinished releases first.";
const MAY_NOT: &str = "You can't publish here.";
const LATER: &str =
    "You've uploaded a lot lately. The rest goes up by itself as the server allows more.";

/// How the app names a set: its id and its secret.
fn key(set: &[u8; 16], secret: &[u8; 32]) -> Vec<u8> {
    [&set[..], secret].concat()
}

/// The id and the secret that `key` holds.
pub(crate) fn of_key(key: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    (key.len() == 48).then(|| (key[..16].to_vec(), key[16..].to_vec()))
}

/// A set to be opened.
#[derive(Clone, Debug)]
pub(crate) struct Opening {
    handle: u64,
    channel: Id,
    thread: u64,
    /// The version it adds to, 0 for none, and what would delete that.
    adds_to: u64,
    adds_secret: Vec<u8>,
    set: [u8; 16],
    secret: [u8; 32],
    /// What its files come to, sealed.
    bytes: u64,
    /// Which of this person's places to try, the next one last.
    places: Vec<usize>,
    payment: Option<pb::TokenPayment>,
    /// Whether tokens for its files were asked for.
    asked: bool,
    refusals: u8,
}

impl Opening {
    pub(crate) fn handle(&self) -> u64 {
        self.handle
    }
}

/// What this device knows of an open set.
#[derive(Debug, Default)]
struct Open {
    /// Bytes its tokens paid for that no file took.
    credit: u64,
    /// Bytes of files still to come, as far as known.
    planned: u64,
    /// The person was told that its files wait.
    told: bool,
}

/// How far asking for UPLOAD_LARGE tokens of a channel got.
#[derive(Debug, Default)]
struct Asking {
    /// The server gave none of the many asked for: just those needed are next.
    fewer: bool,
    /// Not before this, Unix ms.
    at: u64,
}

/// One engine's publishing.
#[derive(Debug, Default)]
pub(crate) struct Publishing {
    openings: VecDeque<Opening>,
    /// Files of sets that wait for tokens.
    uploads: VecDeque<Upload>,
    /// By the set's id.
    sets: BTreeMap<Vec<u8>, Open>,
    asking: BTreeMap<Id, Asking>,
    /// This person's places, by week.
    places: BTreeMap<u64, Places>,
    /// The places asked for with the tokens being fetched: for each week the
    /// asks, by the newest account secrets.
    places_asked: Vec<(u64, Vec<Asks>)>,
}

/// One week's.
struct Places(Vec<Token>);

/// One ask for a week's places, kept until its answer.
struct Asks(Blinded);

impl std::fmt::Debug for Places {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} places", self.0.len())
    }
}

impl std::fmt::Debug for Asks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} asked for", self.0.blinded.len())
    }
}

impl Publishing {
    /// Places came from a server that has another key now.
    pub(super) fn forget_places(&mut self) {
        self.places.clear();
    }
}

fn shown(t: &Token) -> pb::SendToken {
    pb::SendToken {
        input: t.input.to_vec(),
        output: t.output.clone(),
    }
}

/// `count`, or up to twice that.
fn generous(count: usize) -> usize {
    count + random_below(count as u64 + 1) as usize
}

impl Outbox {
    /// Whether this member may publish in `channel`, whatever slow mode is
    /// there.
    pub(super) fn publishes_in(&self, around: &Around<'_>, channel: Id) -> bool {
        self.seals_deletions(around, channel)
            && around.seen.may_send(channel)
            && around.community().is_some_and(|c| {
                c.channels.get(&channel).is_some_and(|ch| ch.library)
                    && c.channel_permissions(&around.seen.me, channel, around.clock.now)
                        .contains(Permissions::ATTACH_FILES)
            })
    }

    /// One PUBLISH token for each library this member may publish in, which
    /// every device asks for each hour.
    pub(super) fn publish_batches(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
        let channels = around.seen.text_channel_ids().into_iter();
        channels
            .filter(|&ch| self.publishes_in(around, ch))
            .map(|ch| (ch, Class::Publish, 1))
            .collect()
    }

    /// The weeks whose places a set opened now takes.
    fn weeks(around: &Around<'_>) -> [u64; 2] {
        let week = tokens::week(around.server_now());
        [week, week.saturating_sub(1)]
    }

    fn lacks_places(&self, around: &Around<'_>) -> bool {
        let places = &self.publishing.places;
        Self::weeks(around).iter().any(|w| !places.contains_key(w))
    }

    /// Asks for the places this device lacks, to go with a fetch of tokens.
    pub(super) fn ask_places(&mut self, around: &Around<'_>) -> Vec<pb::PlacesAsked> {
        self.publishing.places_asked.clear();
        if !self.lacks_places(around) || self.publish_batches(around).is_empty() {
            return Vec::new();
        }
        let weeks = Self::weeks(around);
        let space = around.session.space();
        self.publishing
            .places
            .retain(|week, _| weeks.contains(week));
        for week in weeks {
            if self.publishing.places.contains_key(&week) {
                continue;
            }
            let by = |s: &Secret| {
                let seed = sets::places(s, space, week);
                Asks(Blinded::drawn(seed, tokens::PLACES))
            };
            let asks = around.secrets.all().take(PLACE_SECRETS).map(by).collect();
            self.publishing.places_asked.push((week, asks));
        }
        let asked = self.publishing.places_asked.iter();
        asked
            .map(|(week, asks)| pb::PlacesAsked {
                week: *week,
                asks: (asks.iter())
                    .map(|a| pb::BlindedPlaces {
                        blinded: a.0.blinded.clone(),
                    })
                    .collect(),
            })
            .collect()
    }

    /// The places asked for came. Nothing is kept of a week the server gave none
    /// for, or not with the key it names.
    pub(super) fn places_came(
        &mut self,
        space: u64,
        server: &[u8; 32],
        answers: Vec<pb::IssuedPlaces>,
    ) {
        let asked = std::mem::take(&mut self.publishing.places_asked);
        for ((week, asks), given) in asked.into_iter().zip(answers) {
            let ask = asks.into_iter().nth(given.ask as usize);
            let (Some(Asks(ask)), Some(t)) = (ask, given.tokens) else {
                continue;
            };
            let info = tokens::place_info(space, week);
            if let Ok(got) = ask.finish(server, &info, &t.evaluated, &t.proof) {
                self.publishing.places.insert(week, Places(got));
            }
        }
    }

    /// Queues a set to open in `channel` for files of `bytes`, and answers its
    /// handle. `adds_to`: a version of this person's, and what would delete it.
    pub(crate) fn open_set(
        &mut self,
        account: &Secret,
        (channel, thread): (Id, u64),
        adds_to: Option<(u64, [u8; 32])>,
        bytes: u64,
    ) -> u64 {
        let handle = self.new_handle();
        let set = moose_core::keys::random_bytes();
        let mut places: Vec<usize> = (0..tokens::PLACES).collect();
        for i in (1..places.len()).rev() {
            places.swap(i, random_below(i as u64 + 1) as usize);
        }
        self.publishing.openings.push_back(Opening {
            handle,
            channel,
            thread,
            adds_to: adds_to.map_or(0, |(id, _)| id),
            adds_secret: adds_to.map_or_else(Vec::new, |(_, secret)| secret.to_vec()),
            set,
            secret: sets::secret(account, &set),
            bytes,
            places,
            payment: None,
            asked: false,
            refusals: 0,
        });
        handle
    }

    /// Whether this connection will never bring tokens, and so publishes nothing.
    fn publishes_nothing(&self, around: &Around<'_>) -> bool {
        around.session.signed_in() && (!self.sealing.on || self.sealing.refused)
    }

    /// Whether the tokens this device holds are of changes it has still to
    /// read.
    fn is_behind(&self, around: &Around<'_>) -> bool {
        let rights = around.community().map(|c| c.rights);
        rights.is_some_and(|rights| rights < self.sealing.rights)
    }

    /// Opens the sets that wait, as tokens and places for them are there.
    pub(crate) fn start_openings(&mut self, around: &Around<'_>, out: &mut Out) {
        while let Some(front) = self.publishing.openings.front() {
            if self.publishes_nothing(around) {
                self.next_opening_refused(out, WITHHELD);
                continue;
            }
            if !self.fetches_tokens(around) || self.is_behind(around) {
                return;
            }
            let (channel, asked, bytes) = (front.channel, front.asked, front.bytes);
            if !self.publishes_in(around, channel) {
                self.next_opening_refused(out, MAY_NOT);
                continue;
            }
            let paid = front.payment.as_ref();
            if !paid.is_some_and(|p| self.good_now(around, p)) {
                match self.held_plan(around, out, channel, Class::Publish, 1) {
                    Held::Yes => {
                        let payment = self.pay(channel, Class::Publish, 1);
                        self.publishing.openings[0].payment = payment;
                    }
                    Held::Coming => return,
                    Held::Later(until) => {
                        let wait = until.saturating_sub(around.clock.now_ms).div_ceil(1000);
                        let why =
                            format!("You've published a lot. Try again {}.", wait::after(wait));
                        self.next_opening_refused(out, &why);
                        continue;
                    }
                    Held::Lacking => {
                        self.next_opening_refused(out, WITHHELD);
                        continue;
                    }
                }
            }
            let lacks = self.lacks_places(around);
            if lacks || !asked {
                if self.is_fetching() {
                    return;
                }
                if lacks && asked {
                    self.next_opening_refused(out, WITHHELD);
                    continue;
                }
                self.publishing.openings[0].asked = true;
                let needs = tokens::tokens_for_large(bytes).max(1);
                let batches = in_batches(channel, Class::UploadLarge, generous(needs));
                let _ = self.fetch_tokens(around, out, batches);
                return;
            }
            let opening = self.publishing.openings.pop_front().expect("seen above");
            self.ask_open(around, out, opening);
        }
    }

    fn ask_open(&mut self, around: &Around<'_>, out: &mut Out, opening: Opening) {
        let [week, before] = Self::weeks(around);
        let nth = opening.places.last().copied().unwrap_or(0);
        let places = [week, before]
            .iter()
            .filter_map(|w| self.publishing.places.get(w)?.0.get(nth))
            .map(shown)
            .collect();
        let request = pb::OpenSet {
            channel: opening.channel,
            thread: opening.thread,
            adds_to: opening.adds_to,
            set: opening.set.to_vec(),
            secret: opening.secret.to_vec(),
            payment: opening.payment.clone(),
            week,
            places,
            adds_secret: opening.adds_secret.clone(),
        };
        let pending = Pending::OpenSet {
            opening: Box::new(opening),
        };
        out.ask(pending, Request::OpenSet(request));
    }

    fn next_opening_refused(&mut self, out: &mut Out, why: &str) {
        if let Some(Opening { handle, .. }) = self.publishing.openings.pop_front() {
            out.tell(Event::SetRefused {
                handle,
                why: why.into(),
            });
        }
    }

    /// The server opened a set.
    pub(crate) fn set_opened(&mut self, out: &mut Out, opening: &Opening, room: u32) {
        let open = Open {
            planned: opening.bytes,
            ..Default::default()
        };
        self.publishing.sets.insert(opening.set.to_vec(), open);
        out.tell(Event::SetOpened {
            handle: opening.handle,
            set: key(&opening.set, &opening.secret),
            room,
        });
    }

    /// The server didn't open a set: it is asked again with another place, or
    /// with new tokens, or the person is told why.
    pub(crate) fn set_refused(&mut self, out: &mut Out, mut opening: Opening, e: pb::Error) {
        let why = match e.code() {
            ErrorCode::AlreadyDone => {
                opening.places.pop();
                opening.places.is_empty().then(|| TOO_MANY.into())
            }
            ErrorCode::StaleToken | ErrorCode::NotPermitted => {
                if e.code() == ErrorCode::StaleToken {
                    self.sealing.clear_wallet();
                }
                // The week may have turned, or the server have another key.
                self.publishing.forget_places();
                opening.payment = None;
                opening.asked = false;
                opening.refusals += 1;
                (opening.refusals >= REFUSALS).then(|| WITHHELD.into())
            }
            _ => Some(e.message),
        };
        match why {
            Some(why) => out.tell(Event::SetRefused {
                handle: opening.handle,
                why,
            }),
            None => self.publishing.openings.push_front(opening),
        }
    }

    /// The sets that wait to be opened, which are forgotten.
    pub(crate) fn openings_dropped(&mut self) -> Vec<u64> {
        let waiting = self.publishing.openings.drain(..);
        waiting.map(|o| o.handle).collect()
    }

    pub(super) fn set_upload(&mut self, upload: Upload) {
        self.publishing.uploads.push_back(upload);
    }

    pub(super) fn set_uploads_dropped(&mut self) -> Vec<u64> {
        let waiting = self.publishing.uploads.drain(..);
        waiting.map(|u| u.handle).collect()
    }

    /// Announces the files of sets that are paid for, in turn.
    pub(crate) fn start_set_uploads(&mut self, around: &Around<'_>, out: &mut Out) {
        while let Some(front) = self.publishing.uploads.front() {
            let nothing = self.publishes_nothing(around);
            if !nothing && (!self.fetches_tokens(around) || self.is_behind(around)) {
                return;
            }
            let (channel, size) = (front.channel, front.size);
            let known = of_key(&front.set);
            let may = !nothing && self.publishes_in(around, channel);
            let (Some((set, secret)), true) = (known, may) else {
                let upload = self.publishing.uploads.pop_front().expect("seen above");
                out.tell(Event::UploadRefused {
                    handle: upload.handle,
                    message: if nothing { WITHHELD } else { MAY_NOT }.into(),
                });
                continue;
            };
            let open = self.publishing.sets.entry(set.clone()).or_default();
            let (credit, planned) = (open.credit, open.planned.max(size));
            let needs = tokens::tokens_for_large(size.saturating_sub(credit));
            let mut count = 0;
            if needs > 0 {
                let held = self.large_held(around, channel);
                if held < needs {
                    let all = tokens::tokens_for_large(planned.saturating_sub(credit));
                    self.fetch_large(around, out, (channel, &set), needs - held, all - held);
                    return;
                }
                self.publishing.asking.remove(&channel);
                let all = tokens::tokens_for_large(planned.saturating_sub(credit));
                count = all.min(held).min(MOST_SHOWN).max(needs);
            }
            let payment = (count > 0)
                .then(|| self.pay(channel, Class::UploadLarge, count))
                .flatten();
            let mut upload = self.publishing.uploads.pop_front().expect("seen above");
            upload.paid = count as u64 * LARGE_TOKEN_BYTES;
            let open = self.publishing.sets.entry(set.clone()).or_default();
            open.credit = (credit + upload.paid).saturating_sub(size);
            open.planned = planned - size;
            let request = pb::CreateUpload {
                channel,
                size,
                read_hash: upload.read_hash.clone(),
                payment,
                set,
                list: upload.list,
                set_secret: secret,
                pass: None,
            };
            let pending = Pending::Upload {
                handle: upload.handle,
                agreed: false,
                sealed: Some(Box::new(upload)),
            };
            out.ask(pending, Request::CreateUpload(request));
        }
    }

    /// How many UPLOAD_LARGE tokens of `channel` may be spent now.
    fn large_held(&mut self, around: &Around<'_>, channel: Id) -> usize {
        if !self.wallet_current(around) {
            self.sealing.clear_wallet();
        }
        let of = (channel, Class::UploadLarge);
        self.sealing.wallet.get(&of).map_or(0, Vec::len)
    }

    /// Asks for the tokens that the files of a set need: first for `all` of them
    /// and more, then for the `needs` of the next, and if the server gives
    /// those neither, again in some minutes.
    fn fetch_large(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        (channel, set): (Id, &[u8]),
        needs: usize,
        all: usize,
    ) {
        let now_ms = around.clock.now_ms;
        let asking = self.publishing.asking.entry(channel).or_default();
        if self.sealing.fetching.is_some() || now_ms < asking.at {
            return;
        }
        let none = self.sealing.unpaid.remove(&(channel, Class::UploadLarge));
        let used_up = none && asking.fewer;
        asking.fewer |= none;
        let fewer = asking.fewer;
        let used = self.sealing.used_up.remove(&(channel, Class::UploadLarge));
        if used_up || used.is_some() || self.sealing.withheld || !self.in_servers_hour(around) {
            self.publishing.asking.entry(channel).or_default().at = now_ms + WINDOW_MS;
            let open = self.publishing.sets.entry(set.to_vec()).or_default();
            if !std::mem::replace(&mut open.told, true) {
                out.fail(Some(channel), LATER);
            }
            return;
        }
        let count = if fewer { needs } else { generous(all) };
        let batches = in_batches(channel, Class::UploadLarge, count);
        let _ = self.fetch_tokens(around, out, batches);
    }

    /// When the files that wait ask for tokens again, Unix ms.
    pub(super) fn large_wakeup(&self, now_ms: u64) -> Option<u64> {
        let front = self.publishing.uploads.front()?;
        let asking = self.publishing.asking.get(&front.channel)?;
        Some(asking.at).filter(|at| *at > now_ms)
    }

    /// The server refused what paid for a file of a set: whether it is
    /// announced again.
    pub(super) fn set_upload_refused(&mut self, mut upload: Upload, code: ErrorCode) -> bool {
        let set = of_key(&upload.set).map(|(set, _)| set).unwrap_or_default();
        let open = self.publishing.sets.entry(set).or_default();
        open.planned += upload.size;
        open.credit = (open.credit + upload.size).saturating_sub(upload.paid);
        match code {
            ErrorCode::StaleToken => self.sealing.clear_wallet(),
            // Another device of this person's may have used what the set held.
            ErrorCode::NotPermitted => open.credit = 0,
            _ => return false,
        }
        upload.refusals += 1;
        if upload.refusals >= REFUSALS {
            return false;
        }
        self.publishing.uploads.push_front(upload);
        true
    }

    /// Of the sets open in a channel, this person's: each with its secret.
    pub(crate) fn own_sets(secrets: &Secrets, sets: &[pb::UnfinishedSet]) -> Vec<pb::OwnSet> {
        let of = |s: &pb::UnfinishedSet| {
            let id: [u8; 16] = s.set.as_slice().try_into().ok()?;
            let mut all = secrets.all().map(|account| sets::secret(account, &id));
            let secret = all.find(|secret| sets::holder(secret)[..] == s.holder)?;
            Some(pb::OwnSet {
                set: s.set.clone(),
                secret: secret.to_vec(),
            })
        };
        sets.iter()
            .filter_map(of)
            .take(MAX_UNFINISHED_SETS)
            .collect()
    }

    /// The server told of `sets`, of which this person's are named `own`: these
    /// by the names the app knows them by.
    pub(crate) fn sets_told(
        &mut self,
        own: &[pb::OwnSet],
        sets: Vec<pb::UnfinishedSet>,
    ) -> Vec<pb::UnfinishedSet> {
        let mut told = Vec::new();
        for mut set in sets {
            let Some(own) = own.iter().find(|o| o.set == set.set) else {
                continue;
            };
            let open = self.publishing.sets.entry(set.set.clone()).or_default();
            open.credit = set.credit;
            set.set.extend_from_slice(&own.secret);
            told.push(set);
        }
        told
    }

    /// The person gave a set up: its files that wait are refused.
    pub(crate) fn set_dropped(&mut self, out: &mut Out, key: &[u8]) {
        self.publishing.uploads.retain(|upload| {
            let stays = upload.set != key;
            if !stays {
                out.tell(Event::UploadRefused {
                    handle: upload.handle,
                    message: "It was given up.".into(),
                });
            }
            stays
        });
        self.set_done(key);
    }

    /// A set was published or given up.
    pub(crate) fn set_done(&mut self, key: &[u8]) {
        if let Some((set, _)) = of_key(key) {
            self.publishing.sets.remove(&set);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;

    use moose_core::tokens::{PERIOD_SECONDS, TokenKey};
    use moose_proto::Message as _;
    use moose_proto::v1::community_entry::Change;
    use moose_proto::v1::response::Result as Reply;

    use super::*;
    use crate::names::names_keys::Read;

    const HOUR: u64 = 500_000;
    const MIB: u64 = 1 << 20;

    pub(crate) fn opening() -> Opening {
        Opening {
            handle: 1,
            channel: 1,
            thread: 1,
            adds_to: 0,
            adds_secret: Vec::new(),
            set: [1; 16],
            secret: [2; 32],
            bytes: 1,
            places: vec![0],
            payment: None,
            asked: true,
            refusals: 0,
        }
    }

    /// A member of a community with a library, and the server it asks.
    struct Publisher {
        r: Read,
        library: Id,
        key: TokenKey,
        events: Vec<Event>,
    }

    /// What was asked for of tokens: of which class and how many, and how many
    /// weeks' places.
    type Fetched = (Vec<(Class, usize)>, usize);

    impl Publisher {
        fn new() -> Self {
            let mut r = Read::joined();
            let by = r.owner_key();
            let downloads = pb::CreateChannel {
                kind: pb::ChannelKind::Text.into(),
                name: "downloads".into(),
                library: true,
                ..Default::default()
            };
            r.write(&by, Change::CreateChannel(downloads), None);
            let found = r.log().channels.iter().find(|(_, c)| c.library);
            let library = *found.expect("it was made").0;
            r.e.outbox_mut().passes.needed = true;
            r.e.set_sealed_sending(true);
            // The hour's fixed batches are done with.
            r.e.outbox_mut().sealing.hourly = Some(HOUR);
            r.e.set_time((HOUR * PERIOD_SECONDS + 1_800) * 1_000);
            r.e.clear_queued_requests();
            r.e.take();
            r.e.take_sealed();
            Self {
                r,
                library,
                key: TokenKey::generate(),
                events: Vec::new(),
            }
        }

        /// What went out on the connection: nothing of a set ever.
        fn on_the_connection(&mut self) {
            self.r.e.pump();
            let (frames, events) = self.r.e.take();
            self.events.extend(events);
            for frame in frames {
                let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
                let asked = frame.request.unwrap();
                let of_a_set = matches!(
                    asked,
                    Request::OpenSet(_)
                        | Request::GetSets(_)
                        | Request::DropSet(_)
                        | Request::CreateUpload(_)
                        | Request::SendMessage(_)
                );
                assert!(!of_a_set, "{asked:?}");
            }
        }

        /// Answers each fetch of tokens with what `gives` says of a class.
        fn served(&mut self, gives: impl Fn(Class) -> bool) -> Vec<Fetched> {
            let mut all = Vec::new();
            loop {
                self.on_the_connection();
                let asked = self.r.e.inflight_requests().values();
                let asked = asked.into_iter().find_map(|(_, request)| match request {
                    Request::GetSendTokens(asked) => Some(asked.clone()),
                    _ => None,
                });
                let Some(asked) = asked else {
                    return all;
                };
                let rights = self.r.log().rights;
                let issued = |info: &[u8], blinded: &[Vec<u8>]| {
                    let issued = self.key.issue(info, blinded).unwrap();
                    pb::IssuedTokens {
                        evaluated: issued.evaluated,
                        proof: issued.proof,
                        ..Default::default()
                    }
                };
                let class = |b: &pb::TokenBatch| Class::from_u32(b.class).unwrap();
                let batches = asked.batches.iter().map(|b| {
                    if !gives(class(b)) {
                        return pb::IssuedTokens::default();
                    }
                    let info = tokens::info(0, class(b), b.channel, (rights, 0), HOUR);
                    issued(&info, &b.blinded)
                });
                let batches = batches.collect();
                let places = asked.places.iter().map(|p| pb::IssuedPlaces {
                    ask: 0,
                    tokens: Some(issued(&tokens::place_info(0, p.week), &p.asks[0].blinded)),
                });
                let answer = pb::SendTokens {
                    key: self.key.public().to_vec(),
                    rights,
                    ended: 0,
                    period: HOUR,
                    batches,
                    places: places.collect(),
                };
                let counts = asked.batches.iter().map(|b| (class(b), b.blinded.len()));
                all.push((counts.collect(), asked.places.len()));
                let waits = |p: &Pending| matches!(p, Pending::Tokens);
                self.r.answer(waits, Reply::SendTokens(answer));
            }
        }

        /// The requests posted since, by the engine's ids.
        fn posted(&mut self) -> Vec<(u64, Request)> {
            self.served(|_| true);
            self.r.e.take_sealed().into_iter().map(decoded).collect()
        }

        fn answer(&mut self, id: u64, reply: Reply) {
            let frame = pb::ServerFrame {
                space: 0,
                frame: Some(pb::server_frame::Frame::Response(pb::Response {
                    request_id: 0,
                    result: Some(reply),
                })),
            };
            let now_ms = self.r.e.now_ms();
            let taken = (self.r.e).receive_sealed(id, &frame.encode_to_vec(), now_ms);
            taken.unwrap();
        }

        fn refuse(&mut self, id: u64, code: ErrorCode) {
            let e = pb::Error {
                code: code.into(),
                ..Default::default()
            };
            self.answer(id, Reply::Error(e));
        }

        /// The events since the last call.
        fn told(&mut self) -> Vec<Event> {
            self.on_the_connection();
            std::mem::take(&mut self.events)
        }

        fn open(&mut self, bytes: u64) -> u64 {
            let (library, now_ms) = (self.library, self.r.e.now_ms());
            self.r.e.open_set(library, 5, None, bytes, now_ms)
        }

        /// The one set asked for.
        fn asked_to_open(&mut self) -> (u64, pb::OpenSet) {
            let posted = self.posted();
            let [(id, Request::OpenSet(open))] = &posted[..] else {
                panic!("posted {posted:?}");
            };
            (*id, open.clone())
        }

        /// A set for files of `bytes`, by the name the app knows it by.
        fn opened(&mut self, bytes: u64) -> Vec<u8> {
            let handle = self.open(bytes);
            let (id, open) = self.asked_to_open();
            let opened = pb::SetOpened {
                set: open.set.clone(),
                room: u32::MAX,
            };
            self.answer(id, Reply::SetOpened(opened));
            let set = [open.set, open.secret].concat();
            let event = Event::SetOpened {
                handle,
                set: set.clone(),
                room: crate::MAX_RELEASE_FILES,
            };
            assert_eq!(self.told(), [event]);
            set
        }

        fn upload(&mut self, set: &[u8], size: u64) -> u64 {
            let (library, now_ms) = (self.library, self.r.e.now_ms());
            let (hash, set) = (vec![1; 32], Some(set.to_vec()));
            (self.r.e).create_upload(library, size, hash, set, false, now_ms)
        }

        fn asked_to_upload(&mut self) -> (u64, pb::CreateUpload) {
            let posted = self.posted();
            let [(id, Request::CreateUpload(upload))] = &posted[..] else {
                panic!("posted {posted:?}");
            };
            (*id, upload.clone())
        }
    }

    fn decoded((id, frame): (u64, Vec<u8>)) -> (u64, Request) {
        let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
        assert_eq!((frame.request_id, frame.space), (0, 0));
        (id, frame.request.unwrap())
    }

    fn paid(c: &pb::CreateUpload) -> usize {
        c.payment.as_ref().map_or(0, |p| p.tokens.len())
    }

    #[test]
    fn a_set_opens_with_a_token_and_a_place_of_each_week_and_says_no_name() {
        let mut p = Publisher::new();
        p.open(200 * MIB);
        let fetched = p.served(|_| true);
        // With the tokens every app asks for each hour.
        let (first, places) = &fetched[0];
        let publish: Vec<_> = first.iter().filter(|b| b.0 == Class::Publish).collect();
        assert_eq!((publish, *places), (vec![&(Class::Publish, 1)], 2));
        // For four tokens' worth: that many, or up to twice.
        let (large, places) = &fetched[1];
        let [(Class::UploadLarge, count)] = large[..] else {
            panic!("asked for {large:?}");
        };
        assert!((4..=8).contains(&count) && *places == 0, "{count}");

        let sent: Vec<_> = p.r.e.take_sealed().into_iter().map(decoded).collect();
        let [(_, Request::OpenSet(open))] = &sent[..] else {
            panic!("posted {sent:?}");
        };
        assert_eq!((open.channel, open.thread), (p.library, 5));
        assert_eq!(open.payment.as_ref().unwrap().tokens.len(), 1);
        for (week, place) in [open.week, open.week - 1].into_iter().zip(&open.places) {
            let shown = Token {
                input: place.input.as_slice().try_into().unwrap(),
                output: place.output.clone(),
            };
            assert!(p.key.check(&tokens::place_info(0, week), &shown));
        }
    }

    #[test]
    fn a_taken_place_leaves_the_others_to_try() {
        let mut p = Publisher::new();
        let handle = p.open(1);
        let mut shown = BTreeSet::new();
        for _ in 0..tokens::PLACES {
            assert_eq!(p.told(), []);
            let (id, open) = p.asked_to_open();
            shown.insert(open.places[0].input.clone());
            p.refuse(id, ErrorCode::AlreadyDone);
        }
        assert_eq!(shown.len(), tokens::PLACES);
        assert_eq!(p.posted(), []);
        let why = TOO_MANY.into();
        assert_eq!(p.told(), [Event::SetRefused { handle, why }]);
    }

    #[test]
    fn a_set_refused_for_its_tokens_is_asked_for_with_others_and_then_given_up() {
        let mut p = Publisher::new();
        let handle = p.open(1);
        let mut paid = BTreeSet::new();
        for _ in 0..REFUSALS {
            let (id, open) = p.asked_to_open();
            paid.insert(open.payment.unwrap().tokens[0].input.clone());
            p.refuse(id, ErrorCode::StaleToken);
        }
        assert_eq!(paid.len(), usize::from(REFUSALS));
        assert_eq!(p.posted(), []);
        let why = WITHHELD.into();
        assert_eq!(p.told(), [Event::SetRefused { handle, why }]);
    }

    #[test]
    fn a_server_that_gives_no_tokens_keeps_sets_closed() {
        let mut p = Publisher::new();
        let handle = p.open(1);
        p.served(|class| class != Class::Publish);
        assert!(p.r.e.take_sealed().is_empty());
        let why = WITHHELD.into();
        assert_eq!(p.told(), [Event::SetRefused { handle, why }]);
    }

    #[test]
    fn a_sets_files_share_what_it_was_paid() {
        let mut p = Publisher::new();
        let set = p.opened(90 * MIB);
        p.upload(&set, 30 * MIB);
        let (_, first) = p.asked_to_upload();
        assert_eq!((&first.set[..], &first.set_secret[..]), set.split_at(16));
        assert_eq!(paid(&first), 2, "for all its files at once");
        let pass = first.pass.expect("whoever asks shows that they read here");
        assert_eq!(pass.tokens.len(), 1);

        p.upload(&set, 60 * MIB);
        let (id, second) = p.asked_to_upload();
        assert_eq!(paid(&second), 0);
        // Another device of this person's had used it.
        p.refuse(id, ErrorCode::NotPermitted);
        assert_eq!(paid(&p.asked_to_upload().1), 1);
    }

    #[test]
    fn files_past_an_hours_tokens_wait_for_more_and_the_person_is_told_once() {
        let mut p = Publisher::new();
        let set = p.opened(1);
        p.r.e.outbox_mut().sealing.wallet.clear();
        p.upload(&set, 1);
        let none = |class| class != Class::UploadLarge;
        assert_eq!(p.served(none).len(), 2, "for many, then for one");
        assert!(p.r.e.take_sealed().is_empty());
        let told = Event::Failed {
            channel: Some(p.library),
            message: LATER.into(),
            unsent: None,
        };
        assert_eq!(p.told(), [told]);
        assert!(p.served(none).is_empty(), "not asked again at once");

        let later = p.r.e.now_ms() + WINDOW_MS;
        p.r.e.tick(later);
        assert_eq!(p.served(none).len(), 1);
        assert_eq!(p.told(), []);
        p.r.e.tick(later + WINDOW_MS);
        assert_eq!(paid(&p.asked_to_upload().1), 1);
    }

    #[test]
    fn files_of_a_set_given_up_wait_no_longer() {
        let mut p = Publisher::new();
        let set = p.opened(1);
        p.r.e.outbox_mut().sealing.wallet.clear();
        let handle = p.upload(&set, 1);
        p.served(|class| class != Class::UploadLarge);
        p.told();
        let (library, now_ms) = (p.library, p.r.e.now_ms());
        p.r.e.drop_set(library, &set, Vec::new(), now_ms);
        let posted = p.posted();
        let [(id, Request::DropSet(drop))] = &posted[..] else {
            panic!("posted {posted:?}");
        };
        assert_eq!((&drop.set[..], &drop.secret[..]), set.split_at(16));
        assert!(drop.pass.is_some());
        p.answer(*id, Reply::Ok(pb::Empty {}));
        let message = "It was given up.".into();
        let refused = Event::UploadRefused { handle, message };
        assert_eq!(p.told(), [refused, Event::SetDropped { set }]);
    }

    #[test]
    fn ones_own_sets_are_found_by_their_secrets() {
        let mut p = Publisher::new();
        let (library, now_ms) = (p.library, p.r.e.now_ms());
        let id = [7; 16];
        let own = sets::secret(p.r.e.keys.secrets.newest(), &id);
        let set = |set: [u8; 16], secret: &[u8; 32]| pb::UnfinishedSet {
            set: set.to_vec(),
            holder: sets::holder(secret).to_vec(),
            ..Default::default()
        };
        let asks = |p: &mut Publisher| {
            let posted = p.posted();
            let [(id, Request::GetSets(g))] = &posted[..] else {
                panic!("posted {posted:?}");
            };
            assert!(g.pass.is_some());
            (*id, g.own.clone())
        };
        p.r.e.load_sets(library, now_ms);
        let (first, shown) = asks(&mut p);
        assert_eq!(shown, []);
        let others = set([8; 16], &[1; 32]);
        let sets = vec![others.clone(), set(id, &own)];
        p.answer(first, Reply::Sets(pb::Sets { sets }));
        let (second, shown) = asks(&mut p);
        let secret = own.to_vec();
        let set_id = id.to_vec();
        assert_eq!(
            shown,
            [pb::OwnSet {
                set: set_id,
                secret
            }]
        );
        let full = pb::UnfinishedSet {
            thread: 5,
            ..set(id, &own)
        };
        let sets = vec![others, full.clone()];
        p.answer(second, Reply::Sets(pb::Sets { sets }));
        let told = pb::UnfinishedSet {
            set: key(&id, &own),
            ..full
        };
        let (channel, sets) = (library, vec![told]);
        assert_eq!(p.told(), [Event::SetsRead { channel, sets }]);
    }

    #[test]
    fn a_set_asked_for_as_the_connection_goes_is_refused_not_forgotten() {
        let mut p = Publisher::new();
        let sent = p.open(1);
        assert_eq!(p.posted().len(), 1);
        // And one that still waits for tokens.
        let waiting = p.open(1);
        p.r.e.disconnected();
        let told = p.r.e.take().1.into_iter();
        let refused: Vec<u64> = told
            .filter_map(|event| match event {
                Event::SetRefused { handle, .. } => Some(handle),
                _ => None,
            })
            .collect();
        assert_eq!(refused, [sent, waiting]);
    }
}
