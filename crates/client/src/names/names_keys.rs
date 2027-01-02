//! Tests of names keys named after the log's first: when an engine names
//! one, whom it tells and what it waits for.

use std::collections::BTreeSet;

use moose_core::community::{invite_code_hash, open_entry, sign_entry_with};
use moose_core::encryption::Head;

use crate::engine::tests::engine;
use crate::names::telling;
use crate::*;
use moose_core::names::{self, NamesKey, NamesKeys};

const T0: u64 = 1_750_000_000;

/// A community founded by `owner`, whose names are sealed, read by the
/// engine `e` of `owner` itself or of a member.
pub(crate) struct Read {
    pub(crate) e: Engine,
    owner: SigningKey,
    pub(crate) first: NamesKey,
    pub(crate) channel: Id,
}

impl Read {
    pub(crate) fn owned() -> Self {
        Self::owned_with(&moose_core::identity::RecoveryKey::generate())
    }

    pub(crate) fn owned_with(recovery: &moose_core::identity::RecoveryKey) -> Self {
        let e = crate::engine::tests::engine_of(recovery);
        let owner = SigningKey::from_seed(&e.keys().identity.to_seed());
        Self::of(e, owner)
    }

    pub(crate) fn joined() -> Self {
        Self::member(engine())
    }

    /// `e`'s own member came in by an entry that binds their key to nobody.
    pub(crate) fn member(e: Engine) -> Self {
        let mut read = Self::of(e, SigningKey::generate());
        let me = SigningKey::from_seed(&read.e.keys().identity.to_seed());
        read.admit(&me);
        read.e.set_member(true);
        read
    }

    fn of(mut e: Engine, owner: SigningKey) -> Self {
        e.set_assignment(Assignment::new(GroupMode::PerChannel));
        e.set_time(T0 * 1000);
        let (first, id) = names::new_key(Secrets::first(owner.to_seed()).newest());
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(document_for(&e, &owner)),
            names_key_id: id.to_vec(),
            ..Default::default()
        });
        e.take_entry(&sign_entry(&owner, 0, None, T0, found));
        e.offer_names_key(first);
        e.set_signed_in(true);
        e.set_names_key_looked(true);
        e.set_member(e.identity() == owner.public());
        let mut read = Self {
            e,
            owner,
            first,
            channel: 0,
        };
        let by = read.owner_key();
        read.write(&by, channel("general"), None);
        read.channel = read.log().head_sequence;
        read
    }

    /// The same place, read by `e`.
    pub(crate) fn beside(&self, e: Engine) -> Self {
        Self {
            e,
            owner: self.owner_key(),
            first: self.first,
            channel: self.channel,
        }
    }

    pub(crate) fn owner_key(&self) -> SigningKey {
        SigningKey::from_seed(&self.owner.to_seed())
    }

    pub(crate) fn log(&self) -> &Community {
        self.e.community().unwrap()
    }

    /// `change` by `author` on top of the log, naming `step`.
    pub(crate) fn signed(
        &self,
        author: &SigningKey,
        change: Change,
        step: Option<pb::NamesKeyStep>,
    ) -> Signed {
        let c = self.log();
        let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
        sign_entry_with(
            author,
            next,
            head,
            self.e.now().max(T0),
            change,
            step,
            Vec::new(),
        )
    }

    pub(crate) fn write(
        &mut self,
        author: &SigningKey,
        change: Change,
        step: Option<pb::NamesKeyStep>,
    ) {
        let entry = self.signed(author, change, step);
        let length = self.e.log().len();
        self.e.take_entry(&entry);
        assert_eq!(self.e.log().len(), length + 1);
    }

    pub(crate) fn admit(&mut self, who: &SigningKey) {
        let by = self.owner_key();
        let code = who.public().to_vec();
        let invite = pb::CreateInvite {
            code_hash: invite_code_hash(&code).to_vec(),
            ..Default::default()
        };
        self.write(&by, Change::CreateInvite(invite), None);
        self.join(who);
    }

    /// `who` comes in by the invite [`Read::admit`] made for them.
    pub(crate) fn join(&mut self, who: &SigningKey) {
        let join = pb::Join {
            invite_code: who.public().to_vec(),
            identity_document: Some(document_for(&self.e, who)),
            ..Default::default()
        };
        self.write(who, Change::Join(join), None);
    }

    /// The owner names a new key with a channel's name.
    pub(crate) fn step(&mut self, name: &str) -> NamesKey {
        let by = self.owner_key();
        let held = NamesKeys::of(self.log(), [self.first]);
        let (key, step) =
            names::next_step(Secrets::first(by.to_seed()).newest(), self.log(), &held);
        let mut change = channel(name);
        names::seal_change(&mut change, &key, true);
        self.write(&by, change, Some(step));
        key
    }

    /// The entries the engine asks the server to store since the last call.
    fn submitted(&mut self) -> Vec<Signed> {
        self.requests()
            .into_iter()
            .filter_map(|(_, request)| match request {
                Request::SubmitEntry(s) => s.entry,
                _ => None,
            })
            .collect()
    }

    pub(crate) fn requests(&mut self) -> Vec<(u64, Request)> {
        let frames = self.e.take().0;
        frames
            .iter()
            .map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap())
            .filter_map(|f| Some((f.request_id, f.request?)))
            .collect()
    }

    pub(crate) fn answer(&mut self, to: impl Fn(&Pending) -> bool, reply: Reply) {
        let asked = self.e.inflight_requests().iter().find(|(_, (p, _))| to(p));
        let request_id = *asked.expect("it is in flight").0;
        let frame = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id,
                result: Some(reply),
            })),
            space: self.e.space(),
        };
        let now = self.e.now_ms();
        self.e.receive(&frame.encode_to_vec(), now).unwrap();
    }

    fn names(&self) -> BTreeSet<String> {
        let shown = self.e.shown_community().unwrap();
        shown.channels.into_values().map(|c| c.name).collect()
    }

    /// Forms the channel's group at log head `sequence` and sends what is
    /// queued there: the names keys the message carried.
    fn sent_at(&mut self, sequence: u64) -> (Option<NamesKey>, Option<NamesKey>) {
        let (_, opened) = self.send_queued(sequence).expect("a message");
        (opened.names_key, opened.newest_names_key)
    }

    /// As [`Read::sent_at`]: what the server is asked, and what a reader
    /// opens. None where nothing went out.
    pub(crate) fn send_queued(&mut self, sequence: u64) -> Option<(pb::SendMessage, Opened)> {
        let head = Head {
            sequence,
            hash: [0; 32],
        };
        let channel = self.channel;
        let before = self
            .e
            .slots_mut()
            .entry(channel)
            .or_default()
            .group_mut()
            .take();
        if let Some(before) = before {
            before.delete(self.e.device()).unwrap();
        }
        let group = self.e.device().create_group(channel, 0, head).unwrap();
        let slot = self.e.slots_mut().entry(channel).or_default();
        *slot.group_mut() = Some(group);
        *slot.busy_mut() = true;
        *slot.again_mut() = false;
        // What went before it is done with.
        let sends = |p: &Pending| matches!(p, Pending::Send { .. });
        self.e.out.requests.retain_inflight_requests(|p| !sends(p));
        self.e.tell_in(channel);
        self.e.send_next(channel).unwrap();
        self.e.pump();
        let sent = self.requests().into_iter().find_map(|(_, r)| match r {
            Request::SendMessage(m) => Some(m),
            _ => None,
        })?;
        let group = self
            .e
            .slots_mut()
            .get_mut(&channel)
            .unwrap()
            .group_mut()
            .as_mut();
        let opened = group.unwrap().open(&sent.envelope).unwrap();
        Some((sent, opened))
    }

    /// The server took what was sent last, as `id`.
    pub(crate) fn accept(&mut self, id: u64, server_time: u64) {
        let accepted = pb::MessageAccepted {
            id,
            server_time,
            ..Default::default()
        };
        self.answer(
            |p| matches!(p, Pending::Send { .. }),
            Reply::MessageAccepted(accepted),
        );
    }
}

/// The document `e`'s own identity has, or one for another.
pub(crate) fn document_for(e: &Engine, identity: &SigningKey) -> Signed {
    if e.identity() == identity.public() {
        return e.keys().document.clone();
    }
    document_of(identity, 1)
}

pub(crate) fn document_of(identity: &SigningKey, version: u64) -> Signed {
    use moose_core::address::Address;
    use moose_core::identity::{DocumentContent, RecoveryKey, sign_document};
    let content = DocumentContent {
        recovery: RecoveryKey::generate().public(),
        address: Address::parse("someone@home.example").unwrap(),
        display_name: "Someone".into(),
        devices: vec![],
        revoked: vec![],
        version,
    };
    sign_document(identity, &content)
}

pub(crate) fn channel(name: &str) -> Change {
    Change::CreateChannel(pb::CreateChannel {
        name: name.into(),
        ..Default::default()
    })
}

fn kick(member: &SigningKey) -> Change {
    Change::Kick(pb::Kick {
        member: member.public().to_vec(),
        ..Default::default()
    })
}

/// The channel name `entry` writes, if `key` opens it.
fn written(entry: &Signed, key: &NamesKey) -> Option<String> {
    let Some(Change::CreateChannel(c)) = open_entry(entry).unwrap().0.change else {
        panic!("a channel is made");
    };
    names::open_text(key, names::Field::ChannelName, &c.sealed_name)
}

#[test]
fn a_message_of_a_group_someone_gone_is_still_in_carries_no_newer_names_key() {
    let mut r = Read::owned();
    let bob = SigningKey::generate();
    r.admit(&bob);
    let with_bob = r.log().head_sequence;
    let by = r.owner_key();
    r.write(&by, kick(&bob), None);
    let without_bob = r.log().head_sequence;
    let key = r.step("plans");
    assert_eq!(r.e.names_key(), Some(key));
    let nothing = || Outgoing::Control(pb::Content::default());
    r.e.outbox_mut()
        .queue_mut(r.channel)
        .extend([nothing(), nothing()]);
    assert_eq!(r.sent_at(with_bob), (Some(r.first), None));
    r.e.outbox_mut().queue_mut(r.channel).pop_front();
    assert_eq!(r.sent_at(without_bob), (Some(r.first), Some(key)));
}

/// Whoever joins by an older link has the rest from the first message, also
/// where the newest was told to nobody.
#[test]
fn a_message_carries_the_newest_names_key_its_sender_holds() {
    let mut r = Read::owned();
    let bob = SigningKey::generate();
    r.admit(&bob);
    let key = r.step("plans");
    let held = NamesKeys::of(r.log(), [r.first]);
    let (theirs, step) = names::next_step(Secrets::first(bob.to_seed()).newest(), r.log(), &held);
    let mut nickname = Change::SetNickname(pb::SetNickname {
        member: bob.public().to_vec(),
        nickname: "Bobby".into(),
        ..Default::default()
    });
    names::seal_change(&mut nickname, &theirs, true);
    r.write(&bob, nickname, Some(step));
    assert_eq!(r.e.names_key(), None);
    r.e.outbox_mut()
        .queue_mut(r.channel)
        .push_back(Outgoing::Control(pb::Content::default()));
    let head = r.log().head_sequence;
    assert_eq!(r.sent_at(head), (Some(r.first), Some(key)));
}

