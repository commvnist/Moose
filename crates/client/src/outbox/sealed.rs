//! Sealed sending on this device (decision record 0006): the wallet of
//! anonymous tokens, when it is filled, and which texts go sealed.
//!
//! While signed in to a community that knows `GetSendTokens`, the engine
//! fetches the same number of tokens as every other device, for every channel it
//! may send in and, of those that pay for deletions, for every channel it reads:
//! as it starts, at a random moment in the first minutes of each hour and after
//! an entry that narrows rights. Every ten minutes it asks for more of what is
//! nearly used up, and at once only for what is used up ([`super::wallet`]). A text then goes
//! as a request with no session, which the app posts to the server's
//! `/v1/sealed` ([`Engine::take_sealed`]) and whose answer it feeds back as
//! any frame ([`Engine::receive_sealed`]). Files are uploaded the same way, each
//! known to the server by a secret only this device holds, and a text that
//! mentions people shows one more token, for waking them. Texts go on the
//! connection, signed in, where the log has slow mode, as the channel says all
//! the time. A pin list, which a person's app sends sealed or not at all, and a
//! report are told of where they can't go. Anything else that can't go sealed
//! waits for the person to say that it goes with their name
//! ([`Engine::held_for_signed`]), or for tokens.

use moose_core::community::{ChannelKind, Community, Id};
use moose_core::tokens::{self, Class};
use moose_core::wait;
use moose_e2ee::encryption::{MAX_CIPHERTEXT_BYTES, SENDER_BYTES, padded_len};
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

#[cfg(doc)]
use crate::Message;
use crate::messages::mentions;
use crate::{Event, Outgoing, Pending, Queued};

use super::wallet::{CarriesNone, Held};
use super::{Around, Outbox};
use crate::out::Out;

/// Waits between tries of a sealed request the app couldn't post (ms).
const POST_RETRY_MS: u64 = 2000;
const POST_RETRY_MAX_MS: u64 = 60_000;

/// What a sealed deletion is paid with next: CONTROL tokens, which every
/// reader gets; SEND tokens, as a text, where the server takes it for one
/// (it takes nothing back); or nothing, signed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pay {
    Control,
    Send,
    Signed,
}

impl Pay {
    /// What a deletion the server may be told `signing` about starts with.
    pub(crate) fn first(signing: Signing) -> Self {
        match signing {
            Signing::Known => Pay::Signed,
            Signing::Never => Pay::Control,
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Pay::Control => Pay::Send,
            Pay::Send | Pay::Signed => Pay::Signed,
        }
    }
}

/// Whether deleting messages may tell the server that this member sent
/// them, which a signed-in deletion does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Signing {
    /// Not before the person says so ([`Engine::held_for_signed`]).
    #[default]
    Never,
    /// The server knows already ([`Message::server_knows`]).
    Known,
}

impl Signing {
    pub(crate) fn saved(self) -> u32 {
        match self {
            Signing::Never => 0,
            Signing::Known => 2,
        }
    }

    pub(crate) fn restored(saved: u32) -> Self {
        match saved {
            2 => Signing::Known,
            _ => Signing::Never,
        }
    }
}

/// A file waiting to be announced to the server ([`Engine::create_upload`]).
#[derive(Clone, Debug)]
pub(crate) struct Upload {
    pub(crate) handle: u64,
    pub(crate) channel: Id,
    pub(crate) size: u64,
    pub(crate) read_hash: Vec<u8>,
    /// The release set it is a file of ([`super::publishing`]), as the app names
    /// it, empty for none, and whether it is
    /// the one that lists the set's files.
    pub(crate) set: Vec<u8>,
    pub(crate) list: bool,
    /// Bytes its tokens paid for, of a set's.
    pub(crate) paid: u64,
    /// How often the server refused its tokens.
    pub(crate) refusals: u8,
    /// What the person said, where it can only go with their name.
    pub(crate) word: Word,
}

/// Where something stands that can only go with the person's name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Word {
    #[default]
    NotAsked,
    Asked,
    /// It is to wait.
    Waits,
    Agreed,
}

/// The question whether what waits in a channel goes with the person's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    /// To be answered.
    Asks,
    /// Answered: it waits until it can go without.
    Waits,
}

/// Times the tokens of a text or file may be refused before the person is asked.
const REFUSALS: u8 = 2;

/// Tokens that something waits for: of which channel and class, and how many.
pub(crate) type Lacks = (Id, Class, usize);

