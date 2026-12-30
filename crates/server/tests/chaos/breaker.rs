//! Members whose app was changed to do harm: they ask of the server what no
//! app of ours would, as fast as it lets them.

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use moose_core::community::{ChannelKind, Community, sign_entry};
use moose_core::identity::{issue_device_certificate, rotate_identity, sign_recovery_change};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_e2ee::encryption::{self, Device, EncryptionError, Group, Head, Renew};
use moose_proto::Message as _;
use moose_proto::v1::{
    self as pb, Signed, client_frame::Request, community_entry::Change, response::Result as Reply,
    server_frame::Frame,
};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::world::Human;
use crate::common::{self, Client, Person, TestServer};

/// How long an answer may take before the connection counts as gone.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Breaker {
    pub name: String,
    who: Person,
    device: Device,
    line: Option<Client>,
    /// The group it follows, and by which channel it found it.
    group: Option<(u64, Group)>,
    /// The last key package it got of each device.
    packages: BTreeMap<PublicKey, Vec<u8>>,
}

impl Breaker {
    pub fn new(name: String) -> Self {
        let who = Person::new();
        Self {
            name,
            device: common::device(&who),
            who,
            line: None,
            group: None,
            packages: BTreeMap::new(),
        }
    }

    /// Connects, unless it is.
    pub async fn open(&mut self, server: &TestServer, domain: &str) {
        if self.line.is_some() {
            return;
        }
        let address = format!("{}@{domain}", self.name);
        let document = self.who.document_at(&address, 1);
        let (line, ready) = Client::login_from(server, &self.who, document, None).await;
        self.line = ready.is_ok().then_some(line);
    }

    pub fn identity(&self) -> PublicKey {
        self.who.identity.public()
    }

    pub fn close(&mut self) {
        self.line = None;
    }

    /// The answer; `None`: refused, or the connection is gone.
    async fn ask(&mut self, request: Request) -> Option<Reply> {
        let line = self.line.as_mut()?;
        let id = line.next_id;
        line.next_id += 1;
        let frame = pb::ClientFrame {
            request_id: id,
            space: 0,
            request: Some(request),
        };
        let bytes = WsMessage::Binary(frame.encode_to_vec().into());
        let sent = line.socket.send(bytes).await.is_ok();
        while sent
            && let Ok(Some(Ok(message))) = tokio::time::timeout(PATIENCE, line.socket.next()).await
        {
            let WsMessage::Binary(bytes) = message else {
                continue;
            };
            let frame = pb::ServerFrame::decode(bytes.as_ref()).unwrap().frame;
            if let Some(Frame::Response(r)) = frame
                && r.request_id == id
            {
                if std::env::var_os("MOOSE_CHAOS_TRACE").is_some()
                    && let Some(Reply::Error(e)) = &r.result
                {
                    eprintln!("{} is refused: {:?} {}", self.name, e.code(), e.message);
                }
                return r.result.filter(|r| !matches!(r, Reply::Error(_)));
            }
        }
        self.line = None;
        None
    }

    async fn head(&mut self) -> Option<pb::Head> {
        match self.ask(Request::GetHead(pb::GetHead::default())).await? {
            Reply::Head(head) => Some(head),
            _ => None,
        }
    }

    async fn log(&mut self) -> Option<Vec<Signed>> {
        let mut all: Vec<Signed> = Vec::new();
        loop {
            let page = pb::GetEntries {
                after: all.len().saturating_sub(1) as u64,
                from_start: all.is_empty(),
                limit: 500,
                reads_take_over: true,
            };
            let Reply::Entries(page) = self.ask(Request::GetEntries(page)).await? else {
                return None;
            };
            if page.entries.is_empty() {
                return Some(all);
            }
            all.extend(page.entries);
        }
    }