/// What the server is asked for of `r`'s channel until nothing more is, of
/// `rows`: the id of each, and whether it carries keys only. Answers how
/// many times it was.
fn history(r: &mut Read, rows: &[(u64, bool)], filters: bool) -> usize {
    let mut asked = 0;
    r.e.ask_newest(r.channel);
    r.e.pump();
    loop {
        // More than the server allows at once waits its turn.
        let now = r.e.now_ms() + 1_000;
        r.e.tick(now);
        let requests = r.requests().into_iter();
        let pages: Vec<_> = requests
            .filter_map(|(id, request)| match request {
                Request::GetHistory(g) if !g.pins && !g.deletions => Some((id, g)),
                _ => None,
            })
            .collect();
        if pages.is_empty() {
            return asked;
        }
        for (request_id, g) in pages {
            asked += 1;
            let left_out = |control: bool| match pb::ControlRows::try_from(g.control) {
                Ok(pb::ControlRows::Without) => control,
                Ok(pb::ControlRows::Only) => !control,
                _ => false,
            };
            let before = if g.before == 0 { u64::MAX } else { g.before };
            let page = rows.iter().rev().filter(|(id, _)| *id < before);
            let page = page.filter(|(_, control)| !filters || !left_out(*control));
            let messages = page
                .take(g.limit as usize)
                .map(|&(id, control)| pb::StoredMessage {
                    id,
                    channel: g.channel,
                    control,
                    ..Default::default()
                });
            let answer = pb::Messages {
                messages: messages.collect(),
                control_apart: filters && g.control != 0,
                ..Default::default()
            };
            let frame = pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id,
                    result: Some(Reply::Messages(answer)),
                })),
                ..Default::default()
            };
            r.e.receive(&frame.encode_to_vec(), now).unwrap();
        }
    }
}

#[test]
fn rows_that_show_nothing_cost_no_pages_or_only_once() {
    let mut r = Read::owned();
    let head = Head {
        sequence: 0,
        hash: [0; 32],
    };
    let group = r.e.device().create_group(r.channel, 0, head).unwrap();
    *r.e.slots_mut().entry(r.channel).or_default().group_mut() = Some(group);
    let mut rows: Vec<(u64, bool)> = (1..=60).map(|id| (id, false)).collect();
    rows.extend((61..=4_860).map(|id| (id, true)));
    // One that leaves them out: the page, and the newest of them apart.
    assert_eq!(history(&mut r, &rows, true), 2);
    assert_eq!(r.e.channels()[&r.channel].empty_rows(), None);

    // One from before.
    assert_eq!(history(&mut r, &rows, false), BACK_PAGES as usize);
    let restart = |r: &mut Read| {
        let state = r.e.snapshot();
        r.e = Engine::restore(&state, "chat.example").unwrap();
        r.e.set_signed_in(true);
        r.e.set_member(true);
        r.e.set_time(T0 * 1_000);
    };
    let down_to = 4_860 - 50 - 39 * 100 + 1;
    assert_eq!(
        r.e.channels()[&r.channel].empty_rows(),
        Some((4_861, down_to))
    );
    restart(&mut r);
    // It goes on from there, to what there is to show.
    rows.push((4_861, false));
    rows.extend((4_862..4_900).map(|id| (id, true)));
    let asked = history(&mut r, &rows, false);
    assert!((2..=12).contains(&asked), "{asked}");
    restart(&mut r);
    assert!(history(&mut r, &rows, false) <= 3);

    // Nor again where something written there still waits.
    let (noted, now) = (r.e.channels()[&r.channel].empty_rows(), r.e.now_ms());
    r.e.set_signed_in(false);
    r.e.send_text(r.channel, "hello", now);
    restart(&mut r);
    assert!(!r.e.outbox().queue(r.channel).is_empty());
    assert_eq!(r.e.channels()[&r.channel].empty_rows(), noted);
}

/// A device whose key package can't be used is asked for one now and then,
/// as one with none is, and not again with every message.
#[test]
fn a_device_with_an_unusable_key_package_is_not_asked_for_one_at_every_turn() {
    let mut r = Read::owned();
    let owner = r.owner_key();
    let document = Some(two_devices(&r.e, 2));
    let listed = Change::UpdateIdentity(pb::UpdateIdentity { document });
    r.write(&owner, listed, None);
    let head = Head {
        sequence: r.log().head_sequence,
        hash: r.log().head_hash,
    };
    let group = r.e.device().create_group(r.channel, 0, head).unwrap();
    let slot = r.e.slots_mut().entry(r.channel).or_default();
    *slot.group_mut() = Some(group);
    *slot.lease_mut() = Some(head.sequence);
    let turn = |r: &mut Read| {
        *r.e.slots_mut().get_mut(&r.channel).unwrap().busy_mut() = true;
        r.e.follow_log(r.channel).unwrap();
        r.e.pump();
        let claims = |(_, asked): &(u64, Request)| matches!(asked, Request::ClaimKeyPackage(_));
        let asked = r.requests().iter().filter(|a| claims(a)).count();
        if asked > 0 {
            let package = pb::KeyPackage {
                package: vec![1, 2, 3],
            };
            let claim = |p: &Pending| matches!(p, Pending::Claim { .. });
            r.answer(claim, Reply::KeyPackage(package));
        }
        asked
    };
    assert_eq!([turn(&mut r), turn(&mut r), turn(&mut r)], [1, 0, 0]);
    let later = r.e.now_ms() + UNCLAIMABLE_WAITS_MS[0];
    r.e.set_time(later);
    *r.e.slots_mut().get_mut(&r.channel).unwrap().lease_mut() = Some(head.sequence);
    assert_eq!([turn(&mut r), turn(&mut r)], [1, 0]);
}

/// The group is gone, as after a server went back, while pages come.
#[test]
fn rows_read_without_a_group_are_read_again_once_there_is_one() {
    let mut r = Read::owned();
    let head = Head {
        sequence: 0,
        hash: [0; 32],
    };
    *r.e.slots_mut().entry(r.channel).or_default().group_mut() = None;
    let mut rows: Vec<(u64, bool)> = (1..=300).map(|id| (id, false)).collect();
    rows.extend((301..=700).map(|id| (id, true)));
    for filters in [false, true] {
        assert_eq!(history(&mut r, &rows, filters), 1);
        assert_eq!(r.e.channels()[&r.channel].empty_rows(), None);
    }
    let state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
    assert_eq!(state.empty_rows, []);
    let group = r.e.device().create_group(r.channel, 0, head).unwrap();
    *r.e.slots_mut().get_mut(&r.channel).unwrap().group_mut() = Some(group);
    // The page, those that show nothing, and the texts below them.
    assert_eq!(history(&mut r, &rows, false), 5);
    assert_eq!(r.e.channels()[&r.channel].empty_rows(), Some((701, 351)));
}

/// What of a text this device can't show may be shown later.
#[test]
fn texts_that_show_nothing_yet_are_not_noted_as_nothing() {
    let mut r = Read::owned();
    let (channel, now) = (r.channel, r.e.now_ms());
    r.e.send_text(channel, "hello", now);
    let head = r.log().head_sequence;
    let (sent, _) = r.send_queued(head).unwrap();
    let text = |id, control| pb::StoredMessage {
        id,
        channel,
        envelope: sent.envelope.clone(),
        control,
        ..Default::default()
    };
    // Copies of one text, of which it shows the first.
    for control in [false, true] {
        for ids in [1..=2, 3..=9] {
            let page = pb::Messages {
                messages: ids.map(|id| text(id, control)).collect(),
                ..Default::default()
            };
            r.e.read_back(channel, page, Back::default());
        }
        let noted = r.e.channels()[&channel].empty_rows().is_some();
        assert_eq!(noted, control);
    }
}

/// Who may tell a key, and where, of three channels Carol reads. In the
/// first only the owner may send.
fn read_only() -> (Read, Id, Id) {
    let mut r = Read::joined();
    let by = r.owner_key();
    let rules = r.channel;
    r.write(&by, channel("chat"), None);
    let chat = r.log().head_sequence;
    let quiet = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(rules)),
        subject: Some(pb::set_overwrite::Subject::Role(0)),
        allow: 0,
        deny: Permissions::SEND_MESSAGES.0,
    });
    r.write(&by, quiet, None);
    r.admit(&SigningKey::generate());
    r.e.tick(T0 * 1_000);
    (r, rules, chat)
}

#[test]
fn a_key_is_told_where_this_device_can_move_the_group() {
    let (mut r, rules, chat) = read_only();
    let me = r.e.identity();
    let nickname = Change::SetNickname(pb::SetNickname {
        member: me.to_vec(),
        nickname: "Al".into(),
        ..Default::default()
    });
    let gone = SigningKey::generate();
    r.admit(&gone);
    r.write(&gone, Change::Leave(pb::Leave {}), None);
    assert!(r.e.change(nickname, T0 * 1_000));
    r.submitted();
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(pb::EntryAccepted::default()),
    );
    let waits = |r: &Read| r.e.names_key_telling().map(|t| t.waits.clone());
    assert_eq!(waits(&r), Some([chat].into()));
    // Where it can't send there any more either, both stay chosen, and one
    // that reaches the rest is looked for with the entry that said so.
    let by = r.owner_key();
    let quiet = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(chat)),
        subject: Some(pb::set_overwrite::Subject::Role(0)),
        allow: 0,
        deny: Permissions::SEND_MESSAGES.0,
    });
    r.write(&by, quiet, None);
    r.e.telling_tick();
    assert_eq!(waits(&r), Some([rules, chat].into()));
}

#[test]
fn those_who_heard_a_key_wait_a_turn_more_once_a_group_can_take_it() {
    let (mut r, _, chat) = read_only();
    let dave = SigningKey::generate();
    r.admit(&dave);
    let key = r.step("plans");
    r.e.offer_names_key(key);
    let id = r.log().names_key_newest.unwrap();
    let mut telling = telling::Telling::of(&pb::NamesKeyTelling {
        key_id: id.to_vec(),
        newcomers: true,
        ..Default::default()
    })
    .unwrap();
    telling.at = Some(0);
    r.e.set_names_key_telling(Some(telling));
    r.channel = chat;
    r.e.telling_tick();
    let telling = |r: &Read| {
        r.e.outbox()
            .queue(chat)
            .iter()
            .any(|o| matches!(o, Outgoing::NamesKey))
    };
    assert_eq!(r.e.names_key_telling().unwrap().waits, [chat].into());
    let head = r.log().head_sequence;
    assert!(r.send_queued(head).is_none());
    assert!(!telling(&r));
    let at = r.e.telling_wakeup().unwrap();
    assert!((1..=10_000).contains(&(at - r.e.now_ms())));
    // It goes once it is this device's turn, if nobody else was first.
    r.e.tick(at);
    assert!(telling(&r));
    r.e.told_names_key(chat, id);
    assert_eq!(r.e.names_keys_told(), &BTreeSet::from([id]));
}

