//! A server in memory that orders and keeps what the engines ask it to, so
//! that an engine under test holds real groups and gets real answers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};

use moose_client::Engine;
use moose_crypto::keys::{PublicKey, SigningKey};
use moose_crypto::tokens::{self, Class, TokenKey};
use moose_e2ee::encryption::{
    Assignment, GroupMode, ReaderTracker, commit_frame, key_package_ref, parse_group_id,
};
use moose_identity::chain::{AccountState, Offer};
use moose_log::community::{
    ChannelKind, Community, Effect, EntryError, MESSAGE_TIMER, decode_entry, entry_hash,
    invite_code_hash,
};
use moose_proto::Message;
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::event::Event;
use moose_proto::v1::response::Result as Answer;
use moose_proto::v1::server_frame::Frame;
use moose_proto::v1::{self as pb, ErrorCode, Signed};

use crate::log::{Log, PROVEN_CODE};
use crate::people::{PEOPLE, Person, people};
use crate::reach::{reached, variant};

/// A group's commits as they were ordered.
#[derive(Clone, Default)]
struct Ordered {
    epoch: u64,
    head: u64,
    start: u64,
    commits: Vec<(pb::GroupCommit, pb::Welcome)>,
}

#[derive(Clone, Default)]
struct Packages {
    each: Vec<Vec<u8>>,
    last_resort: Vec<u8>,
}

#[derive(Clone)]
pub struct Hub {
    /// Everybody's chain as it knows it, by their account.
    chains: BTreeMap<Vec<u8>, Arc<AccountState>>,
    /// None before a community is founded.
    pub log: Option<Log>,
    tracker: ReaderTracker,
    assignment: Assignment,
    /// By their names.
    groups: BTreeMap<u64, Ordered>,
    segments: Vec<pb::Segment>,
    packages: BTreeMap<Vec<u8>, Packages>,
    pub messages: Vec<pb::StoredMessage>,
    /// By the device a copy is for.
    pub reports: Vec<(Vec<u8>, pb::Report)>,
    report_keys: Vec<Signed>,
    /// Each member's, sealed, after its tag, by their key.
    statuses: BTreeMap<Vec<u8>, (u64, Vec<u8>)>,
    hidden: BTreeSet<Vec<u8>>,
    tags: u64,
    /// What it says to a member who gives it an entry it lacks, if it
    /// doesn't take it.
    pub refuses: Option<ErrorCode>,
    /// Whether it gives nobody any entries.
    pub fails: bool,
}

fn refused(code: ErrorCode) -> Answer {
    Answer::Error(pb::Error {
        code: code as i32,
        message: "No.".into(),
        ..Default::default()
    })
}

fn done() -> Answer {
    Answer::Ok(pb::Empty {})
}

impl Hub {
    pub fn new(log: Option<&Log>, mode: GroupMode) -> Self {
        let chains = people().iter().map(|p| (p.id(), p.chain().clone()));
        let mut hub = Hub {
            chains: chains.collect(),
            log: None,
            tracker: ReaderTracker::default(),
            assignment: Assignment::new(mode),
            groups: BTreeMap::new(),
            segments: vec![],
            packages: BTreeMap::new(),
            messages: vec![],
            reports: vec![],
            report_keys: vec![],
            statuses: BTreeMap::new(),
            hidden: BTreeSet::new(),
            tags: 0,
            refuses: None,
            fails: false,
        };
        for entry in log.iter().flat_map(|log| &log.entries) {
            hub.append(entry, None).expect("the fixed log stands");
        }
        if let (Some(held), Some(log)) = (&mut hub.log, log) {
            held.time = log.time;
        }
        hub
    }