/// A text, as far as how it goes out depends on it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Paying {
    /// It carries files, each uploaded sealed.
    pub(crate) files: bool,
    /// It carries one uploaded signed in, with no word of the person's.
    pub(crate) named_file: bool,
    /// It carries one uploaded signed in.
    pub(crate) signed_file: bool,
    /// The tokens it takes.
    pub(crate) count: usize,
    /// The person agreed that it goes with their name.
    pub(crate) agreed: bool,
}
/// How a text goes out.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TextPlan {
    /// Paid for with tokens of this class.
    Sealed(Class),
    Signed,
    /// For the tokens being fetched.
    Wait,
    /// The person had all the tokens that one gets, until then (ms).
    Later(u64),
    /// Only with the person's name: they are asked first. What would have it
    /// go without, where that is tokens.
    Ask(Option<Lacks>),
}

/// What [`Engine::pins_plan`] found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PinsPlan {
    Sealed,
    /// As a bot's, which has nobody to hide.
    Signed,
    /// For the tokens being fetched, or for entries still to be read.
    Wait,
    /// The server gives no tokens for it, and it would tell who pins.
    Never,
}

/// What a report shows beside its token.
pub(crate) enum ReportPass {
    With(Box<pb::TokenPayment>),
    /// Once this device has what it takes.
    Later,
    /// It can't be sent, and why.
    Never(&'static str),
}

/// What [`Engine::deletion_plan`] found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DeletionPlan {
    Sealed(Class),
    Signed,
    /// For the tokens being fetched.
    Wait,
    /// As [`TextPlan::Ask`].
    Ask(Option<Lacks>),
}

/// What a server with no sealed path leaves to do.
#[must_use]
pub(crate) enum NotServed {
    Nothing,
    Pump,
    /// The slot's send is refused: it goes again, and then the pump.
    SendAgain(Id),
}

impl Outbox {
    /// Sends texts sealed where the server allows it (decision record
    /// 0006), or stops; texts already queued follow the setting when sent.
    pub(crate) fn set_sealed_sending(&mut self, on: bool) {
        self.sealing.on = on;
        if !on {
            self.sealing.fetch_at = None;
        }
    }

    /// Sealed requests for the app to post, each its request id and an
    /// encoded `ClientFrame`: POST each to `https://{server}/v1/sealed`
    /// and pass the answer's body to [`Engine::receive_sealed`], or call
    /// [`Engine::sealed_unposted`] when it couldn't be posted.
    pub(crate) fn take_sealed(&mut self) -> Vec<(u64, Vec<u8>)> {
        self.sealing.out.drain(..).collect()
    }

    /// The sealed `request` couldn't be posted (no answer, or one that isn't
    /// a frame): it is tried again later, with the same tokens and send id,
    /// so the server stores it once.
    pub(crate) fn sealed_unposted(&mut self, out: &mut Out, pending: Pending, request: Request) {
        let key = match &request {
            Request::SendMessage(m) => m.send_id.clone(),
            Request::CreateUpload(c) => c.read_hash.clone(),
            Request::RemoveUpload(r) => r.blob.clone(),
            Request::WakeTags(w) => w.tags.concat(),
            Request::SubmitReport(r) => r.body.clone(),
            Request::OpenSet(o) => o.set.clone(),
            // Whatever is read, as it says the same of the way there.
            _ => Vec::new(),
        };
        let tries = self.sealing.tries.entry(key).or_insert(0);
        *tries += 1;
        let wait = (POST_RETRY_MS << (*tries).min(5)).min(POST_RETRY_MAX_MS);
        let at = out.clock.now_ms + wait;
        out.ask_at(at, pending, request);
    }

    /// The server has no sealed path (`/v1/sealed` answered not found: an
    /// older server, or one rolled back to it), so the request `taken` back
    /// stored nothing: the person is asked about it and every later text on this
    /// connection.
    pub(crate) fn sealed_not_served(&mut self, taken: Option<Pending>) -> NotServed {
        self.sealing.refused = true;
        self.sealing.clear_wallet();
        let Some(pending) = taken else {
            return NotServed::Nothing;
        };
        match pending {
            Pending::Send { slot, .. } => return NotServed::SendAgain(slot),
            Pending::Upload {
                sealed: Some(upload),
                ..
            } => self.sealing.uploads.push_front(*upload),
            _ => {}
        }
        NotServed::Pump
    }