#[test]
fn members_who_see_their_first_channel_later_are_told_the_newest_key_there() {
    let mut r = Read::owned();
    let (bob, by) = (SigningKey::generate(), r.owner_key());
    r.admit(&bob);
    let sees = |channel: Id, allow: bool| {
        let view = Permissions::VIEW_CHANNEL.0;
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Member(bob.public().to_vec())),
            allow: if allow { view } else { 0 },
            deny: if allow { 0 } else { view },
        })
    };
    r.write(&by, sees(r.channel, false), None);
    r.write(&by, channel("side"), None);
    let side = r.log().head_sequence;
    r.write(&by, sees(side, false), None);
    r.step("plans");
    let id = r.log().names_key_newest.unwrap();
    r.e.names_keys_told_mut().insert(id);
    r.e.set_names_key_telling(None);
    let made = r.log().head_sequence;
    r.write(&by, sees(made, false), None);
    assert!(r.e.names_key_telling().is_none());
    r.write(&by, sees(side, true), None);
    let telling = r.e.names_key_telling().unwrap();
    assert!(!telling.told.contains(&side) && telling.told.contains(&r.channel));
    let at = r.e.telling_wakeup().unwrap();
    assert!((10_000..=60_000).contains(&(at - r.e.now_ms())));
    r.e.tick(at);
    let waits = |r: &Read| r.e.names_key_telling().unwrap().waits.clone();
    assert_eq!(waits(&r), [side].into());
    r.e.told_names_key(side, id);
    // Another channel is nothing new to them.
    r.write(&by, sees(made, true), None);
    assert!(r.e.names_key_telling().is_none());
}

/// Someone who names key after key, telling nobody, keeps no one waiting.
#[test]
fn a_name_waits_for_nobodys_key_and_whoever_holds_both_joins_them() {
    let mut r = Read::joined();
    let me = r.e.identity();
    let nickname = |name: &str| {
        Change::SetNickname(pb::SetNickname {
            member: me.to_vec(),
            nickname: name.into(),
            ..Default::default()
        })
    };
    let lost = r.step("plans");
    assert_eq!(r.e.names_key(), None);
    assert!(r.names().contains(names::PLACEHOLDER));
    assert!(r.e.change(nickname("Al"), T0 * 1000));
    let step = |entry: &Signed| open_entry(entry).unwrap().0.names_key;
    let taken = |r: &mut Read| {
        let entry = r.submitted().pop().expect("it is submitted");
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            Reply::EntryAccepted(pb::EntryAccepted::default()),
        );
        entry
    };
    assert!(step(&taken(&mut r)).is_some());
    let mine = r.e.names_key().expect("this identity made it");
    let shown = r.e.shown_community().unwrap();
    assert_eq!(shown.members[&me].nickname, "Al");
    // Whoever holds both joins them with their next entry, whatever it is,
    // so one key given to someone who joins later opens every name.
    r.e.offer_names_key(lost);
    assert!(r.names().contains("plans"));
    let invite = pb::CreateInvite {
        code_hash: invite_code_hash(b"later").to_vec(),
        ..Default::default()
    };
    assert!(r.e.change(Change::CreateInvite(invite), T0 * 1000));
    let joined = step(&taken(&mut r)).expect("it names one");
    assert_eq!(joined.older.len(), 2);
    let key = r.e.newest_names_key_held().unwrap();
    let opened = NamesKeys::of(r.log(), [key]);
    assert!(opened.holds(&lost) && opened.holds(&mine));
    assert_eq!(r.e.names_key(), Some(key));
}

/// Where nobody could be told a key, none is made: names stay as readable
/// as they were.
#[test]
fn a_community_with_only_voice_channels_goes_on_under_its_key() {
    let mut r = Read::owned();
    let (bob, carol) = (SigningKey::generate(), SigningKey::generate());
    r.admit(&bob);
    r.admit(&carol);
    let by = r.owner_key();
    let text = r.channel;
    let gone = Change::DeleteChannel(pb::DeleteChannel { channel: text });
    r.write(&by, gone, None);
    let submits = |r: &mut Read, change: Change| {
        assert!(r.e.change(change, T0 * 1000));
        let entry = r.submitted().pop().expect("it is submitted");
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            Reply::EntryAccepted(pb::EntryAccepted::default()),
        );
        entry
    };
    let kicked = submits(&mut r, kick(&bob));
    assert!(open_entry(&kicked).unwrap().0.names_key.is_none());
    let made = submits(&mut r, channel("plans"));
    assert_eq!(written(&made, &r.first).as_deref(), Some("plans"));
    // One is made as soon as it can be told.
    assert!(r.log().names_key_due);
}

#[test]
fn a_kick_and_whatever_is_written_after_someone_went_carry_a_new_names_key() {
    let mut r = Read::owned();
    let (bob, carol) = (SigningKey::generate(), SigningKey::generate());
    r.admit(&bob);
    r.admit(&carol);
    let carried = |r: &mut Read, change: Change| {
        assert!(r.e.change(change, T0 * 1000));
        let entry = r.submitted().pop().expect("it is submitted");
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            Reply::EntryAccepted(pb::EntryAccepted::default()),
        );
        assert!(r.e.names_key().is_some());
        open_entry(&entry).unwrap().0.names_key.is_some()
    };
    let slower = |seconds| {
        Change::EditChannel(pb::EditChannel {
            channel: 1,
            slowmode_seconds: Some(seconds),
            ..Default::default()
        })
    };
    assert!(!carried(&mut r, slower(5)));
    assert!(carried(&mut r, kick(&bob)));
    assert!(!carried(&mut r, slower(10)));
    r.write(&carol, Change::Leave(pb::Leave {}), None);
    assert!(carried(&mut r, slower(15)));
    assert!(!carried(&mut r, slower(20)));
}

#[test]
fn a_name_signed_again_after_someone_went_is_sealed_under_a_key_they_never_held() {
    let mut r = Read::owned();
    let bob = SigningKey::generate();
    r.admit(&bob);
    assert!(r.e.change(channel("plans"), T0 * 1000));
    let entry = r.submitted().pop().expect("the channel is submitted");
    assert_eq!(written(&entry, &r.first).as_deref(), Some("plans"));
    // Bob left first.
    let left = r.signed(&bob, Change::Leave(pb::Leave {}), None);
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::Error(pb::Error {
            code: ErrorCode::StaleHead.into(),
            ..Default::default()
        }),
    );
    let head = pb::Head {
        sequence: r.log().head_sequence + 1,
        ..Default::default()
    };
    r.answer(
        |p| matches!(p, Pending::Entries),
        Reply::Entries(pb::Entries {
            entries: vec![left],
            head: Some(head),
        }),
    );
    let entry = r.submitted().pop().expect("it is submitted again");
    assert_eq!(written(&entry, &r.first), None);
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(pb::EntryAccepted::default()),
    );
    let key = r.e.names_key().unwrap();
    assert_eq!(written(&entry, &key).as_deref(), Some("plans"));
    // It is told in the channel's group, once that takes messages.
    let id = r.log().names_key_newest.unwrap();
    assert_eq!(r.e.names_key_to_tell(), None, "there is nobody else");
    assert_eq!(r.e.names_keys_told(), &BTreeSet::from([id]));
    let carol = SigningKey::generate();
    r.admit(&carol);
    r.e.names_keys_told_mut().clear();
    r.e.plan_telling(0);
    r.e.telling_tick();
    let waits = |r: &Read| r.e.names_key_telling().map(|t| t.waits.clone());
    assert_eq!(waits(&r), Some([r.channel].into()));
    assert!(r.e.names_keys_told().is_empty());
    let head = r.log().head_sequence;
    assert_eq!(r.sent_at(head).1, Some(key));
    r.accept(1, T0);
    assert_eq!(r.e.names_keys_told(), &BTreeSet::from([id]));
    // A restart tells it no second time.
    let state = r.e.snapshot();
    r.e = Engine::restore(&state, "chat.example").unwrap();
    assert_eq!(r.e.names_key_to_tell(), None);
    assert_eq!(r.names(), ["general", "plans"].map(String::from).into());
    r.e.names_keys_told_mut().clear();
    assert_eq!(r.e.names_key_to_tell(), Some(id));
}

/// The entry that goes out once the wait this app drew is over.
fn after_the_wait(r: &mut Read) -> Option<Signed> {
    r.requests();
    let at = r.e.names_key_due_at()?;
    r.e.tick(at - 1);
    assert_eq!(r.submitted(), []);
    r.e.tick(at);
    assert_eq!(r.e.names_key_due_at(), None);
    r.submitted().pop()
}