    /// Passes to read with, to whoever asks, and no other tokens.
    fn passes(&self, asked: &pb::GetSendTokens, now: u64) -> Answer {
        static KEY: LazyLock<TokenKey> = LazyLock::new(TokenKey::generate);
        let Some(log) = self.state() else {
            return refused(ErrorCode::Unavailable);
        };
        let period = tokens::period(now);
        let issued = asked.batches.iter().map(|batch| {
            let class = Class::from_u32(batch.class).filter(|class| class.is_pass());
            let issued = class.and_then(|class| {
                let info = tokens::info(0, class, batch.channel, (log.rights, 0), period);
                KEY.issue(&info, &batch.blinded).ok()
            });
            issued.map_or_else(Default::default, |issued| pb::IssuedTokens {
                evaluated: issued.evaluated,
                proof: issued.proof,
                ..Default::default()
            })
        });
        Answer::SendTokens(pb::SendTokens {
            key: KEY.public().to_vec(),
            rights: log.rights,
            ended: 0,
            period,
            batches: issued.collect(),
            places: vec![],
        })
    }

    fn state(&self) -> Option<&Community> {
        self.log.as_ref().map(|log| &log.state)
    }

    pub fn chain(&self, who: &Person) -> &Arc<AccountState> {
        &self.chains[&who.id()]
    }

    /// Takes steps of an account from wherever they come, and gives those the
    /// account has after the last that both hold. None where they begin after
    /// what is held or don't stand.
    pub fn take_steps(&mut self, given: &pb::Account) -> Option<pb::Account> {
        let held = self.chains.get_mut(&given.account)?;
        if let Offer::Newer(next) | Offer::Replaces(next) = held.offer(&given.steps).ok()? {
            *held = Arc::new(next);
        }
        let first = given.steps.first();
        let first = first.and_then(|s| pb::AccountStep::decode(s.body.as_slice()).ok());
        let from = first.map_or(0, |step| step.number as usize);
        let own = held.steps().iter().skip(from);
        let same = own.zip(&given.steps).take_while(|(a, b)| a.body == b.body);
        let skip = from + same.count();
        Some(held.to_proto(skip))
    }

    /// Takes the log's next entry and tells which groups it leaves behind;
    /// one made `now` must hold by the rules for new ones.
    pub fn append(&mut self, entry: &Signed, now: Option<u64>) -> Result<Vec<Event>, EntryError> {
        let effect = match &mut self.log {
            None => {
                let (state, _) = Community::found(entry)?;
                self.log = Some(Log {
                    entries: vec![],
                    time: state.head_time,
                    state,
                });
                Effect::AccessChanged
            }
            Some(log) => {
                if now.is_some() {
                    log.state.check_new(entry)?;
                }
                log.state.apply(entry)?.effect
            }
        };
        let log = self.log.as_mut().expect("just made");
        log.entries.push(entry.clone());
        log.time = log.time.max(log.state.head_time);
        if let Some(Change::Account(steps)) = decode_entry(&entry.body).and_then(|e| e.change) {
            self.take_steps(&steps);
        }
        let log = self.log.as_ref().expect("just made");
        let changed = self.tracker.observe(&log.state, &effect, &|_| None);
        let change = self.assignment.update(&log.state, &self.tracker, &changed);
        let behind = change.changed.iter().chain(&change.started);
        let head = log.state.head_sequence;
        let mut events = vec![Event::EntryAppended(entry.clone())];
        events.extend(behind.filter_map(|&group| {
            let channel = *self.assignment.group(group)?.channels.first()?;
            let readers = self.assignment.readers(&self.tracker, group)?;
            // The first of the people commits at once.
            let first = |p: &&Person| readers.devices.contains_key(&p.device.public());
            let ranked = people().iter().filter(first);
            Some(Event::GroupBehind(pb::GroupBehind {
                channel,
                head_sequence: head,
                group: self.named(group),
                ranked: ranked.map(|p| p.device.public().to_vec()).collect(),
            }))
        }));
        Ok(events)
    }

    /// `group` as messages name it.
    fn named(&self, group: u64) -> u64 {
        match self.assignment.mode() {
            GroupMode::Shared => group,
            GroupMode::PerChannel => 0,
        }
    }

    fn group(&self, channel: u64, group: u64) -> Option<u64> {
        if group != 0 {
            Some(group)
        } else {
            self.assignment.group_of(channel)
        }
    }

