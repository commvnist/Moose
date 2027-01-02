//! What goes to the server next: the group brought in step, and the oldest
//! item queued for it sealed and sent.

use crate::outbox::Outbox;
use crate::*;

impl Engine {
    /// Sends what is queued in `channel`. Where its group was in step, this
    /// goes by what the device knows and asks the server nothing first:
    /// commits reach it as they are ordered, and the server refuses a text
    /// sealed for a group that moved, which is then sealed again after a
    /// sync. The group still follows the log before anything is sealed.
    pub(super) fn send_waiting(&mut self, channel: Id) {
        let Some(slot) = self.slot_of(channel) else {
            return;
        };
        let in_step = self.signed_in()
            && self.member()
            && self.messages.ready(channel)
            && self.groups.stands_ready(slot);
        if !in_step {
            return self.sync_slot(slot);
        }
        self.groups.take_step(slot);
        if let Err(e) = self.follow_log(slot) {
            self.groups.step_over(slot);
            self.fail(
                Some(channel),
                format!("That message couldn't be sent ({e})."),
            );
        }
    }

    /// Queues what is to be told of keys in a channel the slot's group carries,
    /// if it can go now, before what waits there.
    fn queue_telling(&mut self, slot: Id) -> Option<Id> {
        if self.history.hiding() || self.sending_held() {
            return None;
        }
        self.slot_channels(slot).into_iter().find(|&channel| {
            let group = self.groups.group_of(slot);
            if group.is_none_or(|g| g.channel_epoch(channel).is_none())
                || self.outbox.with_server(&self.out, channel)
                || self.awaiting_trust(channel)
            {
                return false;
            }
            let Some(content) = self.tells_next(channel) else {
                return false;
            };
            self.outbox.push_front(channel, Outgoing::Control(content));
            true
        })
    }