    /// Whether what this person sends in `channel` shows the server who they are
    /// anyway, so that nobody is asked: in a conversation, in slow mode, and
    /// where the app sends nothing sealed, as a bot's.
    fn names_sender(&self, around: &Around<'_>, channel: Id) -> bool {
        let open = around
            .community()
            .filter(|c| !c.is_conversation())
            .and_then(|c| c.channels.get(&channel))
            .is_some_and(|ch| ch.kind == ChannelKind::Text && ch.slowmode_seconds == 0);
        !self.sealing.on || !open
    }

    /// Whether `text`, queued in `channel`, can only go with the person's name
    /// now, as far as is known, and they didn't say that it may. Not one
    /// that went so before.
    pub(crate) fn asks_before_signing(
        &self,
        around: &Around<'_>,
        channel: Id,
        text: &Queued,
    ) -> bool {
        if text.signed || text.agreed {
            return false;
        }
        let lacks = text.lacks.is_some_and(|l| self.still_lacks(around, l));
        if !text.deletes.is_empty() {
            return text.signing == Signing::Never && (lacks || text.pay == Pay::Signed);
        }
        !self.names_sender(around, channel)
            && (lacks || self.signed_files(text).1 || !self.seals_in(around, channel))
    }

    /// Whether a file of `text` was uploaded signed in, and whether one was
    /// without the person's word.
    pub(crate) fn signed_files(&self, text: &Queued) -> (bool, bool) {
        let files = text.files().iter().enumerate();
        let signed: Vec<_> = files
            .filter(|(at, _)| text.secrets.get(*at).is_none_or(Vec::is_empty))
            .map(|(_, file)| &file.blob)
            .collect();
        let agreed = |blob: &&Vec<u8>| self.sealing.by_name.contains(*blob);
        (!signed.is_empty(), !signed.iter().all(agreed))
    }

    /// What waited for tokens asks for them again when its turn comes.
    pub(super) fn try_anew(&mut self) {
        for item in self.queues.values_mut().flatten() {
            if let Outgoing::Text(text) = item {
                text.lacks = None;
                text.pay = Pay::first(text.signing);
            }
        }
    }

    /// Deletions whose every token the server refused may be tried once more:
    /// whether there are any.
    pub(super) fn refused_deletions(&mut self) -> bool {
        let mut any = false;
        for item in self.queues.values_mut().flatten() {
            if let Outgoing::Text(text) = item
                && !text.deletes.is_empty()
                && text.pay == Pay::Signed
                && text.signing == Signing::Never
                && !text.agreed
                && !text.signed
            {
                text.pay = Pay::first(text.signing);
                any = true;
            }
        }
        any
    }

    /// What waits for tokens that the server didn't give.
    pub(super) fn lacked(&self) -> Vec<Lacks> {
        let texts = self.all().filter_map(|(_, o)| match o {
            Outgoing::Text(text) => text.lacks,
            _ => None,
        });
        let files = self.sealing.uploads.iter();
        let files = files
            .filter(|u| matches!(u.word, Word::Asked | Word::Waits))
            .map(|u| (0, Class::Upload, tokens::tokens_for_upload(u.size)));
        texts.chain(files).collect()
    }

    /// What is asked about the files that wait in `channel`, if any do.
    pub(crate) fn asks_for_files(&self, channel: Id) -> Option<Question> {
        let words = self.sealing.uploads.iter().filter(|u| u.channel == channel);
        words.fold(None, |asks, upload| match upload.word {
            Word::Asked => Some(Question::Asks),
            Word::Waits => asks.or(Some(Question::Waits)),
            Word::NotAsked | Word::Agreed => asks,
        })
    }

    /// The person's answer for the files that wait in `channel`.
    pub(crate) fn files_told(&mut self, channel: Id, word: Word) {
        for upload in &mut self.sealing.uploads {
            if upload.channel == channel && matches!(upload.word, Word::Asked | Word::Waits) {
                upload.word = word;
            }
        }
    }

    /// The person answered for what waited in `channel`, or it went: whether
    /// the server still takes texts only signed in shows with the next.
    pub(crate) fn answered_who(&mut self, channel: Id) {
        self.sealing.asked_who.remove(&channel);
    }

    /// Whether texts in `channel` may go sealed now, tokens aside.
    pub(crate) fn seals_in(&self, around: &Around<'_>, channel: Id) -> bool {
        self.seals_files(around, channel) && !self.sealing.asked_who.contains(&channel)
    }