    pub fn head(&self) -> Option<pb::Head> {
        let state = self.state()?;
        let hash = invite_code_hash(PROVEN_CODE);
        let keyed = state.invites.get(&hash);
        Some(pb::Head {
            root_hash: state.root_hash.to_vec(),
            sequence: state.head_sequence,
            hash: state.head_hash.to_vec(),
            invite_keyed: keyed.is_some_and(|invite| invite.code_key.is_some()),
        })
    }

    fn ready(&self, who: &Person) -> pb::Ready {
        let own = self.packages.get(who.device.public().as_bytes().as_slice());
        let own = own.cloned().unwrap_or_default();
        pb::Ready {
            session: vec![1; 8],
            member: self
                .state()
                .is_some_and(|state| state.is_member(&who.public())),
            head: self.head(),
            needs_founding: self.log.is_none(),
            shared_groups: self.assignment.mode() == GroupMode::Shared,
            last_resort_held: key_package_ref(&own.last_resort).unwrap_or_default(),
            key_packages_held: own.each.len() as u32,
            message_timer: true,
            statuses: true,
            hidden: self.hidden.contains(&who.id()),
            server_time: self.log.as_ref().map_or(0, |log| log.time),
            account_number: self.chain(who).number(),
            account_head: self.chain(who).head().to_vec(),
            ..Default::default()
        }
    }