#[test]
fn once_someone_left_an_app_writes_its_own_nickname_again_with_a_new_names_key() {
    let mut r = Read::owned();
    let people: [SigningKey; 6] = std::array::from_fn(|_| SigningKey::generate());
    for who in &people {
        r.admit(who);
    }
    let me = r.e.identity();
    let leave = |r: &mut Read, who: &SigningKey| {
        r.write(who, Change::Leave(pb::Leave {}), None);
        r.e.after_entry(vec![]);
    };
    let nickname = |r: &Read| r.e.shown_community().unwrap().members[&me].nickname.clone();
    let accept = |r: &mut Read| {
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            Reply::EntryAccepted(pb::EntryAccepted::default()),
        );
    };
    r.e.after_entry(vec![]);
    assert_eq!(r.e.names_key_due_at(), None, "nobody left");

    // One with no nickname stays without.
    leave(&mut r, &people[0]);
    let wait = r.e.names_key_due_at().unwrap() - r.e.now_ms();
    assert!((5_000..35_000).contains(&wait), "{wait}");
    let entry = after_the_wait(&mut r).expect("it is submitted");
    assert!(open_entry(&entry).unwrap().0.names_key.is_some());
    accept(&mut r);
    assert!(!r.log().names_key_due);
    assert_ne!(r.e.names_key(), Some(r.first));
    assert_eq!(nickname(&r), "");
    assert_eq!(r.e.names_key_due_at(), None);

    // One with a nickname keeps it, and the next key comes no sooner than
    // ten minutes after this one.
    let named = Change::SetNickname(pb::SetNickname {
        member: me.to_vec(),
        nickname: "Al".into(),
        ..Default::default()
    });
    assert!(r.e.change(named, r.e.now_ms()));
    accept(&mut r);
    leave(&mut r, &people[1]);
    let wait = r.e.names_key_due_at().unwrap() - r.e.now_ms();
    assert!((500_000..635_000).contains(&wait), "{wait}");
    let before = r.log().members[&me].sealed_nickname.clone();
    after_the_wait(&mut r).expect("it is submitted");
    // Another entry lands first: nothing is said, and it is seen again
    // whether a key is due.
    r.e.events_mut().clear();
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::Error(pb::Error {
            code: ErrorCode::StaleHead.into(),
            ..Default::default()
        }),
    );
    assert!(r.e.events().is_empty() && r.e.changes().is_empty());
    assert!(r.e.fetching_entries());
    r.answer(
        |p| matches!(p, Pending::Entries),
        Reply::Entries(pb::Entries {
            entries: vec![],
            head: Some(pb::Head {
                sequence: r.log().head_sequence,
                ..Default::default()
            }),
        }),
    );
    after_the_wait(&mut r).expect("it is submitted");
    accept(&mut r);
    assert_eq!(r.log().members[&me].sealed_nickname, before);
    assert_eq!(nickname(&r), "Al");
    assert!(!r.log().names_key_due);

    // Another app was first.
    leave(&mut r, &people[2]);
    assert!(r.e.names_key_due_at().is_some());
    let held = NamesKeys::of(r.log(), [r.e.names_key().unwrap()]);
    let (_, step) = names::next_step(Secrets::first(people[3].to_seed()).newest(), r.log(), &held);
    let theirs = names::nickname_again(r.log(), &held, &people[3].public()).unwrap();
    r.write(&people[3], theirs.clone(), Some(step));
    let own = names::nickname_again(r.log(), r.e.names_keys(), &me).unwrap();
    assert!(r.e.renews_names_key(&own) && !r.e.renews_names_key(&theirs));
    // Even one already queued.
    r.e.changes_mut().push_back(own.into());
    r.e.after_entry(vec![]);
    assert_eq!(r.e.names_key_due_at(), None);
    assert_eq!(r.submitted(), []);

    // Whoever appears offline is not shown to be there.
    r.e.offer_names_key(
        names::recover(
            &Secrets::first(people[3].to_seed()),
            &r.log().names_key_newest.unwrap(),
        )
        .unwrap(),
    );
    leave(&mut r, &people[4]);
    assert!(r.e.names_key_due_at().is_some());
    r.e.set_statuses_hidden(Some(true));
    assert_eq!(r.e.appears_offline(), Some(true));
    assert_eq!(after_the_wait(&mut r), None);
    assert_eq!(r.e.names_key_due_at(), None);
    assert!(r.log().names_key_due);
}

/// Another member names a key that opens nothing before it, and tells it.
fn part(r: &mut Read, who: &SigningKey, nickname: &str) -> NamesKey {
    let (key, step) = names::next_step(
        Secrets::first(who.to_seed()).newest(),
        r.log(),
        &NamesKeys::default(),
    );
    assert!(step.older.is_empty());
    let change = Change::SetNickname(pb::SetNickname {
        member: who.public().to_vec(),
        nickname: nickname.into(),
        ..Default::default()
    });
    r.write(who, change, Some(step));
    r.e.after_entry(vec![]);
    r.e.offer_names_key(key);
    key
}

#[test]
fn keys_that_open_no_other_are_joined_after_a_wait_though_nobody_changes_anything() {
    let mut r = Read::owned();
    let (bob, carol) = (SigningKey::generate(), SigningKey::generate());
    r.admit(&bob);
    r.admit(&carol);
    r.e.after_entry(vec![]);
    assert_eq!(r.e.names_key_due_at(), None);
    let theirs = part(&mut r, &bob, "Bobby");
    assert!(!r.log().names_key_due);
    assert_eq!(r.e.names_keys().roots().len(), 2);
    let wait = r.e.names_key_due_at().unwrap() - r.e.now_ms();
    assert!((500_000..635_000).contains(&wait), "{wait}");
    let entry = after_the_wait(&mut r).expect("it is submitted");
    let step = open_entry(&entry).unwrap().0.names_key.unwrap();
    assert_eq!(step.older.len(), 2);
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(pb::EntryAccepted::default()),
    );
    let joined = NamesKeys::of(r.log(), r.e.names_key());
    assert!(joined.holds(&theirs) && joined.holds(&r.first));
    assert_eq!(r.e.names_key_due_at(), None);

    // Not where the member appears offline.
    part(&mut r, &bob, "Rob");
    r.e.set_statuses_hidden(Some(true));
    assert_eq!(after_the_wait(&mut r), None);
    r.e.set_statuses_hidden(None);
    r.e.plan_names_key();
    assert!(r.e.names_key_due_at().is_some());

    // Another app joins them first: this one waits for its key, and writes
    // no more, though it doesn't hold it yet.
    let held = NamesKeys::of(r.log(), r.e.names_keys().roots().to_vec());
    let (key, step) = names::next_step(Secrets::first(carol.to_seed()).newest(), r.log(), &held);
    let again = names::nickname_again(r.log(), &held, &carol.public()).unwrap();
    r.write(&carol, again, Some(step));
    r.e.after_entry(vec![]);
    assert_eq!(r.e.names_keys().roots().len(), 2);
    assert_eq!(r.e.names_key_due_at(), None);
    r.e.offer_names_key(key);
    assert_eq!(r.e.names_keys().roots().len(), 1);
    assert_eq!(r.e.names_key_due_at(), None);
}

/// However often someone names keys that link to nothing.
#[test]
fn apps_join_keys_no_more_than_once_in_ten_minutes() {
    let (mut r, bob) = (Read::owned(), SigningKey::generate());
    let carol = SigningKey::generate();
    r.admit(&bob);
    r.admit(&carol);
    let (start, mut written) = (r.e.now_ms(), Vec::new());
    for minute in 1..=120 {
        r.e.tick(start + minute * 60_000);
        if let Some(entry) = r.submitted().pop() {
            written.push(minute);
            assert!(open_entry(&entry).unwrap().0.names_key.is_some());
            r.answer(
                |p| matches!(p, Pending::Submit(_)),
                Reply::EntryAccepted(pb::EntryAccepted::default()),
            );
        }
        if minute == 60 {
            // Another app's, just as this one's turn comes nearer.
            let held = NamesKeys::of(r.log(), r.e.names_keys().roots().to_vec());
            let (key, step) =
                names::next_step(Secrets::first(carol.to_seed()).newest(), r.log(), &held);
            let again = names::nickname_again(r.log(), &held, &carol.public()).unwrap();
            r.write(&carol, again, Some(step));
            r.e.after_entry(vec![]);
            r.e.offer_names_key(key);
            written.push(minute);
        }

        let nickname = format!("Bob {minute}");
        part(&mut r, &bob, &nickname);
    }
    // They are joined all the same.
    assert!(written.len() >= 6, "{written:?}");
    // Another app's puts this one's off only for as long as it takes to come.
    let apart = |w: &[u64]| w[1] - w[0] >= 10 || w.contains(&60);
    assert!(written.windows(2).all(apart), "{written:?}");
}

/// Two who each name a key before hearing of the other's.
#[test]
fn a_key_this_device_made_is_told_though_another_is_the_newest_since() {
    let mut r = Read::owned();
    let bob = SigningKey::generate();
    r.admit(&bob);
    let mine = r.step("plans");
    let (theirs, step) = {
        let held = NamesKeys::of(r.log(), [r.first]);
        names::next_step(Secrets::first(bob.to_seed()).newest(), r.log(), &held)
    };
    let mut nickname = Change::SetNickname(pb::SetNickname {
        member: bob.public().to_vec(),
        nickname: "Bobby".into(),
        ..Default::default()
    });
    names::seal_change(&mut nickname, &theirs, true);
    r.write(&bob, nickname, Some(step));
    let made = r.log().names_key(&names::check(&mine));
    assert_ne!(r.log().names_key_newest, made);
    assert_eq!(r.e.names_key_to_tell(), made);
    r.e.offer_names_key(theirs);
    assert_eq!(r.e.names_key_to_tell(), made);
}

/// Fifty go one after another while the channel's group can't follow.
#[test]
fn keys_named_while_a_channel_cannot_move_leave_one_message_for_all() {
    let mut r = Read::owned();
    r.admit(&SigningKey::generate());
    let people: Vec<SigningKey> = (0..53).map(|_| SigningKey::generate()).collect();
    for who in &people {
        r.admit(who);
    }
    let submit = |r: &mut Read, change: Change, at: u64| {
        assert!(r.e.change(change, T0 * 1000 + at));
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            Reply::EntryAccepted(pb::EntryAccepted::default()),
        );
        r.requests();
    };
    let telling = |r: &Read| {
        let outbox = &r.e.outbox().queue(r.channel);
        outbox
            .iter()
            .filter(|o| matches!(o, Outgoing::NamesKey))
            .count()
    };
    for (n, who) in (1..).zip(&people[3..]) {
        submit(&mut r, kick(who), 100 * n);
    }
    let first = r.log().names_ids[1];
    assert_ne!(r.log().names_key_newest, Some(first));
    assert!(r.e.outbox().queue(r.channel).is_empty());
    // Connecting again and again adds none.
    for _ in 0..3 {
        r.e.plan_telling(0);
        r.e.telling_tick();
    }
    let key = r.e.names_key().unwrap();
    let head = r.log().head_sequence;
    assert_eq!(r.sent_at(head + 2).1, Some(key));
    // One named while that is on its way goes after it.
    submit(&mut r, kick(&people[0]), 5100);
    submit(&mut r, channel("plans"), 5200);
    assert_ne!(r.e.names_key(), Some(key));
    assert_eq!(telling(&r), 1);
    r.accept(1, T0);
    assert_eq!(telling(&r), 1);
    let key = r.e.names_key().unwrap();
    assert_eq!(r.sent_at(head + 2).1, Some(key));
    r.accept(2, T0);
    assert_eq!(telling(&r), 0);
    // Two more minutes apart are told with one, ten after the last.
    submit(&mut r, kick(&people[1]), 60_000);
    submit(&mut r, kick(&people[2]), 120_000);
    assert_eq!(r.send_queued(head + 4).map(|(m, _)| m.channel), None);
    r.e.tick(T0 * 1000 + 700_000);
    assert_eq!(telling(&r), 1);
    // A message of any kind that carries it first spares the one for it.
    let newest = r.log().names_key_newest.unwrap();
    r.e.told_names_key(r.channel, newest);
    assert_eq!(r.send_queued(head + 4).map(|(m, _)| m.channel), None);
    assert_eq!(telling(&r), 0);
    let newest = r.log().names_key_newest.unwrap();
    assert_eq!(r.e.names_keys_told(), &BTreeSet::from([newest]));
    // What was told where is kept.
    r.e.names_keys_told_mut().clear();
    r.e.plan_telling(9);
    r.e.told_names_key(r.channel, newest);
    r.e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
    let telling = r.e.names_key_telling().unwrap();
    assert_eq!((telling.id, &telling.told), (newest, &[r.channel].into()));
}