    /// Seals and sends the oldest item queued in a channel the slot's
    /// group carries (the first such channel by id), if the group is
    /// ready.
    pub(crate) fn send_next(&mut self, slot: Id) -> Result<(), ClientError> {
        if self.is_reading() || self.log_differs() {
            // A replica takes no message: a send would go unanswered, and
            // the slot would follow nothing while it waits. Texts stay
            // queued for the hub. Nor does anything go to a server whose
            // record is another, until the person says that it counts: it may
            // know somebody as a member who was removed.
            self.idle(slot);
            return Ok(());
        }
        if self.out.requests.is_removing() {
            // Whoever is on their way out is still in the group.
            let look = self.out.clock.now_ms + catch_up::RETRY_MS;
            self.groups.look_again(slot, look);
            self.idle(slot);
            return Ok(());
        }
        for channel in self.slot_channels(slot) {
            self.pass_waiting(channel);
            let tells = self
                .outbox
                .front(channel)
                .is_some_and(told_keys::is_telling);
            // One that didn't go is made anew.
            if tells
                && !self.outbox.with_server(&self.out, channel)
                && let Some(content) = self.outbox.take_telling(channel)
            {
                self.unsaid(channel, &content, true);
            }
        }
        let now_ms = self.out.clock.now_ms;
        for channel in self.slot_channels(slot) {
            if let Some(until) = self.outbox.held_until(channel, now_ms) {
                self.groups.look_by(slot, until);
            }
        }
        let group = self.groups.group_of(slot);
        let queued = self.slot_channels(slot).into_iter().find(|c| {
            group.is_some_and(|g| g.channel_epoch(*c).is_some())
                && self.outbox.front(*c).is_some_and(|next| {
                    !self.waits(*c, next) && !self.outbox.over_limit(*c, next, now_ms)
                })
        });
        if self.groups.wants_sync(slot) {
            self.idle(slot);
            return Ok(());
        }
        // What the person wrote goes first.
        let Some(channel) = queued.or_else(|| self.queue_telling(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let asking = self.messages.asking_deletions(channel);
        if asking
            && matches!(
                self.outbox.front(channel),
                Some(Outgoing::Text(t)) if t.edits().is_some()
            )
        {
            // Its message may have been deleted on another device.
            self.idle(slot);
            return Ok(());
        }
        if self.outbox.with_server(&self.out, channel) {
            // One at a time: the next goes once that is answered, wherever
            // the channel was when it left.
            let look = self.out.clock.now_ms + catch_up::RETRY_MS;
            self.groups.look_again(slot, look);
            self.idle(slot);
            return Ok(());
        }
        let taken_back = self.outbox.front_says_nothing(channel);
        let refused = match self.outbox.front(channel) {
            Some(Outgoing::Text(text))
                if taken_back && (!text.tried || text.content.kind.is_none()) =>
            {
                // The server refused the only try, or no deletion here
                // waits to name it.
                Some(String::new())
            }
            Some(Outgoing::Text(text))
                if !taken_back
                    && text
                        .lasting
                        .is_over(self.session.server_clock().at(self.out.clock.now)) =>
            {
                Some(DISAPPEARED.into())
            }
            Some(Outgoing::Text(text))
                if !taken_back && text.stays(self.out.clock.now).is_none() =>
            {
                Some(taken_over::TIME_LEFT.into())
            }
            Some(Outgoing::Text(text)) if !taken_back && self.deleted_unanswered(channel, text) => {
                Some(taken_over::MAY_BE_DELETED.into())
            }
            Some(Outgoing::Text(text)) if text.deletes.is_empty() && !taken_back => {
                // A forum post's title is judged on its own, so no term
                // matches across it and the body.
                self.automod_refusal(channel, text.title())
                    .or_else(|| self.automod_refusal(channel, &text.judged()))
            }
            _ => None,
        };
        if let Some(why) = refused {
            if let Some(Outgoing::Text(text)) = self.outbox.pop(channel) {
                self.give_up_text(channel, &text, why);
            }
            return self.send_next(slot);
        }
        let library = self.is_library(channel);
        // Said of each try by what it says, so a text queued again is marked
        // as it was. A headline takes more tokens.
        let headline = match self.outbox.front(channel) {
            Some(Outgoing::Text(t)) if !taken_back => {
                let thread = t.thread().map(|t| t.id).filter(|&id| id != 0);
                rich::is_headline(&t.content, thread, library)
            }
            _ => false,
        };
        // A text goes sealed where the wallet pays for it; one waiting for
        // tokens goes once they come. One with a file that was uploaded signed
        // in goes signed in, as the server knows who uploaded it.
        let plain = match self.outbox.front(channel) {
            Some(Outgoing::Text(t)) if !t.signed => {
                let files = t.files().len();
                let sealed = t.secrets.iter().filter(|s| !s.is_empty()).count();
                let bytes = self.sealed_bytes(&t.content);
                let count = moose_core::tokens::tokens_for_message(bytes, headline);
                (sealed == files).then(|| (files > 0, mentions::wake_hints(t.body()), count))
            }
            _ => None,
        };
        let mut mention = None;
        let deletion = match self.outbox.front(channel) {
            // One that went signed in stays so, as a text does.
            Some(Outgoing::Text(t)) if !t.deletes.is_empty() && t.signed => {
                Some((Pay::Signed, Signing::IfNeeded))
            }
            Some(Outgoing::Text(t)) if !t.deletes.is_empty() => Some((t.pay, t.signing)),
            _ => None,
        };
        let seal = if self.history.hiding() {
            None
        } else if let Some((mut pay, signing)) = deletion {
            let plan = self.deletion_plan(channel, &mut pay, signing);
            if let Some(t) = self.outbox.front_text_mut(channel) {
                t.pay = pay;
            }
            match plan {
                DeletionPlan::Sealed(class) => Some(class),
                DeletionPlan::Signed => None,
                DeletionPlan::Wait => {
                    self.idle(slot);
                    return Ok(());
                }
                DeletionPlan::Ask => {
                    if let Some(Outgoing::Text(t)) = self.outbox.pop(channel) {
                        Outbox::undeleted(&mut self.out, channel, &t, TELLS_SERVER, true);
                        self.done_with(channel, &t);
                    }
                    return self.send_next(slot);
                }
            }
        } else if let Some((files, wake, count)) = plain {
            match self.text_plan(channel, files, wake.as_ref(), count) {
                TextPlan::Sealed { class, mention: of } => {
                    mention = of;
                    Some(class)
                }
                TextPlan::Signed => None,
                TextPlan::Wait => {
                    self.idle(slot);
                    return Ok(());
                }
            }
        } else {
            None
        };
        let gossip = self.replay.log.last().cloned();
        let on_hold = self.sending_held();
        let awaiting = self.awaiting_trust(channel);
        let group = self.groups.group_of(slot).expect("checked above");
        let telling = self.names.telling_waits_in(slot);
        let carried_names_key = self.names_key_carried(slot, group.head());
        if matches!(self.outbox.front(channel), Some(Outgoing::NamesKey))
            && (telling.is_none() || carried_names_key != telling)
        {
            // Told since by another message, or not to be told here yet.
            self.outbox.pop(channel);
            return self.send_next(slot);
        }
        let newest_names_key = carried_names_key.and_then(|id| self.names.names_keys().get(&id));
        let hiding = self.history.hiding();
        let own_profile = self.names.own_profile().clone();
        if hiding {
            if let Some(Outgoing::Text(text)) = self.outbox.pop(channel) {
                self.give_up_text(channel, &text, HIDING);
            }
            return self.send_next(slot);
        }
        if on_hold || awaiting {
            // Sent once the server's state is settled.
            self.idle(slot);
            return Ok(());
        }
        let next = self.outbox.front(channel).expect("checked above");
        let control = matches!(next, Outgoing::Control(_) | Outgoing::NamesKey);
        let pins = matches!(next, Outgoing::Pins(_));
        let quiet = taken_back || matches!(next, Outgoing::Text(text) if text.quiet);
        let thread = match next {
            Outgoing::Text(text) => text.thread().map_or(0, |t| t.id),
            _ => 0,
        };
        // One deleted since says nothing, and publishes nothing.
        let set = match next {
            Outgoing::Text(text) if !taken_back => text.set.clone(),
            _ => Vec::new(),
        };
        let (content, send_id) = match next {
            Outgoing::Text(text) => {
                let mut content = if taken_back {
                    pb::Content::default()
                } else {
                    text.content.clone()
                };
                // The profile key goes on as each try is sealed, so a text
                // queued before a new key carries the new one.
                if let Some(pb::content::Kind::Text(t)) = &mut content.kind {
                    t.profile_key = self.session.profile_key().clone();
                }
                (content, text.send_id.to_vec())
            }
            Outgoing::Control(content) | Outgoing::Pins(content) => (content.clone(), vec![]),
            Outgoing::NamesKey => (pb::Content::default(), vec![]),
        };
        let attachments = match next {
            Outgoing::Text(text) => text.files().iter().map(|a| a.blob.clone()).collect(),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => vec![],
        };
        let attach_secrets = match next {
            Outgoing::Text(text) => text.secrets.clone(),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => vec![],
        };
        // One tried before keeps the secret its first try named.
        let secrets = &self.keys.secrets;
        let account = match next {
            Outgoing::Text(text) => secrets.numbered(text.secret),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
        };
        let account = account.unwrap_or(secrets.newest());
        let (delete_tag, deletes) = match next {
            // Nothing deletes a deletion.
            Outgoing::Text(text) if text.deletes.is_empty() => {
                let me = self.keys.identity.public();
                let own = moose_e2ee::encryption::message_ref(&me, &text.send_id);
                let secret = deletion::secret(account, &own);
                (deletion::tag(&secret).to_vec(), vec![])
            }
            Outgoing::Text(text) => {
                let deletion = |(id, reference): &(u64, [u8; 16])| {
                    let with = text.sent_with.get(id).and_then(|n| secrets.numbered(*n));
                    pb::Deletion {
                        id: *id,
                        secret: deletion::secret(with.unwrap_or(secrets.newest()), reference)
                            .to_vec(),
                    }
                };
                (vec![], text.deletes.iter().map(deletion).collect())
            }
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => (vec![], vec![]),
        };
        let wake_hints = match next {
            Outgoing::Text(text) => mentions::wake_hints(text.body()),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
        };
        // Who stands behind a member key goes with every text, so whichever
        // of them another device opens tells it.
        let epoch = group.channel_epoch(channel).expect("checked above");
        let profile = match next {
            Outgoing::Text(t) if t.deletes.is_empty() => own_profile,
            _ => Vec::new(),
        };
        let account = account.number();
        self.device.carry_profile(profile);
        self.device.carry_secret(account);
        self.device.carry_newest_names_key(newest_names_key);
        // Said of everything a person sends, for good too; a control message
        // or a pin list is never timed.
        let lasting = match next {
            Outgoing::Text(text) => text.lasting,
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => Lasting::default(),
        };
        let again = match next {
            // One sent again keeps the time it began with.
            Outgoing::Text(text) if !text.content_is_of_another() => text.stays(self.out.clock.now),
            _ => None,
        };
        let lasting = again.map_or(lasting, Lasting::text);
        let disappears_after =
            Some(lasting.told(self.session.server_clock().at(self.out.clock.now)));
        self.device.disappear_after(lasting.after);
        // Every try of a person's message seals its send id as the body's
        // nonce, so its reference is the same whichever try is stored.
        let sealed = match next {
            Outgoing::Text(text) => self.device.seal_once(
                group,
                channel,
                content,
                gossip,
                self.out.clock.now,
                text.send_id,
            ),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => {
                self.device
                    .seal_in(group, channel, content, gossip, self.out.clock.now)
            }
        };
        self.device.carry_profile(Vec::new());
        self.device.carry_newest_names_key(None);
        self.device.disappear_after(0);
        let envelope = match sealed {
            Ok(envelope) => envelope,
            Err(EncryptionError::TooLarge) => {
                match self.outbox.pop(channel) {
                    Some(Outgoing::Text(text)) => {
                        self.give_up_text(channel, &text, "That message is too long to send.")
                    }
                    _ => self.fail(Some(channel), "That message is too long to send."),
                }
                return self.send_next(slot);
            }
            Err(e) => return Err(e.into()),
        };
        let hash = moose_e2ee::encryption::envelope_hash(&envelope);
        // One too long for the tokens held goes signed in.
        let count = moose_core::tokens::tokens_for_message(envelope.len(), headline);
        let payment = seal.and_then(|class| self.outbox.pay(channel, class, count));
        if deletion.is_some() && seal.is_some() && payment.is_none() {
            // Not one that deletes: it would tell who sent the messages.
            if let Some(t) = self.outbox.front_text_mut(channel) {
                t.pay = t.pay.next();
            }
            return self.send_next(slot);
        }
        let sealed = payment.is_some();
        let mention = mention.filter(|_| sealed);
        let mention_payment = mention.and_then(|(of, class)| self.outbox.pay(of, class, 1));
        let paid = seal.filter(|_| sealed).map(|class| (channel, class));
        let paid = paid.into_iter().chain(mention).collect();
        let mut repeat = false;
        let head = self
            .replay
            .community
            .as_ref()
            .map_or(0, |c| c.head_sequence);
        if let Some(text) = self.outbox.front_text_mut(channel) {
            repeat = std::mem::replace(&mut text.tried, true);
            text.secret = account;
            if !repeat {
                text.tried_at = head;
            }
            let first_signed = !sealed && !std::mem::replace(&mut text.signed, !sealed);
            // Kept before it leaves: a restart that took a text sent signed
            // for a new one could send it sealed, and it would be there twice.
            if !repeat || first_signed {
                let text = text.saved();
                self.outbox.keep_queued(&mut self.out, channel, text);
            }
        }
        self.request(
            Pending::Send {
                channel,
                slot,
                send_id: send_id.clone(),
                hash,
                paid,
                repeat,
                emptied: taken_back,
                names_key: carried_names_key,
            },
            Request::SendMessage(pb::SendMessage {
                pins,
                thread,
                channel,
                epoch,
                envelope,
                control,
                send_id,
                attachments,
                wake: wake_hints,
                quiet,
                payment,
                attach_secrets,
                mention_payment,
                delete_tag,
                deletes,
                disappears_after,
                headline,
                set,
            }),
        );
        Ok(())
    }
}