    /// Answers `who`'s request at `now` (Unix seconds), and tells what
    /// everybody then hears.
    pub fn answer(&mut self, who: &Person, request: Request, now: u64) -> (Answer, Vec<Event>) {
        let mut events = vec![];
        let not_found = || refused(ErrorCode::NotFound);
        let answer = match request {
            Request::Auth(a) => {
                self.take_steps(&pb::Account {
                    account: a.account,
                    steps: a.steps,
                });
                if self.chain(who).device(&who.device.public()).is_some() {
                    Answer::Ready(self.ready(who))
                } else {
                    Answer::Error(pb::Error {
                        code: ErrorCode::DeviceRevoked as i32,
                        account: Some(self.chain(who).to_proto(0)),
                        ..Default::default()
                    })
                }
            }
            Request::OpenSpace(_) => Answer::Ready(self.ready(who)),
            Request::GetSteps(g) => {
                let held = self.chains.get(&g.account);
                let held = held.map(|held| held.to_proto(g.skip as usize));
                Answer::Account(held.unwrap_or_default())
            }
            Request::GiveSteps(g) => match self.take_steps(&g.account.unwrap_or_default()) {
                Some(beyond) => Answer::Account(beyond),
                None => refused(ErrorCode::StaleHead),
            },
            Request::GetHead(_) => Answer::Head(self.head().unwrap_or_default()),
            Request::GetEntries(_) if self.fails => refused(ErrorCode::Internal),
            Request::SubmitEntry(pb::SubmitEntry { relay: Some(_), .. })
                if let Some(code) = self.refuses =>
            {
                refused(code)
            }
            Request::GetNames(_) => Answer::Names(pb::Names::default()),
            Request::GetEntries(g) => {
                let from = if g.from_start {
                    0
                } else {
                    g.after as usize + 1
                };
                let all = self.log.as_ref().map_or(&[][..], |log| &log.entries);
                Answer::Entries(pb::Entries {
                    entries: all.get(from..).unwrap_or_default().to_vec(),
                    head: self.head(),
                    names: Vec::new(),
                })
            }
            Request::SubmitEntry(s) => {
                if let Some(packages) = s.key_packages {
                    self.publish(who, packages);
                }
                let entry = s.entry.unwrap_or_default();
                let next = self.state().map_or(0, |state| state.head_sequence + 1);
                let stale = decode_entry(&entry.body).is_none_or(|e| e.sequence != next);
                match self.append(&entry, Some(now)) {
                    Ok(said) => {
                        events = said;
                        Answer::EntryAccepted(pb::EntryAccepted {
                            sequence: self.state().map_or(0, |state| state.head_sequence),
                            hash: entry_hash(&entry).to_vec(),
                        })
                    }
                    Err(_) if stale => refused(ErrorCode::StaleHead),
                    Err(_) => refused(ErrorCode::EntryRefused),
                }
            }
            Request::PublishKeyPackages(p) => {
                self.publish(who, p);
                done()
            }
            Request::ClaimKeyPackage(c) => {
                let held = self.packages.get_mut(&c.device_key);
                let package = held.and_then(|held| {
                    let next = (!held.each.is_empty()).then(|| held.each.remove(0));
                    next.or_else(|| Some(held.last_resort.clone()).filter(|p| !p.is_empty()))
                });
                package.map_or_else(not_found, |package| {
                    Answer::KeyPackage(pb::KeyPackage { package })
                })
            }
            Request::SubmitCommit(c) => match self.order(c) {
                Ok((accepted, ordered)) => {
                    events.push(ordered);
                    Answer::CommitAccepted(accepted)
                }
                Err(code) => refused(code),
            },
            Request::GetCommits(g) => match self.group(g.channel, g.group) {
                Some(group) => self.commits(group, g.from_epoch),
                None => not_found(),
            },
            Request::GetWelcome(g) => {
                let group = self.group(g.channel, g.group);
                let held = group.and_then(|group| self.groups.get(&group));
                let commit = held.and_then(|held| {
                    let mut commits = held.commits.iter();
                    commits.find(|(c, _)| c.epoch == g.epoch && c.has_welcome)
                });
                commit.map_or_else(not_found, |(_, welcome)| Answer::Welcome(welcome.clone()))
            }
            Request::SendCallKeys(s) => {
                // Everybody hears it, also whom it isn't for.
                events.extend(s.to.into_iter().map(|to| {
                    Event::CallKeys(pb::CallKeysFrom {
                        channel: s.channel,
                        identity: who.id(),
                        device: who.device.public().to_vec(),
                        message: to.message,
                    })
                }));
                Answer::CallKeysSent(pb::CallKeysSent::default())
            }
            Request::ClaimCommit(_) => Answer::CommitLease(pb::CommitLease {
                expires_at: now + 60,
                other: false,
            }),
            Request::GetSegments(g) => {
                let current = |s: &&pb::Segment| s.group == g.group && s.ended_at_head == 0;
                let own = |s: &&pb::Segment| s.channel == g.channel;
                let all = self.segments.iter();
                Answer::Segments(pb::Segments {
                    segments: if g.group == 0 {
                        all.filter(own).copied().collect()
                    } else {
                        all.filter(current).copied().collect()
                    },
                })
            }
            Request::GetGroups(g) => {
                let head = self.state().map_or(0, |state| state.head_sequence);
                let at = if g.at == 0 { head } else { g.at };
                let names = self.assignment.names_at(at).into_iter();
                Answer::Groups(pb::Groups {
                    groups: names
                        .map(|(group, channels)| pb::GroupChannels {
                            group,
                            channels: channels.into_iter().collect(),
                        })
                        .collect(),
                })
            }
            Request::SendMessage(m) => {
                let gone_after = m.disappears_after.unwrap_or(0);
                assert!(gone_after <= MESSAGE_TIMER.end() + 7_200, "kept too long");
                if gone_after != 0 {
                    reached("a message that goes");
                }
                let id = self.store(pb::StoredMessage {
                    channel: m.channel,
                    sender_device: who.device.public().to_vec(),
                    epoch: m.epoch,
                    envelope: m.envelope,
                    server_time: now,
                    control: m.control,
                    thread: m.thread,
                    pins: m.pins,
                    deletion: !m.deletes.is_empty(),
                    ..Default::default()
                });
                let gone: Vec<u64> = m.deletes.iter().map(|d| d.id).collect();
                self.messages.retain(|m| !gone.contains(&m.id));
                events.extend(self.messages.last().cloned().map(Event::Message));
                Answer::MessageAccepted(pb::MessageAccepted {
                    id,
                    server_time: now,
                    deleted: gone,
                })
            }
            Request::GetKeyLinks(g) => {
                let commits = self.groups.values().flat_map(|held| &held.commits);
                let links = commits.flat_map(|(commit, _)| &commit.links);
                let steps = g.above + 1..=g.through;
                let asked = links.filter(|l| l.channel == g.channel && steps.contains(&l.to_epoch));
                Answer::KeyLinks(pb::KeyLinks {
                    links: asked.cloned().collect(),
                    more: false,
                })
            }
            Request::GetHistory(g) => {
                let left_out = |control: bool| match g.control() {
                    pb::ControlRows::With => false,
                    pb::ControlRows::Without => control,
                    pb::ControlRows::Only => !control,
                };
                let fits = |m: &&pb::StoredMessage| {
                    m.channel == g.channel
                        && if !g.ids.is_empty() {
                            g.ids.contains(&m.id)
                        } else if g.deletions {
                            m.deletion && m.id > g.after
                        } else {
                            (g.before == 0 || m.id < g.before)
                                && m.pins == g.pins
                                && (g.pins || !left_out(m.control))
                                && (g.pins || m.thread == g.thread)
                        }
                };
                let mut messages: Vec<_> = self.messages.iter().filter(fits).cloned().collect();
                if !g.deletions {
                    messages.reverse();
                }
                messages.truncate(100);
                Answer::Messages(pb::Messages {
                    messages,
                    control_apart: g.control() != pb::ControlRows::With,
                    next: 0,
                    recent_only: false,
                })
            }
            Request::GetAttestations(_) => Answer::Attestations(Default::default()),
            Request::GetPresence(_) => Answer::Online(pb::Online {
                identities: people()[..3].iter().map(Person::id).collect(),
            }),
            Request::GetVoice(_) => Answer::Voice(Default::default()),
            Request::JoinVoice(j) => Answer::VoiceToken(pb::VoiceToken {
                livekit_url: "wss://calls.example".into(),
                token: "token".into(),
                room: format!("0.{}", j.channel),
            }),
            Request::GetReports(_) => {
                let own = self.reports.iter();
                let own = own.filter(|(to, _)| *to == who.device.public().to_vec());
                Answer::Reports(pb::Reports {
                    reports: own.map(|(_, report)| report.clone()).collect(),
                })
            }
            Request::SetReportKey(k) => {
                self.report_keys.extend(k.key);
                done()
            }
            Request::GetReportKeys(_) => Answer::ReportKeys(pb::ReportKeys {
                keys: self.report_keys.clone(),
            }),
            Request::SubmitReport(r) => {
                for copy in r.copies {
                    let sealed = (r.body.clone(), copy.sealed);
                    self.report(copy.device, (r.channel, r.message), sealed, now);
                }
                events.push(Event::ReportsChanged(Default::default()));
                done()
            }
            Request::SetStatus(s) => {
                match s.hidden {
                    Some(true) => drop(self.hidden.insert(who.id())),
                    Some(false) => drop(self.hidden.remove(&who.id())),
                    None => {}
                }
                let held = self.statuses.get(&who.id());
                let tag = held.map_or_else(Vec::new, |(tag, _)| tag.to_be_bytes().to_vec());
                let taken = s.sealed.is_none() || s.replaces == tag;
                if taken && let Some(sealed) = s.sealed {
                    events.push(self.say_status(who, sealed));
                }
                let (tag, sealed) = self.statuses.get(&who.id()).cloned().unwrap_or_default();
                Answer::StatusKept(pb::StatusKept {
                    taken,
                    tag: tag.to_be_bytes().to_vec(),
                    sealed,
                })
            }
            Request::GetStatuses(g) => {
                let within = |member: &Vec<u8>| {
                    *member > g.after && (g.through.is_empty() || *member <= g.through)
                };
                let held = self.statuses.iter().filter(|(member, _)| within(member));
                let rows = held.map(|(member, _)| self.status_row(member));
                let (kept, rows): (Vec<_>, _) = rows.partition(|r| g.have.contains(&r.tag));
                let mut bits = vec![0; g.have.len().div_ceil(8)];
                for (n, tag) in g.have.iter().enumerate() {
                    let still = kept.iter().any(|row| row.tag == *tag);
                    bits[n / 8] |= u8::from(still) << (n % 8);
                }
                Answer::Statuses(pb::Statuses {
                    rows,
                    kept: bits,
                    through: vec![],
                })
            }
            Request::GetSendTokens(asked) => self.passes(&asked, now),
            Request::CreateUpload(_) => Answer::UploadReady(pb::UploadReady {
                blob: vec![4; 16],
                token: "token".into(),
                attach_secret: vec![],
            }),
            _ => done(),
        };
        (answer, events)
    }