    /// Whether files for `channel` may be uploaded sealed now, tokens aside:
    /// also where a text waits for the person, as they go with it either way.
    fn seals_files(&self, around: &Around<'_>, channel: Id) -> bool {
        !self.sealing.refused && !self.names_sender(around, channel)
    }

    /// Whether a deletion in `channel` may go sealed now, tokens aside:
    /// wherever a text may, and in slow mode.
    pub(crate) fn seals_deletions(&self, around: &Around<'_>, channel: Id) -> bool {
        let s = &self.sealing;
        s.on && !s.refused
            && around
                .community()
                .filter(|c| !c.is_conversation())
                .and_then(|c| c.channels.get(&channel))
                .is_some_and(|ch| ch.kind == ChannelKind::Text)
    }

    /// How a deletion goes out of `channel` now, passing over what was refused
    /// or can't be paid for. `named`: it may tell who sent the messages.
    pub(crate) fn deletion_plan(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        pay: &mut Pay,
        named: bool,
    ) -> DeletionPlan {
        // In a conversation every message is sent signed in, and so is what
        // deletes one.
        if around.community().is_none_or(Community::is_conversation) {
            return DeletionPlan::Signed;
        }
        // What it goes back to once there are tokens.
        let mut lacked: Option<(Pay, Lacks)> = None;
        loop {
            let class = match *pay {
                Pay::Control if self.seals_deletions(around, channel) => Class::Control,
                Pay::Send if self.seals_in(around, channel) && around.seen.may_send(channel) => {
                    Class::Send
                }
                Pay::Control | Pay::Send => {
                    *pay = pay.next();
                    continue;
                }
                Pay::Signed if named => return DeletionPlan::Signed,
                Pay::Signed => {
                    if let Some((first, _)) = lacked {
                        *pay = first;
                    }
                    return DeletionPlan::Ask(lacked.map(|(_, lacks)| lacks));
                }
            };
            match self.held_plan(around, out, channel, class, 1) {
                Held::Yes => return DeletionPlan::Sealed(class),
                Held::Coming => return DeletionPlan::Wait,
                Held::Lacking | Held::Later(_) => {
                    lacked.get_or_insert((*pay, (channel, class, 1)));
                    *pay = pay.next();
                }
            }
        }
    }

    /// How a pin list that takes `count` tokens goes out of `channel` now.
    pub(crate) fn pins_plan(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        count: usize,
    ) -> PinsPlan {
        let Some(c) = around.community() else {
            return PinsPlan::Wait;
        };
        if !self.sealing.on || c.is_bot(&around.seen.me) {
            return PinsPlan::Signed;
        }
        if !self.seals_deletions(around, channel) {
            return PinsPlan::Never;
        }
        match self.held_plan(around, out, channel, Class::Pin, count) {
            Held::Yes => PinsPlan::Sealed,
            Held::Coming => PinsPlan::Wait,
            Held::Lacking if c.rights < self.sealing.rights => PinsPlan::Wait,
            Held::Lacking | Held::Later(_) => PinsPlan::Never,
        }
    }

    /// The pass that a report of a message in `channel` shows, where a token
    /// for it is held too.
    pub(crate) fn report_pass(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
    ) -> ReportPass {
        if around.session.space() != 0 {
            return ReportPass::Never("Only messages in a server's channels can be reported.");
        }
        match self.holds_report_token(around) {
            Some(true) => {}
            None => return ReportPass::Later,
            Some(false) => {
                return ReportPass::Never(
                    "The server takes no more reports from you for now, so this wasn't sent. Try again in an hour.",
                );
            }
        }
        match self.reads_with(around, out, channel) {
            super::passes::Reads::With(pass) => ReportPass::With(pass),
            super::passes::Reads::Later => ReportPass::Later,
            super::passes::Reads::Never => {
                ReportPass::Never("You can't read this channel any more, so this wasn't sent.")
            }
        }
    }

    /// The server took the token or the pass of a report no longer.
    pub(crate) fn report_stale(&mut self) {
        self.sealing.clear_wallet();
        self.passes.forget();
    }

    /// How long `content` is once it is sealed, or a little longer, never less:
    /// a text that takes more tokens than it asked for is sealed again.
    pub(crate) fn sealed_bytes(&self, around: &Around<'_>, content: &pb::Content) -> usize {
        // Keys, times, the signature and what frames them all, at most.
        const REST: usize = 360;
        let head = around.seen.replay.log.last().map_or(0, |e| e.encoded_len());
        let whole = content.encoded_len() + head + SENDER_BYTES + REST;
        padded_len(whole).unwrap_or(MAX_CIPHERTEXT_BYTES) + 64
    }