/// The account's new identity derives none of the keys its old one made.
#[test]
fn names_stay_shown_after_a_key_change() {
    let mut r = Read::owned();
    r.step("plans");
    r.step("trips");
    let state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
    let mut next = engine();
    for key in r.e.kept_names_keys() {
        next.offer_names_key(key);
    }
    for entry in &state.log {
        next.take_entry(entry);
    }
    r.e = next;
    assert_eq!(
        r.names(),
        ["general", "plans", "trips"].map(String::from).into()
    );
}

/// The only member, on their only device, in a group of its own, having read
/// all there is, without the key of the names.
fn lost() -> Read {
    let mut r = Read::owned();
    let alone = Head {
        sequence: r.log().head_sequence,
        hash: r.log().head_hash,
    };
    let group = r.e.device().create_group(r.channel, 0, alone).unwrap();
    *r.e.slots_mut().entry(r.channel).or_default().group_mut() = Some(group);
    let ch = r.e.channels_mut().entry(r.channel).or_default();
    ch.set_ready(true);
    ch.set_newest_read(true);
    r.e.set_names_keys(NamesKeys::default());
    // In place of the first, which it never had.
    r.e.device_mut().carry_names_key([0; 32]);
    r
}

fn rename(r: &Read, name: &str) -> Change {
    Change::EditChannel(pb::EditChannel {
        channel: r.channel,
        name: Some(name.into()),
        ..Default::default()
    })
}