    fn status_row(&self, member: &[u8]) -> pb::StatusRow {
        let held = self.statuses.get(member);
        pb::StatusRow {
            member: member.to_vec(),
            tag: held.map_or_else(Vec::new, |(tag, _)| tag.to_be_bytes().to_vec()),
            sealed: held.map_or_else(Vec::new, |(_, sealed)| sealed.clone()),
        }
    }

    /// Keeps `who`'s status, none where it is empty, and tells of it.
    pub fn say_status(&mut self, who: &Person, sealed: Vec<u8>) -> Event {
        self.tags += 1;
        if sealed.is_empty() {
            self.statuses.remove(&who.id());
        } else {
            self.statuses.insert(who.id(), (self.tags, sealed));
        }
        Event::StatusChanged(pb::StatusChanged {
            row: Some(self.status_row(&who.id())),
        })
    }

    fn publish(&mut self, who: &Person, p: pb::PublishKeyPackages) {
        let held = self.packages.entry(who.device.public().to_vec());
        let held = held.or_default();
        if !p.last_resort.is_empty() {
            *held = Packages {
                each: p.packages,
                last_resort: p.last_resort,
            };
        } else {
            held.each.extend(p.packages);
        }
    }

    /// Keeps a report of `message` for the moderator's device `to`, with what
    /// is on record of it: its body, and the key to that.
    pub fn report(
        &mut self,
        to: Vec<u8>,
        (channel, message): (u64, u64),
        (body, sealed): (Vec<u8>, Vec<u8>),
        now: u64,
    ) {
        let stored = self.messages.iter().find(|m| m.id == message);
        let stored = stored.cloned().unwrap_or_default();
        // Without who sent it on record, the message goes along.
        let unnamed =
            stored.sender_device.is_empty() || self.state().is_some_and(Community::is_conversation);
        let report = pb::Report {
            id: 1 + self.reports.len() as u64,
            channel,
            message,
            created_at: now,
            sealed,
            body,
            epoch: stored.epoch,
            sender_device: if unnamed {
                vec![]
            } else {
                stored.sender_device
            },
            envelope: if unnamed { stored.envelope } else { vec![] },
            ..Default::default()
        };
        self.reports.push((to, report));
    }

