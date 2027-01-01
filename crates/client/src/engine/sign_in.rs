//! Signing in, from the server's answer on: the order in which the engine's
//! modules learn of it. This is coordinator code: it holds the whole engine,
//! takes no module out of it, and asks each to change its own state.

use crate::session::Ahead;
use crate::*;

impl Engine {
    pub(crate) fn sign_in_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Auth, Reply::Ready(ready)) => self.server_ready(ready),
            (Pending::LogAhead, Reply::Entries(e)) => self.looked_ahead(e),
            (Pending::LeftSegments { slot, channel, .. }, Reply::Segments(mut list)) => {
                list.segments.retain(|s| s.channel == channel);
                self.place(slot, &list.segments);
                self.hand_on_left(slot);
                self.settled_before_switch();
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    /// A question asked before switching was refused.
    pub(crate) fn sign_in_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        match pending {
            Pending::LogAhead => self.settled_before_switch(),
            Pending::LeftSegments {
                slot,
                channel,
                tries,
            } => {
                let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
                let failed = matches!(code, ErrorCode::Internal | ErrorCode::Unavailable);
                match SEGMENTS_FAILED_WAITS_MS.get(tries).filter(|_| failed) {
                    Some(wait) => self.queue_request_at(
                        self.out.clock.now_ms + wait,
                        Pending::LeftSegments {
                            slot,
                            channel,
                            tries: tries + 1,
                        },
                        Request::GetSegments(pb::GetSegments { channel, group: 0 }),
                    ),
                    None => self.settled_before_switch(),
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn server_ready(&mut self, mut ready: pb::Ready) {
        self.session.answered();
        self.history.asking_begins(self.out.clock.now_ms);
        let statuses = std::mem::take(&mut ready.statuses);
        self.statuses_ready(statuses, ready.hidden);
        if self.session.signed_in_only() {
            self.out.tell(Event::SignedIn { member: false });
            return;
        }
        if let Some(side) = ready.superseded.take()
            && self.give_way(side)
        {
            return;
        }
        if let Some(side) = ready.lost_branch.take() {
            // Carried once caught up.
            self.offered_lost_branch(side);
        }
        self.hub_says_unsettled(&ready.takeovers);
        self.settle_before_switch(ready);
    }

    /// Where the server forms its groups the other way now, every group held
    /// is left ([`Engine::switch_mode`]) and with it the keys of a channel it
    /// ran for that this device doesn't know the start of yet
    /// ([`Engine::lacks`]). So that is asked first, for channels it has read
    /// ever since by the entries it missed too; the state saved until then is
    /// the one from before.
    fn settle_before_switch(&mut self, ready: pb::Ready) {
        let has_lacks = self.groups.slots.keys().any(|&s| !self.lacks(s).is_empty());
        let needs = ready.shared_groups != self.shared() && has_lacks;
        let Some(log) = self.replay.community.clone().filter(|_| needs) else {
            return self.ready_on(ready);
        };
        let head = ready.head.clone();
        self.session
            .wait_to_switch(ready, log, self.replay.tracker.clone());
        self.look_ahead(head);
    }

    /// Asks for the entries this device missed up to `head`; once there are
    /// none, where the channels start. A log that differs from the server's
    /// says nothing of who may read.
    fn look_ahead(&mut self, head: Option<pb::Head>) {
        let ahead = self.session.before_switch();
        let Some(at) = head.zip(ahead).map(|(head, ahead)| ahead.against(&head)) else {
            return self.settled_before_switch();
        };
        let same = match at {
            Ahead::Short(after) => {
                return self.request(
                    Pending::LogAhead,
                    Request::GetEntries(pb::GetEntries {
                        after,
                        from_start: false,
                        limit: ENTRIES_PAGE,
                        reads_take_over: true,
                    }),
                );
            }
            Ahead::There { same } => same,
        };
        let lacking = self
            .groups
            .slots
            .iter()
            .filter(|_| same)
            .map(|(&slot, s)| {
                let of = s.group.as_ref().and_then(|g| g.head());
                let channels = self.lacks(slot).into_iter().map(|(c, _)| c).collect();
                (slot, of.map_or(0, |h| h.sequence), channels)
            })
            .collect();
        let me = self.device.device_key();
        let ahead = self.session.before_switch();
        let asks = ahead
            .map(|ahead| ahead.asks(lacking, &me))
            .unwrap_or_default();
        if asks.is_empty() {
            return self.settled_before_switch();
        }
        for (slot, channel) in asks {
            self.request(
                Pending::LeftSegments {
                    slot,
                    channel,
                    tries: 0,
                },
                Request::GetSegments(pb::GetSegments { channel, group: 0 }),
            );
        }
    }

    fn looked_ahead(&mut self, e: pb::Entries) {
        let Some(ahead) = self.session.before_switch() else {
            return;
        };
        if ahead.read(&e.entries) {
            self.look_ahead(e.head);
        } else {
            self.settled_before_switch();
        }
    }

    /// One question of [`Engine::settle_before_switch`] is done with.
    fn settled_before_switch(&mut self) {
        if let Some(ready) = self.session.one_answered() {
            self.ready_on(ready);
        }
    }

    /// Goes on signing in, once nothing of the groups held is needed.
    fn ready_on(&mut self, mut ready: pb::Ready) {
        self.session.set_signed_in(true);
        self.names_keys_may_come();
        self.session.takes(&mut ready, self.out.clock.now);
        self.sealing_reached();
        self.compare_heads(ready.head.as_ref());
        self.set_restoring_replaced(ready.keys_replaced);
        self.session.holds_packages(&mut ready);
        // Sent on the last connection, they may have been stored.
        self.clear_offered();
        if ready.shared_groups != self.shared() {
            if self.replay.log.is_empty() {
                // Nothing replayed yet: the tracker's skip before this
                // device is listed stays.
                self.assignment = Assignment::new(if ready.shared_groups {
                    GroupMode::Shared
                } else {
                    GroupMode::PerChannel
                });
            } else if let Err(e) = self.switch_mode(ready.shared_groups) {
                self.fail(
                    None,
                    format!("This device's encryption state couldn't be kept ({e})."),
                );
            }
        }
        // Signing in where this device last read the community as a
        // member, with no join under way, means it was removed meanwhile.
        if !ready.member
            && self.replay.community.is_some()
            && matches!(self.session.intent(), Intent::SignIn)
            && !self.join_lost()
        {
            let me = self.identity();
            if !self.removed()
                && self
                    .replay
                    .community
                    .as_ref()
                    .is_some_and(|c| c.is_member(&me))
            {
                self.no_longer_member();
            }
            // The log told of it already.
            self.session.set_removed(true);
            self.restores_no_more();
        }
        self.set_member(ready.member);
        self.tell_restored();
        self.out.tell(Event::SignedIn {
            member: ready.member,
        });
        if ready.member {
            self.fetch_entries();
            // A pause left from before the connection dropped would ask a
            // second time.
            self.group_names.signed_in();
            self.ask_names();
            self.messages.asking_posts = false;
            self.messages.posts_wait_for_log = true;
            return;
        }
        match self.session.intent().clone() {
            // Its channels and invite follow once the founding lands
            // (caught_up).
            Intent::Found {
                claim_token, name, ..
            } if ready.needs_founding => self.found(name, None, claim_token),
            // Its channel and invites follow once the founding lands
            // (caught_up).
            Intent::Start { kind, name, .. } if ready.needs_founding => {
                self.found(name, Some(kind.into()), String::new());
            }
            Intent::Found { .. } => self.out.tell(Event::AdmissionRefused {
                message: "This server is already set up. Ask its owner for an invite.".into(),
            }),
            Intent::Start { .. } => self.out.tell(Event::AdmissionRefused {
                message: "This conversation was already set up.".into(),
            }),
            Intent::Join { .. } | Intent::Rotate { .. } => {
                self.request(Pending::Head, Request::GetHead(self.head_request()));
            }
            Intent::SignIn => {}
        }
    }

    /// Writes the founding entry of a community, or of a conversation of
    /// `kind`.
    fn found(&mut self, name: String, kind: Option<i32>, claim_token: String) {
        let found = self.found_change(pb::Found {
            name,
            owner_document: Some(self.keys.document.clone()),
            kind: kind.unwrap_or_default(),
            ..Default::default()
        });
        let found = self.sign_founding(found);
        self.submit(found, claim_token);
    }
}