    /// How `text` goes out in `channel`, before it is sealed.
    pub(crate) fn text_plan(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        text: &Paying,
    ) -> TextPlan {
        if self.names_sender(around, channel) {
            return TextPlan::Signed;
        }
        let only_named = |lacks| {
            if text.agreed {
                TextPlan::Signed
            } else {
                TextPlan::Ask(lacks)
            }
        };
        if text.signed_file && !text.named_file {
            // The server knows who uploaded it, as the person said it may.
            return TextPlan::Signed;
        }
        if text.signed_file || !self.seals_in(around, channel) {
            return only_named(None);
        }
        let class = if text.files {
            Class::SendFiles
        } else {
            Class::Send
        };
        let of = (channel, class, text.count);
        match self.held_plan(around, out, of.0, of.1, of.2) {
            Held::Yes => TextPlan::Sealed(class),
            Held::Coming => TextPlan::Wait,
            Held::Later(until) => TextPlan::Later(until),
            Held::Lacking => only_named(Some(of)),
        }
    }

    /// As [`crate::Engine::pay_to_wake`].
    pub(crate) fn pay_to_wake(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        class: Class,
    ) -> Option<Option<pb::TokenPayment>> {
        match self.held_plan(around, out, channel, class, 1) {
            Held::Yes => Some(self.pay(channel, class, 1)),
            Held::Coming => None,
            Held::Lacking | Held::Later(_) => Some(None),
        }
    }

    /// The server took none of the tokens it was shown.
    pub(crate) fn tokens_stale(&mut self) {
        self.sealing.clear_wallet();
    }

    /// Whether this member may mention everyone in `channel`.
    pub(super) fn may_name_all(&self, around: &Around<'_>, channel: Id) -> bool {
        around.community().is_some_and(|c| {
            mentions::may_mention_everyone(c, &around.seen.me, channel, around.clock.now)
        })
    }

    /// Announces the files waiting, each sealed where the wallet pays for it.
    /// One that can only go with the person's name waits for their word, and the
    /// rest pass it.
    pub(crate) fn start_uploads(&mut self, around: &Around<'_>, out: &mut Out) {
        let mut at = 0;
        while let Some(upload) = self.sealing.uploads.get(at) {
            let (channel, agreed) = (upload.channel, upload.word == Word::Agreed);
            let count = tokens::tokens_for_upload(upload.size);
            let tries = upload.refusals < REFUSALS && self.seals_files(around, channel);
            let plan = if self.names_sender(around, channel) {
                None
            } else if tries {
                Some(self.held_plan(around, out, 0, Class::Upload, count))
            } else {
                Some(Held::Lacking)
            };
            match plan {
                Some(Held::Coming) => return,
                Some(Held::Later(until)) => {
                    let upload = self.sealing.uploads.remove(at).expect("seen above");
                    let wait = until.saturating_sub(around.clock.now_ms).div_ceil(1000);
                    out.tell(Event::UploadRefused {
                        handle: upload.handle,
                        message: format!("You've uploaded a lot. Try again {}.", wait::after(wait)),
                    });
                    continue;
                }
                Some(Held::Lacking) if !agreed => {
                    let word = &mut self.sealing.uploads[at].word;
                    if *word == Word::NotAsked {
                        *word = Word::Asked;
                        out.tell(Event::CommunityChanged);
                    }
                    at += 1;
                    continue;
                }
                Some(Held::Yes | Held::Lacking) | None => {}
            }
            let upload = self.sealing.uploads.remove(at).expect("seen above");
            let asked = matches!(upload.word, Word::Asked | Word::Waits);
            let payment = (plan == Some(Held::Yes))
                .then(|| self.pay(0, Class::Upload, count))
                .flatten();
            if asked {
                // The question may be gone with it.
                out.tell(Event::CommunityChanged);
            }
            let request = pb::CreateUpload {
                channel,
                size: upload.size,
                read_hash: upload.read_hash.clone(),
                payment,
                ..Default::default()
            };
            let pending = Pending::Upload {
                handle: upload.handle,
                agreed,
                sealed: request.payment.is_some().then(|| Box::new(upload)),
            };
            out.ask(pending, Request::CreateUpload(request));
        }
    }