    pub fn store(&mut self, mut message: pb::StoredMessage) -> u64 {
        message.id = 1 + self.messages.iter().map(|m| m.id).max().unwrap_or(0);
        let id = message.id;
        self.messages.push(message);
        id
    }

    fn commits(&self, group: u64, from: u64) -> Answer {
        let held = self.groups.get(&group).cloned().unwrap_or_default();
        let commits = held.commits.into_iter().map(|(commit, _)| commit);
        Answer::Commits(pb::Commits {
            commits: commits.filter(|c| c.epoch >= from).take(100).collect(),
            epoch: held.epoch,
            head_sequence: held.head,
            newest_change: self.assignment.group(group).map_or(0, |g| g.newest),
            start: held.start,
        })
    }

    /// Orders a commit as the server does: the first at each epoch.
    fn order(&mut self, c: pb::SubmitCommit) -> Result<(pb::CommitAccepted, Event), ErrorCode> {
        let (frame, frame_epoch) = commit_frame(&c.commit).ok_or(ErrorCode::Malformed)?;
        let (name, start) = parse_group_id(&frame).ok_or(ErrorCode::Malformed)?;
        let group = self.group(c.channel, 0);
        if group != Some(name) || start + frame_epoch != c.epoch {
            return Err(ErrorCode::Malformed);
        }
        let held = self.groups.entry(name).or_default();
        let replaces = start != held.start;
        if c.epoch != held.epoch || replaces && frame_epoch != 0 {
            return Err(ErrorCode::StaleEpoch);
        }
        if c.head_sequence < held.head {
            return Err(ErrorCode::StaleHead);
        }
        let has_welcome = !c.welcome.is_empty();
        (held.epoch, held.head, held.start) = (c.epoch + 1, c.head_sequence, start);
        let group = self.named(name);
        let commit = pb::GroupCommit {
            channel: c.channel,
            epoch: c.epoch,
            commit: c.commit,
            head_sequence: c.head_sequence,
            has_welcome,
            group,
            links: c.links,
            ..Default::default()
        };
        let welcome = pb::Welcome {
            welcome: c.welcome,
            tree: c.tree,
        };
        let held = self.groups.get_mut(&name).expect("made above");
        held.commits.push((commit, welcome));
        self.start_segments(name, c.epoch, replaces || c.epoch == 0, c.head_sequence);
        let ordered = Event::Commit(pb::CommitOrdered {
            channel: c.channel,
            epoch: c.epoch,
            head_sequence: c.head_sequence,
            has_welcome,
            group,
        });
        Ok((pb::CommitAccepted { epoch: c.epoch + 1 }, ordered))
    }