#[test]
fn names_are_given_up_only_where_nobody_else_can_hold_their_key() {
    assert!(lost().e.names_lost());
    type Case = (&'static str, bool, fn(&mut Read));
    // Each with whether the person may say that names go anew.
    let cases: [Case; 22] = [
        ("another member", true, |r| r.admit(&SigningKey::generate())),
        ("a member with no device in the group", true, |r| {
            r.admit(&SigningKey::generate());
            let head = Head {
                sequence: r.log().head_sequence,
                hash: r.log().head_hash,
            };
            let group = r.e.device().create_group(r.channel + 9, 0, head).unwrap();
            *r.e.slots_mut().get_mut(&r.channel).unwrap().group_mut() = Some(group);
        }),
        ("a member who may not manage it", false, |r| {
            r.e.community_mut().as_mut().unwrap().owner = SigningKey::generate().public();
        }),
        ("a conversation", false, |r| {
            r.e.community_mut().as_mut().unwrap().kind = pb::SpaceKind::Group;
        }),
        ("another device in the log", true, |r| {
            let own = r.e.keys().document.clone();
            r.e.keys_mut().document = two_devices(&r.e, 2);
            let document = Some(r.e.keys().document.clone());
            let owner = r.owner_key();
            let listed = Change::UpdateIdentity(pb::UpdateIdentity { document });
            r.write(&owner, listed, None);
            r.e.keys_mut().document = own;
            let sequence = r.log().head_sequence;
            let head = Head {
                sequence,
                hash: r.log().head_hash,
            };
            let group = r.e.device().create_group(r.channel + 9, 0, head).unwrap();
            *r.e.slots_mut().get_mut(&r.channel).unwrap().group_mut() = Some(group);
        }),
        ("another device not in the log yet", true, |r| {
            r.e.keys_mut().document = two_devices(&r.e, 2);
        }),
        ("another device in the group", true, |r| {
            let (other, head) = (
                engine(),
                Head {
                    sequence: 9,
                    hash: [0; 32],
                },
            );
            let group = other.device().create_group(r.channel, 0, head).unwrap();
            *r.e.slots_mut().get_mut(&r.channel).unwrap().group_mut() = Some(group);
        }),
        ("a group behind the log", true, |r| {
            let head = Head {
                sequence: 0,
                hash: [0; 32],
            };
            let group = r.e.device().create_group(r.channel + 9, 0, head).unwrap();
            *r.e.slots_mut().get_mut(&r.channel).unwrap().group_mut() = Some(group);
        }),
        ("no group", false, |r| {
            *r.e.slots_mut().get_mut(&r.channel).unwrap().group_mut() = None
        }),
        ("a group not ordered", false, |r| {
            *r.e.slots_mut().get_mut(&r.channel).unwrap().unordered_mut() = true;
        }),
        ("a commit past the log", false, |r| {
            *r.e.slots_mut().get_mut(&r.channel).unwrap().beyond_mut() = Some((99, 0, 0));
        }),
        ("commits to come", true, |r| {
            let (slot, asked) = (r.channel, pb::GetCommits::default());
            let pending = Pending::Commits {
                slot,
                searching: false,
            };
            r.e.request(pending, Request::GetCommits(asked));
        }),
        ("a channel not ready", false, |r| {
            r.e.channels_mut()
                .get_mut(&r.channel)
                .unwrap()
                .set_ready(false);
        }),
        ("history to come", false, |r| {
            r.e.channels_mut()
                .get_mut(&r.channel)
                .unwrap()
                .set_newest_read(false);
        }),
        ("keys told to come", false, |r| {
            r.e.ask_control_rows(r.channel)
        }),
        ("a message to open", false, |r| {
            let ch = r.e.channels_mut().get_mut(&r.channel).unwrap();
            ch.early_mut().push(pb::StoredMessage::default());
        }),
        ("a channel nothing is known of", false, |r| {
            let owner = r.owner_key();
            r.write(&owner, channel("plans"), None);
        }),
        ("entries to come", false, |r| r.e.set_fetching_entries(true)),
        ("not signed in", false, |r| r.e.set_signed_in(false)),
        ("a server that hides changes", false, |r| {
            r.e.set_hiding_changes(true)
        }),
        ("another log", false, |r| r.e.found_to_differ()),
        ("a side of a split to carry", false, |r| {
            r.e.push_lost_branch(Signed::default());
        }),
    ];
    for (what, may, make) in cases {
        let mut r = lost();
        make(&mut r);
        assert!(!r.e.names_lost(), "{what}");
        assert_eq!(r.e.may_name_anew(), may, "{what}");
        let (c, change) = (r.log().clone(), rename(&r, "lobby"));
        assert!(r.e.waits_for_names_key(&c, &change), "{what}");
        assert_eq!(r.e.names_key_for(&c, &change), (None, None), "{what}");
        // Of that change alone, once said.
        r.e.set_anew(vec![change.clone()]);
        assert_eq!(r.e.waits_for_names_key(&c, &change), !may, "{what}");
        assert_eq!(r.e.names_key_for(&c, &change).1.is_some(), may, "{what}");
        assert!(r.e.waits_for_names_key(&c, &rename(&r, "hall")), "{what}");
    }
    // A key the log names nowhere, which any member can send, or eight.
    let mut r = lost();
    for n in 0..20 {
        r.e.offer_names_key([n; 32]);
    }
    assert!(r.e.names_lost());
    assert_eq!(r.e.kept_names_keys().count(), NAMES_KEYS_WAITING);
    // With no text channel nothing brings one.
    let owner = r.owner_key();
    let channel = r.channel;
    let gone = Change::DeleteChannel(pb::DeleteChannel { channel });
    r.write(&owner, gone, None);
    assert!(r.e.names_lost() && r.e.may_name_anew());
    // Nor where this device holds them all.
    let mut r = lost();
    let first = r.first;
    r.e.offer_names_key(first);
    assert!(!r.e.names_lost() && !r.e.may_name_anew());
}

/// What else says that this device may be behind, or that an answer is due.
#[test]
fn names_are_not_given_up_while_this_device_may_be_behind() {
    type Case = (&'static str, bool, fn(&mut Read));
    // Each with whether the person may say that names go anew.
    let cases: [Case; 4] = [
        ("reading a replica", false, |r| {
            r.e.set_reading(Some(("home.example".into(), 0)))
        }),
        ("changes being given back", false, |r| {
            r.e.seem_giving_back()
        }),
        ("a side of a split on offer", false, |r| {
            r.e.offered_lost_branch(pb::LostBranch {
                entries: vec![Signed::default()],
            })
        }),
        ("segments to come", true, |r| {
            let (slot, asked) = (r.channel, pb::GetSegments::default());
            let pending = Pending::Segments {
                slot,
                of: None,
                page: None,
            };
            r.e.request(pending, Request::GetSegments(asked));
        }),
    ];
    for (what, may, make) in cases {
        let mut r = lost();
        make(&mut r);
        assert!(!r.e.names_lost(), "{what}");
        assert_eq!(r.e.may_name_anew(), may, "{what}");
    }
}

/// Who manages nothing waits three days for a key, and only while this device
/// is in step and has read the newest messages.
#[test]
fn nobody_may_name_anew_by_waiting_while_this_device_may_be_behind() {
    type Case = (&'static str, bool, fn(&mut Read));
    // Each with whether they still may.
    let cases: [Case; 19] = [
        ("nothing", true, |_| {}),
        ("commits to come", true, |r| {
            let (slot, asked) = (r.channel, pb::GetCommits::default());
            let pending = Pending::Commits {
                slot,
                searching: false,
            };
            r.e.request(pending, Request::GetCommits(asked));
        }),
        ("no group", false, |r| {
            *r.e.slots_mut().get_mut(&r.channel).unwrap().group_mut() = None
        }),
        ("a group not ordered", false, |r| {
            *r.e.slots_mut().get_mut(&r.channel).unwrap().unordered_mut() = true;
        }),
        ("a commit past the log", false, |r| {
            *r.e.slots_mut().get_mut(&r.channel).unwrap().beyond_mut() = Some((99, 0, 0));
        }),
        ("a channel not ready", false, |r| {
            r.e.channels_mut()
                .get_mut(&r.channel)
                .unwrap()
                .set_ready(false);
        }),
        ("history to come", false, |r| {
            r.e.channels_mut()
                .get_mut(&r.channel)
                .unwrap()
                .set_newest_read(false);
        }),
        ("keys told to come", false, |r| {
            r.e.ask_control_rows(r.channel)
        }),
        ("a message to open", false, |r| {
            let ch = r.e.channels_mut().get_mut(&r.channel).unwrap();
            ch.early_mut().push(pb::StoredMessage::default());
        }),
        ("a channel nothing is known of", false, |r| {
            let owner = r.owner_key();
            r.write(&owner, channel("plans"), None);
        }),
        ("entries to come", false, |r| r.e.set_fetching_entries(true)),
        ("not signed in", false, |r| r.e.set_signed_in(false)),
        ("reading a replica", false, |r| {
            r.e.set_reading(Some(("home.example".into(), 0)))
        }),
        ("a server that hides changes", false, |r| {
            r.e.set_hiding_changes(true)
        }),
        ("another log", false, |r| r.e.found_to_differ()),
        ("changes being given back", false, |r| {
            r.e.seem_giving_back()
        }),
        ("a side of a split to carry", false, |r| {
            r.e.push_lost_branch(Signed::default());
        }),
        ("a side of a split on offer", false, |r| {
            r.e.offered_lost_branch(pb::LostBranch {
                entries: vec![Signed::default()],
            })
        }),
        ("no member", false, |r| r.e.set_member(false)),
    ];
    for (what, may, make) in cases {
        let (mut r, _) = lost_in_a_group();
        make(&mut r);
        assert_eq!(r.e.may_name_anew_at().is_some(), may, "{what}");
    }
}

/// A message brings a key and, as its sender's head, an entry this device
/// hasn't got: it may be the one that names it.
#[test]
fn names_wait_for_an_entry_a_message_tells_of() {
    let mut r = lost();
    let owner = r.owner_key();
    let (key, step) = names::next_step(
        Secrets::first(owner.to_seed()).newest(),
        r.log(),
        &NamesKeys::default(),
    );
    let entry = r.signed(&owner, channel("plans"), Some(step));
    let carried = CarriedNamesKeys {
        from: owner.public(),
        first: None,
        newest: Some(key),
    };
    r.e.offer_carried_names_keys(r.channel, &carried);
    let device = SigningKey::generate().public();
    r.e.heard(r.channel, 1, device, entry, T0);
    assert!(!r.e.heads_settled() && r.e.fetching_entries());
    assert!(!r.e.names_lost() && !r.e.may_name_anew());
}

/// Keys no entry names yet wait, and no one member can crowd the others'
/// out.
#[test]
fn one_member_pushes_out_no_key_another_brought() {
    let mut r = lost();
    let owner = r.owner_key();
    let (key, step) = names::next_step(
        Secrets::first(owner.to_seed()).newest(),
        r.log(),
        &NamesKeys::default(),
    );
    let from = |who: &SigningKey, newest| CarriedNamesKeys {
        from: who.public(),
        first: None,
        newest: Some(newest),
    };
    let channel_id = r.channel;
    r.e.offer_carried_names_keys(channel_id, &from(&owner, key));
    let mallory = SigningKey::generate();
    // Nor over several starts of the app.
    for start in 0..5 {
        for n in 0..20 {
            let key = from(&mallory, [20 * start + n; 32]);
            r.e.offer_carried_names_keys(channel_id, &key);
        }
        assert_eq!(
            r.e.names_keys_waiting().len(),
            1 + NAMES_KEYS_WAITING_OF_ONE
        );
        let kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        assert_eq!(kept.names_keys_waiting(), r.e.names_keys_waiting());
        r.e.set_names_keys_waiting(kept.names_keys_waiting().clone());
    }
    r.write(&owner, channel("plans"), Some(step));
    assert!(r.e.names_keys().holds(&key));
}

#[test]
fn what_was_said_of_one_change_holds_for_no_later_one() {
    let mut r = lost();
    r.admit(&SigningKey::generate());
    let (change, now) = (rename(&r, "lobby"), r.e.now_ms());
    assert!(!r.e.change(change.clone(), now));
    assert!(r.e.change_anew(change.clone(), now));
    r.e.pump();
    assert_eq!(r.submitted().len(), 1);
    // The connection goes before an answer: the same words, said plainly.
    r.e.disconnected();
    r.e.set_signed_in(true);
    let ch = r.e.channels_mut().get_mut(&r.channel).unwrap();
    ch.set_ready(true);
    ch.set_newest_read(true);
    *r.e.slots_mut().get_mut(&r.channel).unwrap().unordered_mut() = false;
    assert!(r.e.may_name_anew());
    assert!(!r.e.change(change, now));
    assert_eq!(r.submitted(), []);
}

/// As many keys that no entry names as wait at most, then new keys for the
/// account: its new session gets the log only after the keys.
#[test]
fn the_keys_that_open_names_outlast_those_no_entry_names_at_a_change_of_keys() {
    let mut r = Read::owned();
    for n in 1..=NAMES_KEYS_WAITING {
        r.e.offer_names_key([n as u8; 32]);
    }
    let kept: Vec<_> = r.e.kept_names_keys().collect();
    assert_eq!(kept.len(), NAMES_KEYS_WAITING + 1);
    let mut next = engine();
    for key in kept {
        next.offer_names_key(key);
    }
    let log = r.log().clone();
    next.set_community(Some(log));
    next.learn_names_keys();
    assert!(next.names_keys().holds(&r.first));
}

/// The log's first key is gone, and two named one each since.
#[test]
fn keys_that_parted_are_joined_where_the_first_is_gone() {
    let (mut r, bob) = (lost(), SigningKey::generate());
    r.admit(&bob);
    let (change, now) = (rename(&r, "lobby"), r.e.now_ms());
    assert!(r.e.change_anew(change, now));
    r.e.pump();
    r.submitted();
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(pb::EntryAccepted::default()),
    );
    part(&mut r, &bob, "Bobby");
    assert_eq!(r.e.names_keys().roots().len(), 2);
    let entry = after_the_wait(&mut r).expect("it is submitted");
    let step = open_entry(&entry).unwrap().0.names_key.unwrap();
    assert_eq!(step.older.len(), 2);
}

/// The document of `e`'s identity, with another device beside its own.
pub(crate) fn two_devices(e: &Engine, version: u64) -> Signed {
    use moose_core::identity::issue_device_certificate;
    use moose_core::keys::Purpose;
    let phone = SigningKey::generate().public();
    let phone = issue_device_certificate(&e.keys().identity, phone, "Phone", 1);
    let mut body = pb::IdentityDocument::decode(e.keys().document.body.as_slice()).unwrap();
    body.devices.push(phone);
    body.version = version;
    let purpose = Purpose::IdentityDocument;
    e.keys().identity.sign(purpose, body.encode_to_vec())
}

#[test]
fn a_page_of_history_must_come_before_names_are_given_up() {
    let mut r = lost();
    r.e.channels_mut()
        .get_mut(&r.channel)
        .unwrap()
        .set_ready(false);
    r.e.in_step(r.channel).unwrap();
    assert!(!r.e.names_lost());
    history(&mut r, &[(1, true)], true);
    assert!(r.e.names_lost());
}

/// `who`'s profile behind `member`, by a document of `version`.
fn profile_of(who: &SigningKey, version: u64, member: &PublicKey) -> Vec<u8> {
    let document = document_of(who, version);
    let document = moose_core::identity::verify_document(&document).unwrap();
    moose_core::member::profile(who, &document, member)
}

/// Who `text`, sent and taken as `id`, says stands behind its sender, whose
/// profile `changes` while it is on its way.
fn says(r: &mut Read, id: u64, text: Queued, changes: Option<Vec<u8>>) -> Option<PublicKey> {
    *r.e.slots_mut().entry(r.channel).or_default().busy_mut() = true;
    r.e.outbox_mut()
        .queue_mut(r.channel)
        .push_back(Outgoing::Text(text));
    let head = r.log().head_sequence;
    let (_, opened) = r.send_queued(head).expect("a message");
    if let Some(changes) = changes {
        r.e.set_member_profile(changes);
    }
    r.accept(id, T0);
    let me = r.e.identity();
    let behind = moose_core::member::open_profile(&opened.profile, &me);
    behind.ok().map(|p| p.identity_key)
}

#[test]
fn a_change_of_keys_while_a_text_is_on_its_way_goes_with_the_next() {
    let mut r = Read::joined();
    let me = r.e.identity();
    let people = [SigningKey::generate(), SigningKey::generate()];
    r.e.set_member_profile(profile_of(&people[0], 1, &me));
    let next = profile_of(&people[1], 1, &me);
    let first = says(&mut r, 1, Queued::text("a"), Some(next));
    assert_eq!(first, Some(people[0].public()));
    let second = says(&mut r, 2, Queued::text("b"), None);
    assert_eq!(second, Some(people[1].public()));
}

/// An app that was closed reads some of a member's texts, not all: whichever
/// it is, it tells who they are.
#[test]
fn every_text_of_a_member_tells_who_they_are() {
    let mut r = Read::joined();
    let me = r.e.identity();
    let who = SigningKey::generate();
    r.e.set_member_profile(profile_of(&who, 1, &me));
    let timed = || {
        let mut text = Queued::text("timed");
        text.lasting = Lasting::text(86_400);
        text
    };
    let reply = || {
        let thread = ThreadRef {
            id: 1,
            hash: [1; 32],
        };
        let content = Queued::text("a reply").content;
        Queued::placed(content, Some(thread))
    };
    let texts = [timed(), reply(), Queued::text("a"), Queued::text("b")];
    for (id, text) in (1..).zip(texts) {
        assert_eq!(says(&mut r, id, text, None), Some(who.public()), "{id}");
    }
}

/// The server sees a text's size: it is the same whether or not its sender
/// has a profile to tell.
#[test]
fn a_text_is_as_long_from_a_member_with_a_profile_as_from_one_without() {
    // How long a text of so many letters is, the tokens it asks for before it
    // is sealed, and those it takes.
    let size = |with_profile: bool, letters: usize| {
        let mut r = Read::joined();
        if with_profile {
            let key = SigningKey::from_seed(&r.e.keys().identity.to_seed());
            r.e.set_member_profile(crate::names::behind::tests::says(
                &SigningKey::generate(),
                1,
                &key,
            ));
            r.e.set_profile_key(vec![7; 32]);
        }
        let head = r.log().head_sequence;
        *r.e.slots_mut().entry(r.channel).or_default().busy_mut() = true;
        let text = Queued::text(&"a".repeat(letters));
        let reckoned = r.e.sealed_bytes(&text.content);
        r.e.outbox_mut()
            .queue_mut(r.channel)
            .push_back(Outgoing::Text(text));
        let (sent, _) = r.send_queued(head).expect("a message");
        let size = sent.envelope.len();
        let tokens = |bytes| moose_core::tokens::tokens_for_message(bytes, false);
        (size, tokens(reckoned), tokens(size))
    };
    for letters in [1, 100, 200, 500, 906, 1_155, 1_500, 3_000] {
        assert_eq!(size(true, letters), size(false, letters), "{letters}");
    }
    // The first length that takes two tokens, and that it asks two for: a text
    // that asked for too few would go signed in; one that asks for more than
    // it takes keeps them.
    let first = |two: fn((usize, usize, usize)) -> bool| {
        let (mut one, mut more) = (0, 1_500);
        while one + 1 < more {
            let between = (one + more) / 2;
            if two(size(true, between)) {
                more = between;
            } else {
                one = between;
            }
        }
        more
    };
    let (asks, takes) = (first(|s| s.1 == 2), first(|s| s.2 == 2));
    assert!(asks <= takes && takes < asks + 200, "{asks} {takes}");
}

/// What 0.17.2 saved and wrote: the profile holds the whole document, sealed
/// under the names key in a text.
#[test]
fn who_a_member_is_is_read_from_what_was_there_before_every_text_told_it() {
    let mut r = Read::joined();
    let member = SigningKey::generate().public();
    let people = [SigningKey::generate(), SigningKey::generate()];
    let old = |who: &SigningKey| {
        let binding = pb::MemberBinding {
            identity_key: who.public().to_vec(),
            member_key: member.to_vec(),
            ..Default::default()
        };
        let purpose = moose_core::keys::Purpose::MemberBinding;
        pb::MemberProfile {
            identity_document: Some(document_of(who, 7)),
            binding: Some(who.sign(purpose, binding.encode_to_vec())),
        }
        .encode_to_vec()
    };
    let saved = old(&people[0]);
    let sealed = names::seal(&r.first, names::Field::Profile, &saved);
    let now = Some(people[0].public());
    let is = |e: &Engine| e.member_profile(&member).map(|p| p.identity_key);
    let written = crate::names::behind::Written {
        server_time: 1,
        head: None,
    };
    r.e.offer_profile(&member, &[], &sealed, &written);
    assert!(is(&r.e).is_none() && r.e.unconfirmed(&member));

    let state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
    assert_eq!(state.member_profiles, [saved]);
    let mut e = crate::names::behind::tests::from_before(&r.e);
    assert!(is(&e) == now && !e.doubted(&member));
    e.offer_profile(&member, &profile_of(&people[1], 1, &member), &[], &written);
    assert!(is(&e).is_none() && e.doubted(&member));
}

#[test]
fn a_message_cannot_put_in_a_names_key_the_log_does_not_name() {
    let mut r = Read::joined();
    let key = r.step("plans");
    let carried = |newest: NamesKey| CarriedNamesKeys {
        from: SigningKey::generate().public(),
        first: Some([1; 32]),
        newest: Some(newest),
    };
    for n in 0..20 {
        r.e.offer_carried_names_keys(r.channel, &carried([n; 32]));
    }
    assert_eq!(r.e.names_keys_waiting().len(), NAMES_KEYS_WAITING);
    assert_eq!(r.e.names_key(), None);
    r.e.offer_carried_names_keys(r.channel, &carried(key));
    assert_eq!(r.e.names_key(), Some(key));
    // Its maker reaches everyone, so there is no one to tell it on to.
    r.e.tick((T0 + 60) * 1000);
    let newest = r.log().names_key_newest.unwrap();
    assert_eq!(r.e.names_keys_told(), &BTreeSet::from([newest]));
}

/// A group conversation whose names nobody can read, to `r`'s member, who
/// manages nothing there.
pub(crate) fn lost_in_a_group() -> (Read, SigningKey) {
    let (mut r, bob) = (lost(), SigningKey::generate());
    r.admit(&bob);
    r.e.community_mut().as_mut().unwrap().kind = pb::SpaceKind::Group;
    let _ = r.e.take();
    (r, bob)
}

#[test]
fn a_member_of_a_group_names_its_names_anew_after_three_days_without_a_key() {
    let (mut r, bob) = lost_in_a_group();
    assert!(!r.e.may_name_anew());
    let (start, me) = (r.e.now_ms(), r.e.identity());
    let at = r.e.may_name_anew_at().expect("they may, later");
    assert_eq!(at - start, 3 * 24 * 60 * 60 * 1000);
    assert!(!r.e.name_anew(at - 1));
    assert_eq!(r.submitted(), []);
    let nickname = r.log().members[&me].nickname.clone();
    assert!(r.e.name_anew(at));
    assert!(!r.e.name_anew(at), "once is enough");
    let entry = r.submitted().pop().expect("it goes out");
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(pb::EntryAccepted::default()),
    );
    assert_eq!(r.e.names_keys().roots().len(), 1);
    assert_eq!(r.e.may_name_anew_at(), None);
    assert_eq!(r.e.named_anew().map(|(by, _)| by), Some(me));
    let shown = r.e.shown_community().unwrap();
    assert_eq!(shown.members[&me].nickname, nickname);
    let step = open_entry(&entry).unwrap().0.names_key.unwrap();
    assert!(step.older.is_empty());
    let _ = bob;
}

#[test]
fn a_device_that_reads_no_name_plans_at_once_to_ask_for_the_key() {
    let mut r = lost();
    let start = r.e.now_ms();
    // Nothing else is due by then, so the time to ask is what wakes it.
    let _ = r.e.take();
    let ask = r.e.names_ask().and_then(|a| a.wakeup());
    let ask = ask.expect("it is planned");
    assert!((10_000..15_000).contains(&(ask - start)), "{}", ask - start);
    assert!(r.e.next_wakeup().is_some_and(|at| at <= ask));
    // The key came before that: nobody is asked, and the app saves it at
    // once, as nobody may tell it again.
    let heard = CarriedNamesKeys {
        from: r.owner.public(),
        first: Some(r.first),
        newest: None,
    };
    r.e.take_keep();
    r.e.offer_carried_names_keys(r.channel, &heard);
    assert_eq!(r.e.take_keep(), Keep::State);
    let _ = r.e.take();
    assert!(r.e.names_ask().is_none());
}

/// The keys carried by a message of `who`, who holds none.
fn blank(who: &SigningKey) -> CarriedNamesKeys {
    CarriedNamesKeys {
        from: who.public(),
        first: None,
        newest: None,
    }
}

/// Others who ask put this device's own request off, each member once, and
/// use up none of its own. Those read again on a later connection don't
/// even do that.
#[test]
fn others_who_ask_for_the_names_put_ones_own_request_off_by_minutes() {
    let mut r = lost();
    let start = r.e.now_ms();
    let due = |r: &Read| r.e.names_ask().and_then(|a| a.wakeup());
    let (eve, bob) = (SigningKey::generate(), SigningKey::generate());
    assert!(r.e.leaves_names_ask(&blank(&eve), false));
    let planned = due(&r).expect("it is planned");
    assert!(planned < start + 15_000);
    assert!(r.e.leaves_names_ask(&blank(&eve), true));
    let later = due(&r).expect("it still asks");
    assert!((300_000..600_000).contains(&(later - start)));
    for minute in 1..5 {
        r.e.set_time(start + minute * 60_000);
        assert!(r.e.leaves_names_ask(&blank(&eve), true));
        assert_eq!(due(&r), Some(later));
    }
    assert!(r.e.leaves_names_ask(&blank(&bob), true));
    assert!(due(&r).is_some_and(|at| at > later && at < start + 20 * 60_000));
}

/// Whoever joined after a key was named, and got an older one alone, soon
/// asks for it; who was there before waits until it is told.
#[test]
fn whoever_joined_after_a_key_was_named_asks_for_it_soon() {
    for joined_after in [true, false] {
        let mut r = Read::of(engine(), SigningKey::generate());
        let me = SigningKey::from_seed(&r.e.keys().identity.to_seed());
        for joins in [!joined_after, joined_after] {
            r.e.set_time(r.e.now_ms() + 60_000);
            if joins {
                r.admit(&me);
            } else {
                r.step("plans");
            }
        }
        r.e.set_member(true);
        r.e.set_names_ask(None);
        assert!(!r.e.names_keys().roots().is_empty());
        r.e.plan_names_ask();
        let ask = r.e.names_ask().and_then(|a| a.wakeup());
        let wait = ask.expect("it is planned") - r.e.now_ms();
        if joined_after {
            assert!((10_000..15_000).contains(&wait), "{wait}");
        } else {
            assert!(wait >= 12 * 60_000, "{wait}");
        }
    }
}

fn nickname(of: &SigningKey, nickname: &str) -> Change {
    Change::SetNickname(pb::SetNickname {
        member: of.public().to_vec(),
        nickname: nickname.into(),
        ..Default::default()
    })
}

/// `who` names a key with their nickname.
fn names_a_key(r: &mut Read, who: &SigningKey) {
    let held = NamesKeys::of(r.log(), [r.first]);
    let (key, step) = names::next_step(Secrets::first(who.to_seed()).newest(), r.log(), &held);
    let mut change = nickname(who, "Bob");
    names::seal_change(&mut change, &key, false);
    r.write(who, change, Some(step));
}

#[test]
fn a_key_somebody_names_at_the_end_of_the_wait_has_an_hour_to_come() {
    let (mut r, bob) = lost_in_a_group();
    let at = r.e.may_name_anew_at().unwrap();
    r.e.set_time(at);
    assert!(r.e.may_name_anew_at() <= Some(at));
    names_a_key(&mut r, &bob);
    let _ = r.e.take();
    let named = r.log().names_steps.values().map(|s| s.at).max().unwrap();
    assert!(named * 1000 >= at);
    let hour = 60 * 60 * 1000;
    assert_eq!(r.e.may_name_anew_at(), Some(named * 1000 + hour));
    assert!(!r.e.name_anew(at));
}

/// Another entry came first: once it is one that names nothing, then again,
/// or one that names a key.
#[test]
fn a_naming_anew_refused_goes_once_more_and_then_its_member_is_told() {
    for named in [false, true] {
        let (mut r, bob) = lost_in_a_group();
        let at = r.e.may_name_anew_at().unwrap();
        let told = |r: &Read| {
            let failed = |e: &&Event| matches!(e, Event::Failed { .. });
            r.e.events().iter().filter(failed).count()
        };
        assert!(r.e.name_anew(at));
        let first = r.submitted().pop().expect("it goes out");
        let refuse = |r: &mut Read| {
            let stale = pb::Error {
                code: ErrorCode::StaleHead.into(),
                ..Default::default()
            };
            r.answer(|p| matches!(p, Pending::Submit(_)), Reply::Error(stale));
            r.e.set_fetching_entries(false);
        };
        refuse(&mut r);
        if named {
            names_a_key(&mut r, &bob);
        } else {
            r.write(&bob, nickname(&bob, "Bob"), None);
        }
        r.e.submit_next();
        r.e.pump();
        // Taking what goes out takes these too.
        assert_eq!(told(&r), usize::from(named));
        let again = r.submitted().pop();
        if named {
            assert!(again.is_none());
            continue;
        }
        let again = again.expect("it goes once more");
        assert_ne!(again, first);
        assert!(r.e.renews_names_key(&open_change(&again).unwrap()));
        refuse(&mut r);
        r.e.submit_next();
        r.e.pump();
        assert_eq!(told(&r), 1);
        assert!(r.submitted().is_empty());
    }
}

#[test]
fn a_key_that_comes_in_time_ends_the_wait_to_name_anew() {
    let (mut r, _) = lost_in_a_group();
    let at = r.e.may_name_anew_at().unwrap();
    r.e.offer_names_key(r.first);
    let _ = r.e.take();
    assert_eq!(r.e.may_name_anew_at(), None);
    assert!(!r.e.name_anew(at));
}

#[test]
fn the_wait_to_name_anew_outlasts_the_app_and_is_for_those_who_may_change_their_nickname() {
    let (mut r, _) = lost_in_a_group();
    let since = r.e.names_lacked_since();
    let again = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
    assert!(since.is_some());
    assert_eq!(again.names_lacked_since(), since);
    let c = r.e.community_mut().as_mut().unwrap();
    c.owner = SigningKey::generate().public();
    for role in c.roles.values_mut() {
        role.permissions = Permissions::NONE;
    }
    assert_eq!(r.e.may_name_anew_at(), None);
}

/// Another member names a key and tells nobody, or `told` this device, in an
/// entry that says it opens `links`, which it doesn't.
fn names_untruly(r: &mut Read, who: &SigningKey, n: u64, links: &[NamesKey], told: bool) {
    let (key, mut step) = names::next_step(
        Secrets::first(who.to_seed()).newest(),
        r.log(),
        &NamesKeys::default(),
    );
    step.older = links
        .iter()
        .map(|older| pb::OlderKey {
            key_id: r.log().names_key(&names::check(older)).unwrap().to_vec(),
            sealed: vec![7; 100],
        })
        .collect();
    r.write(who, nickname(who, &format!("Bob {n}")), Some(step));
    r.e.after_entry(vec![]);
    if told {
        r.e.offer_names_key(key);
    }
}

/// Lets `minutes` go by, doing `each` every nine: the minutes at which this
/// device's app named a key that joins all it held.
fn joined_within(r: &mut Read, minutes: u64, mut each: impl FnMut(&mut Read, u64)) -> Vec<u64> {
    let start = r.e.now_ms();
    let mut joined = Vec::new();
    for minute in 0..minutes {
        r.e.tick(start + minute * 60_000);
        if minute % 9 == 0 {
            each(r, minute);
        }
        r.e.pump();
        if r.submitted().pop().is_some() {
            r.answer(
                |p| matches!(p, Pending::Submit(_)),
                Reply::EntryAccepted(pb::EntryAccepted::default()),
            );
            if r.e.names_keys().roots().len() == 1 {
                joined.push(minute);
            }
        }
    }
    joined
}

#[test]
fn a_member_who_goes_on_naming_keys_puts_off_no_joining() {
    // Told or not, saying each time that theirs opens the others.
    for told in [true, false] {
        let (mut r, bob) = (Read::owned(), SigningKey::generate());
        r.admit(&bob);
        let other = part(&mut r, &bob, "Rob");
        let first = r.first;
        let joined = joined_within(&mut r, 60, |r, n| {
            names_untruly(r, &bob, n, &[first, other], told);
        });
        assert!(
            joined.first().is_some_and(|m| *m <= 22),
            "{told}: {joined:?}"
        );
    }
}

#[test]
fn members_who_go_on_naming_keys_put_naming_anew_off_by_an_hour_at_most() {
    let (mut r, bob) = lost_in_a_group();
    let carol = SigningKey::generate();
    r.admit(&carol);
    let _ = r.e.take();
    let (start, minute) = (r.e.now_ms(), 60 * 1000);
    let due = 3 * 24 * 60;
    let mut named = 0;
    for at in [2 * 24 * 60, due - 61, due - 50, due - 10, due + 5] {
        for who in [&bob, &carol] {
            r.e.set_time(start + at * minute);
            named += 1;
            names_untruly(&mut r, who, named, &[], false);
            let _ = r.e.take();
            assert!(!r.e.name_anew(r.e.now_ms()), "{at}");
        }
    }
    assert!(!r.e.name_anew(start + (due + 9) * minute));
    assert!(r.e.name_anew(start + (due + 11) * minute));
}

/// Whoever joins by a link reads what there is, though a member's newest key
/// opens nothing but their own name.
#[test]
fn a_link_carries_the_key_that_opens_the_most_names() {
    let (mut r, bob) = (Read::owned(), SigningKey::generate());
    r.admit(&bob);
    let real = r.step("plans");
    assert_eq!(r.e.names_key_for_links(), Some(real));
    let alone = part(&mut r, &bob, "Rob");
    assert_eq!(r.e.newest_names_key_held(), Some(alone));
    let carried = r.e.names_key_for_links().unwrap();
    let opened = NamesKeys::of(r.log(), [carried]);
    assert!(opened.holds(&real) && opened.holds(&r.first));
}

#[test]
fn whoever_asks_for_the_names_is_answered_though_the_newest_key_never_came() {
    let (mut r, bob) = (Read::joined(), SigningKey::generate());
    r.admit(&bob);
    let told = part(&mut r, &bob, "Rob");
    let first = r.first;
    names_untruly(&mut r, &bob, 1, &[first], false);
    let asks = |first, newest| CarriedNamesKeys {
        from: SigningKey::generate().public(),
        first,
        newest,
    };
    let (none, one) = (asks(None, None), asks(Some(first), None));
    let same = asks(Some(first), r.e.newest_names_key_held());
    assert_eq!(same.newest, Some(told));
    for held in [&none, &one, &same] {
        assert!(r.e.leaves_names_ask(held, true));
    }
    r.e.set_time(r.e.now_ms() + crate::names::lost::KEY_WAIT_MS);
    assert!(!r.e.leaves_names_ask(&none, true));
    assert!(!r.e.leaves_names_ask(&one, true));
    // Who holds the same gains nothing by it.
    assert!(r.e.leaves_names_ask(&same, true));
}

#[test]
fn a_key_is_told_on_though_a_newer_one_is_told_nobody() {
    let (mut r, bob) = (Read::joined(), SigningKey::generate());
    r.admit(&bob);
    let told = part(&mut r, &bob, "Rob");
    names_untruly(&mut r, &bob, 1, &[], false);
    let id = r.log().names_key(&names::check(&told)).unwrap();
    r.e.heard_names_key(r.channel, id);
    assert_eq!(r.e.names_key_to_tell(), Some(id));
}

#[test]
fn two_keys_named_while_this_device_was_away_say_nothing_of_who_named_them() {
    let wait = crate::names::lost::KEY_WAIT_MS;
    let ready = |r: &mut Read| {
        r.e.set_signed_in(true);
        r.e.names_keys_may_come();
        r.e.look_for_names_key();
    };
    let (mut r, bob) = (Read::owned(), SigningKey::generate());
    r.admit(&bob);
    let first = r.first;
    ready(&mut r);
    // While it is away, or before it heard anything of them.
    r.e.disconnected();
    names_untruly(&mut r, &bob, 1, &[first], false);
    r.e.set_time(r.e.now_ms() + 2 * wait);
    names_untruly(&mut r, &bob, 2, &[first], false);
    ready(&mut r);
    assert!(!r.e.newest_never_came());

    // Waited for here, the second one counts, but not for good.
    r.e.set_time(r.e.now_ms() + wait);
    assert!(r.e.newest_never_came());
    names_untruly(&mut r, &bob, 3, &[first], false);
    assert!(r.e.newest_never_came());
    r.e.set_time(r.e.now_ms() + 8 * 24 * 60 * 60 * 1000);
    names_untruly(&mut r, &bob, 4, &[first], false);
    assert!(!r.e.newest_never_came());
}

#[test]
fn long_chains_of_one_members_keys_push_out_none_that_opens_names() {
    // Each with the names there under keys of others, or only their own.
    for over_others in [false, true] {
        let (mut r, bob) = (Read::owned(), SigningKey::generate());
        r.admit(&bob);
        let real = r.step("plans");
        let mut given = vec![real];
        for chain in 0..names::MAX_OLDER + 1 {
            let mut held = match over_others {
                true => NamesKeys::of(r.log(), [r.first]),
                false => NamesKeys::default(),
            };
            for n in 0..3 {
                let (key, step) =
                    names::next_step(Secrets::first(bob.to_seed()).newest(), r.log(), &held);
                let mut name = nickname(&bob, &format!("Bob {chain} {n}"));
                if n == 2 {
                    names::seal_change(&mut name, &key, true);
                }
                r.write(&bob, name, Some(step));
                held = NamesKeys::of(r.log(), [key]);
            }
            given.extend(held.roots());
        }
        given.reverse();
        let held = NamesKeys::of(r.log(), given);
        assert_eq!(held.roots().len(), names::MAX_OLDER + 2);
        let owner = r.owner_key();
        let (key, step) =
            names::next_step(Secrets::first(owner.to_seed()).newest(), r.log(), &held);
        assert_eq!(step.older.len(), names::MAX_OLDER);
        let mut change = channel("news");
        names::seal_change(&mut change, &key, true);
        r.write(&owner, change, Some(step));
        assert!(NamesKeys::of(r.log(), [key]).holds(&real), "{over_others}");
    }
}

#[test]
fn a_member_without_names_under_their_key_has_a_place_beside_one_with_many_keys() {
    let (mut r, bob, carol) = (
        Read::owned(),
        SigningKey::generate(),
        SigningKey::generate(),
    );
    r.admit(&bob);
    r.admit(&carol);
    let theirs = part(&mut r, &carol, "Cy");
    for n in 0..2 * names::MAX_OLDER {
        part(&mut r, &bob, &format!("Bob {n}"));
    }
    let (key, step) = names::next_step(
        Secrets::first(r.owner_key().to_seed()).newest(),
        r.log(),
        r.e.names_keys(),
    );
    let owner = r.owner_key();
    let mut change = channel("news");
    names::seal_change(&mut change, &key, true);
    r.write(&owner, change, Some(step));
    let next = NamesKeys::of(r.log(), [key]);
    assert!(next.holds(&theirs) && next.holds(&r.first));
}

#[test]
fn many_keys_that_open_nothing_push_out_none_that_opens_names() {
    let (mut r, bob) = (Read::owned(), SigningKey::generate());
    r.admit(&bob);
    let real = r.step("plans");
    for n in 0..names::MAX_OLDER + 1 {
        part(&mut r, &bob, &format!("Bob {n}"));
    }
    let owner = r.owner_key();
    let (key, step) = names::next_step(
        Secrets::first(owner.to_seed()).newest(),
        r.log(),
        r.e.names_keys(),
    );
    let mut change = channel("news");
    names::seal_change(&mut change, &key, true);
    r.write(&owner, change, Some(step));
    assert!(NamesKeys::of(r.log(), [key]).holds(&real));
}