    /// The server refused `upload`'s tokens or, with another `code`, the file
    /// itself: whether it is announced again.
    pub(crate) fn sealed_upload_refused(&mut self, mut upload: Upload, code: ErrorCode) -> bool {
        if !upload.set.is_empty() {
            return self.set_upload_refused(upload, code);
        }
        match code {
            ErrorCode::StaleToken => self.sealing.clear_wallet(),
            ErrorCode::NotPermitted | ErrorCode::Malformed => {}
            _ => return false,
        }
        upload.refusals += 1;
        self.sealing.uploads.push_front(upload);
        true
    }

    /// Queues a file of `size` sealed bytes to announce, and answers its
    /// handle.
    pub(crate) fn new_upload(
        &mut self,
        channel: Id,
        size: u64,
        read_hash: Vec<u8>,
        set: Option<Vec<u8>>,
        list: bool,
    ) -> u64 {
        let handle = self.new_handle();
        self.upload(Upload {
            handle,
            channel,
            size,
            read_hash,
            set: set.unwrap_or_default(),
            list,
            paid: 0,
            refusals: 0,
            word: Word::default(),
        });
        handle
    }

    /// A handle to tell an answer by: no two that wait have one.
    pub(crate) fn new_handle(&mut self) -> u64 {
        self.uploads += 1;
        self.uploads
    }

    pub(crate) fn upload(&mut self, upload: Upload) {
        if upload.set.is_empty() {
            self.sealing.uploads.push_back(upload);
        } else {
            self.set_upload(upload);
        }
    }

    /// The files that wait for tokens, which are forgotten.
    pub(crate) fn uploads_dropped(&mut self) -> Vec<u64> {
        let waiting = self.sealing.uploads.drain(..);
        let mut waiting: Vec<u64> = waiting.map(|u| u.handle).collect();
        waiting.extend(self.set_uploads_dropped());
        waiting
    }

    /// The server took a file; `secret` is empty for one uploaded signed in,
    /// and `agreed` says whether that was the person's word.
    pub(crate) fn uploaded(&mut self, blob: &[u8], secret: Vec<u8>, agreed: bool) {
        if !secret.is_empty() {
            self.sealing.secrets.insert(blob.to_vec(), secret);
        } else if agreed {
            self.sealing.by_name.insert(blob.to_vec());
        }
    }