    /// Notes where each channel starts that the commit at `epoch`, made at
    /// the log's `head`, is the first to carry in `group`.
    fn start_segments(&mut self, group: u64, epoch: u64, replaced: bool, head: u64) {
        let channels = self.assignment.group(group).map(|g| g.channels.clone());
        for channel in channels.unwrap_or_default() {
            let placed = self.assignment.placed_at(channel).unwrap_or(0);
            if placed > head {
                continue;
            }
            let current = |s: &&mut pb::Segment| s.channel == channel && s.ended_at_head == 0;
            let channel_start = match self.segments.iter_mut().find(current) {
                Some(s) if s.group == group && !replaced => continue,
                None => epoch + 1,
                Some(s) => {
                    let (left, ended) = if s.group == group {
                        (epoch, head)
                    } else {
                        let old = self.groups.get(&s.group);
                        (old.map_or(0, |g| g.epoch), placed)
                    };
                    s.ended_at_head = ended;
                    s.channel_start + left.saturating_sub(s.group_start) + 1
                }
            };
            self.segments.push(pb::Segment {
                channel_start,
                group,
                group_start: epoch + 1,
                ended_at_head: 0,
                channel,
            });
        }
    }

    /// A channel of `kind` that everybody sees.
    pub fn channel(&self, kind: ChannelKind) -> u64 {
        let channels = self.state().map(|state| &state.channels);
        let mut of_kind = channels.into_iter().flatten();
        of_kind
            .find(|(_, c)| c.kind == kind)
            .map_or(0, |(&id, _)| id)
    }
}

/// A person's engine, and what it asked that has no answer yet.
pub struct Side {
    pub who: usize,
    pub engine: Engine,
    pub asked: Vec<(u64, Request)>,
    /// The ids of those it posted without a session.
    posted: BTreeSet<u64>,
    /// What the engine told its app.
    pub told: Vec<moose_client::Event>,
}

impl Side {
    pub fn new(who: usize, engine: Engine) -> Self {
        assert!(who < PEOPLE);
        Side {
            who,
            engine,
            asked: vec![],
            posted: BTreeSet::new(),
            told: vec![],
        }
    }

    pub fn device(&self) -> PublicKey {
        people()[self.who].device.public()
    }

    /// The person makes `change`, and approves it by their password where it
    /// takes that.
    pub fn change(&mut self, change: Change, now: u64) -> bool {
        if !self.engine.takes_approval(&change) {
            return self.engine.change(change, now);
        }
        let way = SigningKey::from_seed(&people()[self.who].password.to_seed());
        self.engine.change_approved(change, way, now, false)
    }

    /// Notes what the engine asked and told.
    pub fn hear_back(&mut self) {
        let (frames, told) = self.engine.take();
        self.told.extend(told);
        for frame in frames {
            let frame = pb::ClientFrame::decode(frame.as_slice()).expect("the engine sends frames");
            if let Some(request) = frame.request {
                self.asked.push((frame.request_id, request));
            }
        }
        for (id, frame) in self.engine.take_sealed() {
            let frame = pb::ClientFrame::decode(frame.as_slice()).expect("the engine sends frames");
            self.posted.insert(id);
            self.asked
                .extend(frame.request.map(|request| (id, request)));
        }
    }
}