    /// The text channels whose encryption it may change; `None` unless it
    /// is a member.
    pub async fn channels(&mut self) -> Option<Vec<u64>> {
        let community = Community::replay(&self.log().await?).ok()?;
        let (me, now) = (self.who.id(), common::now());
        let need = Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES);
        let texts = community
            .channels
            .iter()
            .filter(|(_, c)| c.kind == ChannelKind::Text)
            .map(|(id, _)| *id);
        community.is_member(&me).then(|| {
            texts
                .filter(|id| community.channel_permissions(&me, *id, now).contains(need))
                .collect()
        })
    }

    pub async fn join(&mut self, code: &[u8]) {
        let Some(head) = self.head().await else {
            return;
        };
        let entry = sign_entry(
            &self.who.identity,
            head.sequence + 1,
            head.hash.try_into().ok(),
            common::now(),
            common::join(&self.who, code),
        );
        let packages = pb::PublishKeyPackages {
            packages: vec![self.device.key_package().unwrap()],
            last_resort: self.device.last_resort_key_package().unwrap(),
        };
        let submit = pb::SubmitEntry {
            entry: Some(entry),
            key_packages: Some(packages),
            ..Default::default()
        };
        self.ask(Request::SubmitEntry(submit)).await;
    }

    /// Moves the account of `old` to its own keys by the recovery key they
    /// had, and then makes `new` its recovery key, as they had done.
    pub async fn takes_the_place(
        &mut self,
        server: &TestServer,
        old: &Human,
        new: pb::RecoveryPublic,
    ) {
        let me = &self.who.identity;
        let device = issue_device_certificate(me, self.who.device.public(), "Laptop", 1);
        let now = common::now();
        let (statement, document) =
            rotate_identity(&old.recovery, &old.document, me, &device, now).unwrap();
        let of = sign_recovery_change(&old.recovery, me.public(), new, now);
        let (line, ready) = Client::login_from(server, &self.who, document.clone(), None).await;
        self.line = ready.is_ok().then_some(line);
        for change in [
            Change::RotateIdentity(pb::RotateIdentity {
                statement: Some(statement),
                new_document: Some(document.clone()),
            }),
            Change::ChangeRecovery(pb::ChangeRecovery {
                statement: Some(of),
            }),
        ] {
            let Some(head) = self.head().await else {
                return;
            };
            let (at, before) = (head.sequence + 1, head.hash.try_into().ok());
            let entry = sign_entry(&self.who.identity, at, before, common::now(), change);
            self.ask(Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                ..Default::default()
            }))
            .await;
        }
    }

    async fn commits(&mut self, channel: u64, from_epoch: u64) -> Option<pb::Commits> {
        let ask = pb::GetCommits {
            channel,
            from_epoch,
            ..Default::default()
        };
        match self.ask(Request::GetCommits(ask)).await? {
            Reply::Commits(page) => Some(page),
            _ => None,
        }
    }

    async fn submits(&mut self, commit: pb::SubmitCommit) -> bool {
        let answer = self.ask(Request::SubmitCommit(commit)).await;
        matches!(answer, Some(Reply::CommitAccepted(_)))
    }

    /// Has the server order a change to `channel`'s group that no device can
    /// follow, or if `anew` a new group that none can join. Whether it did.
    pub async fn breaks(&mut self, channel: u64, anew: bool) -> bool {
        let mut from = 0;
        let (epoch, last) = loop {
            let Some(page) = self.commits(channel, from).await else {
                return false;
            };
            match page.commits.last() {
                Some(last) if last.epoch + 1 < page.epoch => from = last.epoch + 1,
                last => break (page.epoch, last.map(|c| c.commit.clone())),
            }
        };
        // Which group a commit is for stands readable at its start: version
        // and kind, the group's id with its length, and its step in it.
        let frame = last.as_ref().and_then(|commit| {
            let step = u64::from_be_bytes(commit.get(21..29)?.try_into().unwrap());
            (commit[4] == 16).then(|| (commit[5..21].to_vec(), step + 1))
        });
        let (group, step) = match frame {
            Some((id, step)) if !anew => (id, step),
            Some((id, _)) => {
                let name = u64::from_be_bytes(id[..8].try_into().unwrap());
                (encryption::group_id(name, epoch).to_vec(), 0)
            }
            None => (encryption::group_id(channel, epoch).to_vec(), 0),
        };
        let mut commit = vec![0, 1, 0, 2, 16];
        commit.extend(group);
        commit.extend(step.to_be_bytes());
        commit.extend([3, 0, 0, 0]);
        let Some(head) = self.head().await else {
            return false;
        };
        self.submits(pb::SubmitCommit {
            channel,
            epoch,
            commit,
            head_sequence: head.sequence,
            ..Default::default()
        })
        .await
    }

    fn leaves_group(&mut self) {
        if let Some((_, group)) = self.group.take() {
            // Else it couldn't be joined again.
            let _ = group.delete(&self.device);
        }
    }

    /// Brings its group to where the server's is, as far as it is in it.
    async fn follow(&mut self, channel: u64, log: &[Signed]) -> bool {
        let readers = |h: Head| {
            if h.sequence as usize >= log.len() {
                return Err(EncryptionError::Malformed);
            }
            Ok(common::readers_at(log, channel, h.sequence))
        };
        if self.group.as_ref().is_some_and(|(of, _)| *of != channel) {
            self.leaves_group();
        }
        let mut from = self.group.as_ref().map_or(0, |(_, g)| g.epoch());
        loop {
            let Some(page) = self.commits(channel, from).await else {
                return false;
            };
            for c in &page.commits {
                if let Some((_, group)) = &mut self.group {
                    if c.epoch == group.epoch()
                        && self
                            .device
                            .process_commit(group, &c.commit, readers)
                            .is_ok()
                    {
                        continue;
                    }
                    self.leaves_group();
                }
                let ask = pb::GetWelcome {
                    channel,
                    epoch: c.epoch,
                    ..Default::default()
                };
                if let Some(Reply::Welcome(w)) = self.ask(Request::GetWelcome(ask)).await {
                    let hint = encryption::commit_head_hint(&c.commit);
                    let joined = self
                        .device
                        .join_shared_at(&w.welcome, &w.tree, hint, readers);
                    self.group = joined.ok().map(|g| (channel, g));
                }
            }
            match page.commits.last() {
                Some(last) if last.epoch + 1 < page.epoch => from = last.epoch + 1,
                _ => {
                    return self
                        .group
                        .as_ref()
                        .is_some_and(|(_, g)| g.epoch() == page.epoch);
                }
            }
        }
    }

    /// Takes `victims` out of `channel`'s group and adds them again in one
    /// commit, without the welcome they would need. Whether the server
    /// ordered it.
    pub async fn takes_out(&mut self, channel: u64, victims: &[PublicKey]) -> bool {
        let Some(log) = self.log().await else {
            return false;
        };
        if !self.follow(channel, &log).await {
            return false;
        }
        for victim in victims {
            let ask = pb::ClaimKeyPackage {
                device_key: victim.to_vec(),
            };
            if let Some(Reply::KeyPackage(p)) = self.ask(Request::ClaimKeyPackage(ask)).await {
                self.packages.insert(*victim, p.package);
            }
        }
        let readers = common::readers_at(&log, channel, log.len() as u64 - 1);
        let renew = Renew {
            regardless: victims.iter().copied().collect(),
            ..Default::default()
        };
        let packages = |d: &PublicKey| self.packages.get(d).cloned();
        let (_, group) = self.group.as_mut().unwrap();
        let epoch = group.epoch();
        let made = self
            .device
            .reconcile_renewing(group, &readers, &renew, &packages, false);
        let Ok(Some(commit)) = made else {
            let _ = group.discard_own_commit(&self.device);
            return false;
        };
        let ordered = self
            .submits(pb::SubmitCommit {
                channel,
                epoch,
                commit: commit.commit,
                head_sequence: readers.head.sequence,
                ..Default::default()
            })
            .await;
        let (_, group) = self.group.as_mut().unwrap();
        let settled = match ordered {
            true => group.merge_own_commit(&self.device),
            false => group.discard_own_commit(&self.device),
        };
        if settled.is_err() {
            self.leaves_group();
        }
        ordered
    }
}