    /// The attach secret of each of `files`, empty for one uploaded signed in.
    pub(crate) fn secrets_of(&self, files: &[pb::Attachment]) -> Vec<Vec<u8>> {
        let secret = |f: &pb::Attachment| self.sealing.secrets.get(&f.blob).cloned();
        files
            .iter()
            .map(|f| secret(f).unwrap_or_default())
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn sealing_secret(&mut self, blob: &[u8], secret: Vec<u8>) {
        self.sealing.secrets.insert(blob.to_vec(), secret);
    }

    /// Knows the attach secrets of `files` again, for a message of an earlier
    /// run that is to be sent anew.
    pub(crate) fn keep_secrets(&mut self, files: &[pb::Attachment], secrets: &[Vec<u8>]) {
        for (file, secret) in files.iter().zip(secrets).filter(|(_, s)| !s.is_empty()) {
            let known = &mut self.sealing.secrets;
            known.insert(file.blob.clone(), secret.clone());
        }
    }

    /// A file went with a message, or was given up: its secret, if it was
    /// uploaded sealed, which is forgotten.
    pub(crate) fn secret_done(&mut self, blob: &[u8]) -> Option<Vec<u8>> {
        self.sealing.by_name.remove(blob);
        self.sealing.secrets.remove(blob)
    }

    /// A sealed text paid for with tokens of `paid` was refused with `code`:
    /// whether it stays queued, to go again or to wait for the person.
    pub(crate) fn sealed_refused(
        &mut self,
        channel: Id,
        paid: &[(Id, Class)],
        code: ErrorCode,
    ) -> bool {
        match code {
            ErrorCode::StaleToken => {
                self.sealing.clear_wallet();
                true
            }
            ErrorCode::SendSignedIn => {
                self.sealing.asked_who.insert(channel);
                true
            }
            // Tokens that don't pay (spent, or not for this): others are
            // tried once.
            ErrorCode::NotPermitted | ErrorCode::Malformed => {
                let text = self.front_text_mut(channel);
                let refusals = text.map_or(REFUSALS, |text| {
                    text.refusals = text.refusals.saturating_add(1);
                    text.refusals
                });
                for of in paid {
                    self.sealing.wallet.remove(of);
                    self.sealing.filled.remove(of);
                    if refusals >= REFUSALS {
                        self.sealing.unpaid.insert(*of);
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// The sealed deletion at the head of `channel`'s queue was refused
    /// with `code`: whether it goes again, paid for in the next way.
    pub(crate) fn sealed_deletion_refused(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        code: ErrorCode,
    ) -> bool {
        if code == ErrorCode::StaleToken {
            self.sealing.clear_wallet();
            return true;
        }
        let may_send = around.seen.may_send(channel);
        let front = self.queues.get_mut(&channel).and_then(|q| q.front_mut());
        let Some(Outgoing::Text(text)) = front else {
            return false;
        };
        let pay = &mut text.pay;
        match code {
            // The server says it knows who sent it.
            ErrorCode::SendSignedIn => {
                *pay = Pay::Signed;
                true
            }
            // It took nothing back, so it is a text, for those who may send
            // one.
            ErrorCode::AlreadyDone if may_send => {
                *pay = pay.next();
                true
            }
            ErrorCode::NotPermitted | ErrorCode::Malformed => {
                *pay = pay.next();
                true
            }
            _ => false,
        }
    }

    /// Whether `request` is posted without a session.
    pub(crate) fn is_sealed(request: &Request) -> bool {
        match request {
            Request::SendMessage(m) => m.payment.is_some(),
            Request::CreateUpload(c) => c.payment.is_some() || !c.set.is_empty(),
            Request::RemoveUpload(r) => !r.attach_secret.is_empty(),
            Request::GetHistory(h) => h.pass.is_some(),
            Request::GetKeyLinks(l) => l.pass.is_some(),
            Request::WakeTags(w) => w.payment.is_some(),
            Request::SubmitReport(_) | Request::GetProfiles(_) => true,
            Request::OpenSet(_) | Request::GetSets(_) | Request::DropSet(_) => true,
            _ => false,
        }
    }

    /// Hands the app `request` to post, which this device knows by `id`. The
    /// server is told no number: a count would tell which requests come from
    /// one device.
    pub(crate) fn post(&mut self, space: u64, id: u64, request: Request) {
        let frame = pb::ClientFrame {
            request_id: 0,
            space,
            request: Some(request),
        };
        self.sealing.out.push_back((id, frame.encode_to_vec()));
    }

    /// Something was read, so what couldn't be posted before says nothing now.
    pub(crate) fn read_answered(&mut self) {
        self.sealing.tries.remove(&[][..]);
    }

    /// Clears what a connection held: fetches and posts in flight, and a
    /// server's refusal of sealed sending, asked again on the next one
    /// (the server may have been upgraded meanwhile).
    pub(crate) fn sealing_disconnected(&mut self) {
        self.sealing.refused = false;
        self.sealing.withheld = false;
        self.sealing.fetching = None;
        self.sealing.fixed = false;
        self.sealing.stalled = None;
        self.sealing.passed = 0;
        self.sealing.left.clear();
        self.sealing.out.clear();
        self.try_anew();
        self.passes.disconnected();
        self.sealing.asked_who.clear();
    }

    /// The server went back to an older state, and its tokens of before ended.
    /// Members may name the token key of before for a while.
    pub(crate) fn sealing_moved(&mut self) -> CarriesNone {
        let before = std::mem::take(&mut self.sealing);
        self.sealing.on = before.on;
        self.sealing.told = before.told;
        self.sealing.told.extend(before.key);
        self.sealing.uploads = before.uploads;
        self.sealing.by_name = before.by_name;
        // Everybody asks anew, but not in the same moment.
        self.sealing.hourly = before.hourly.map(|_| 0);
        self.publishing.forget_places();
        self.passes.moved();
        CarriesNone
    }

    /// Signed in on a new connection: posts that failed before say nothing
    /// of the server now, so a text's next failure waits as its first did.
    pub(crate) fn sealing_reached(&mut self) {
        self.sealing.tries.clear();
    }

    /// A sealed message was accepted: its retries are forgotten.
    pub(crate) fn sealed_accepted(&mut self, send_id: &[u8]) {
        self.sealing.tries.remove(send_id);
    }
}

use moose_proto::Message as _;

#[cfg(test)]
mod tests;