/// A server's name in every target.
pub const HOME: &str = "home.example";

/// Engines on one server, all speaking the truth.
pub struct World {
    pub hub: Hub,
    pub sides: Vec<Side>,
    /// Unix milliseconds.
    pub now: u64,
    /// How much of that is from clocks set anew, not from time that passed.
    pub set: u64,
}

impl World {
    pub fn connect(&mut self, side: usize) {
        let (now, side_) = (self.now, &mut self.sides[side]);
        side_.engine.steady(now, now - self.set);
        side_.asked.clear();
        if side_.engine.space() == 0 {
            let challenge = pb::Challenge {
                nonce: vec![1; 32],
                server_name: HOME.into(),
            };
            self.send(side, Frame::Challenge(challenge));
        } else {
            side_.engine.open_space(now);
            side_.hear_back();
        }
    }

    /// Has a side take `frame`, from its hub.
    pub fn send(&mut self, side: usize, frame: Frame) {
        let frame = pb::ServerFrame {
            space: self.sides[side].engine.space(),
            frame: Some(frame),
        };
        self.receive(side, &frame.encode_to_vec());
    }

    pub fn receive(&mut self, side: usize, frame: &[u8]) {
        let (now, side_) = (self.now, &mut self.sides[side]);
        let answers = pb::ServerFrame::decode(frame).ok().and_then(|f| f.frame);
        let posted = match answers {
            Some(Frame::Response(r)) if side_.posted.remove(&r.request_id) => Some(r.request_id),
            _ => None,
        };
        let taken = match posted {
            Some(id) => side_.engine.receive_sealed(id, frame, now),
            None => side_.engine.receive(frame, now),
        };
        if taken.is_err() {
            // What the app does then.
            reached("refused");
            side_.engine.disconnected();
            side_.asked.clear();
            side_.engine.open_space(now);
        }
        side_.hear_back();
    }

    pub fn respond(&mut self, side: usize, request_id: u64, answer: Answer) {
        self.send(
            side,
            Frame::Response(pb::Response {
                request_id,
                result: Some(answer),
            }),
        );
    }

    /// The hub's answer to a side's request; the other sides hear of it.
    pub fn ask(&mut self, side: usize, request: Request) -> (Answer, Vec<Event>) {
        let who = &people()[self.sides[side].who];
        self.hub.answer(who, request, self.now / 1000)
    }

    pub fn say(&mut self, events: &[Event]) {
        for side in 0..self.sides.len() {
            for event in events {
                let event = pb::Event {
                    event: Some(event.clone()),
                    names: Vec::new(),
                };
                self.send(side, Frame::Event(event));
            }
        }
    }

    /// Answers a side's oldest request.
    pub fn answer_next(&mut self, side: usize) -> bool {
        if self.sides[side].asked.is_empty() {
            return false;
        }
        let (id, request) = self.sides[side].asked.remove(0);
        let (answer, events) = self.ask(side, request);
        let kind = variant(&answer);
        self.respond(side, id, answer);
        if side == 0 {
            reached(kind);
        }
        self.say(&events);
        true
    }

    /// Answers everybody until nobody asks more, `most` times at most.
    pub fn settle(&mut self, most: usize) {
        for _ in 0..most {
            let mut asked = false;
            for side in 0..self.sides.len() {
                asked |= self.answer_next(side);
            }
            if !asked {
                break;
            }
        }
    }

    pub fn later(&mut self, by: u64) {
        self.now += by;
        for side in &mut self.sides {
            side.engine.steady(self.now, self.now - self.set);
            side.engine.tick(self.now);
            side.hear_back();
        }
    }

    /// Everybody's clock is set `by` further on.
    pub fn set_clock(&mut self, by: u64) {
        self.set += by;
        self.later(by);
    }
}
