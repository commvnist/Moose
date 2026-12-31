//! What the server answers to the requests of channel groups, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn groups_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Commits { slot, searching }, Reply::Commits(commits)) => {
                let moved = false;
                self.commits(slot, searching, CommitsPage { commits, moved })?;
            }
            (
                Pending::Welcome {
                    slot,
                    candidate,
                    rest,
                },
                Reply::Welcome(w),
            ) => {
                self.welcome(slot, candidate, rest, &w.welcome, &w.tree)?;
            }
            (Pending::Claim { slot, device }, Reply::KeyPackage(p)) => {
                self.claimed(slot, device, p.package)?;
            }
            (Pending::Claims { slot, devices }, Reply::KeyPackages(p)) => {
                let mut packages = p.packages.into_iter();
                for device in devices {
                    let package = packages.next().unwrap_or_default();
                    if package.is_empty() {
                        self.found_unclaimable(device, true);
                    }
                    self.claimed(slot, device, package)?;
                }
            }
            (Pending::Commit { slot }, Reply::CommitAccepted(_)) => {
                let s = self.groups.slots.entry(slot).or_default();
                if let Some(group) = &mut s.group {
                    group.merge_own_commit(&self.device)?;
                }
                if let Some(previous) = s.previous.take() {
                    previous.delete(&self.device)?;
                }
                s.sent_commit = None;
                let started = std::mem::take(&mut s.unordered);
                self.own_change_ordered(slot, started);
                self.added_anew(slot);
                self.change_taken(slot);
                self.moved_on(slot);
                self.keep(Keep::Now);
                if started && self.is_bounded(slot) && self.sending(slot) {
                    // What waits goes at once: a member who ends each new
                    // group has heard of this one by now.
                    self.groups.slots.entry(slot).or_default().again = false;
                    self.follow_log(slot)?;
                    self.sync_slot(slot);
                } else {
                    self.groups.slots.entry(slot).or_default().busy = false;
                    self.sync_slot(slot);
                }
            }
            (Pending::Segments { slot, page, .. }, Reply::Segments(list)) => {
                if let Some(s) = self.groups.slots.get_mut(&slot) {
                    s.segments_failed = 0;
                }
                self.segments(slot, &list.segments, page)?;
            }
            (Pending::Lease { slot, head }, Reply::CommitLease(_)) => {
                // Synced again from the start: the group and log may have
                // moved while the claim was under way.
                let s = self.groups.slots.entry(slot).or_default();
                s.lease = Some(head);
                s.again = true;
                self.idle(slot);
            }
            (Pending::RestartLease { slot }, Reply::CommitLease(lease)) => {
                self.restart_claimed(slot, &lease);
            }
            (Pending::Groups, Reply::Groups(groups)) => self.named(groups),
            (Pending::AddAnew, Reply::Ok(_)) => {}
            (
                Pending::KeyringClaim {
                    channel,
                    message,
                    answer,
                    ..
                },
                Reply::Ok(_),
            ) => {
                self.groups
                    .channels
                    .entry(channel)
                    .or_default()
                    .groups
                    .late_answers_drop_request(message);
                self.outbox
                    .queues
                    .entry(channel)
                    .or_default()
                    .push_back(Outgoing::Control(*answer));
                self.sync_channel(channel);
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn groups_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            Pending::CommitPart { .. } => {}
            // Asked again later, also of an older server, which may be a
            // newer one by then.
            Pending::AddAnew => {}
            Pending::Commits { slot, .. } => {
                self.idle(slot);
                self.group_refused(slot, code, e.message);
            }
            Pending::Welcome {
                slot,
                candidate,
                rest,
            } => {
                if code == ErrorCode::NotFound {
                    let s = self.groups.slots.entry(slot).or_default();
                    s.no_welcome.insert((candidate.group, candidate.epoch));
                }
                self.try_welcomes(slot, rest);
            }
            // Another reader answers it (ALREADY_DONE), or the request is
            // gone: nothing for this device to do, unless the request was
            // asked again and the claim may be held by a member it names.
            Pending::KeyringClaim {
                channel,
                message,
                asker,
                answer,
                unclaimed,
            } => {
                let ch = self.groups.channels.entry(channel).or_default();
                let taken = code == ErrorCode::AlreadyDone;
                if taken && unclaimed {
                    ch.groups.late_answers_drop_request(message);
                    self.outbox
                        .queues
                        .entry(channel)
                        .or_default()
                        .push_back(Outgoing::Control(*answer));
                    self.sync_channel(channel);
                } else {
                    if taken {
                        ch.groups
                            .late_answers_refused(message, self.out.clock.now_ms);
                    } else {
                        ch.groups.late_answers_drop_request(message);
                    }
                    self.groups.answered_take_back(&asker, channel);
                }
            }
            Pending::Claim { slot, device } => {
                self.found_unclaimable(device, code == ErrorCode::NotFound);
                self.claimed(slot, device, Vec::new())?;
            }
            // Refused for what it asks, so one by one they would be too: all
            // are asked for together again.
            Pending::Claims { slot, .. } => {
                if let Some(s) = self.groups.slots.get_mut(&slot) {
                    s.claims.clear();
                }
                if self.groups.slots.get(&slot).is_some_and(|s| s.unordered) {
                    self.drop_unordered(slot)?;
                }
                let s = self.groups.slots.entry(slot).or_default();
                s.turn_at = Some(self.out.clock.now_ms + CLAIMS_AGAIN_MS);
                self.idle(slot);
            }
            // It may have been ordered all the same: the group's commits say,
            // as after a lost connection.
            Pending::Commit { slot }
                if matches!(code, ErrorCode::Internal | ErrorCode::Unavailable) =>
            {
                self.groups.slots.entry(slot).or_default().busy = false;
                self.refused_as_behind(slot);
            }
            Pending::Commit { slot } => {
                let s = self.groups.slots.entry(slot).or_default();
                s.sent_commit = None;
                let head = s.group.as_ref().and_then(Group::head);
                let follows = head.filter(|_| !s.unordered).map(|h| h.sequence);
                if let Some(group) = &mut s.group {
                    group.discard_own_commit(&self.device)?;
                    self.keep(Keep::Now);
                }
                let s = self.groups.slots.entry(slot).or_default();
                if s.unordered {
                    // Another commit was ordered first.
                    self.drop_unordered(slot)?;
                }
                self.groups.slots.entry(slot).or_default().busy = false;
                match code {
                    ErrorCode::StaleEpoch | ErrorCode::StaleHead => {
                        if code == ErrorCode::StaleHead {
                            self.fetch_entries();
                        }
                        self.refused_as_behind(slot);
                    }
                    ErrorCode::RateLimited => {
                        let at =
                            self.out.clock.now_ms + u64::from(e.wait_ms).min(NOT_BEFORE_MOST_MS);
                        // One that followed an entry is told to wait once that
                        // allowance is used up as well.
                        let newest = self.slot_newest(slot);
                        let until = if follows.is_some_and(|head| head < newest) {
                            u64::MAX
                        } else {
                            newest
                        };
                        let s = self.groups.slots.entry(slot).or_default();
                        s.not_before = Some((at, until));
                        s.turn_at = Some(at);
                        self.idle(slot);
                    }
                    // Looked at again once the move is through.
                    ErrorCode::SpaceMoving | ErrorCode::SpaceMoved => self.offer_later(slot),
                    _ => {
                        self.idle(slot);
                        self.fail(Some(self.lead(slot)), e.message);
                    }
                }
            }
            // The server failed at it: asked again a few times, as following
            // the group without an answer loses the keys it would bring.
            Pending::Segments { slot, of, page }
                if matches!(code, ErrorCode::Internal | ErrorCode::Unavailable)
                    && self
                        .groups
                        .slots
                        .get(&slot)
                        .is_some_and(|s| s.segments_failed < SEGMENTS_FAILED_WAITS_MS.len()) =>
            {
                let (channel, group) = of.map_or_else(|| (self.lead(slot), slot), |c| (c, 0));
                let s = self.groups.slots.get_mut(&slot).expect("checked above");
                let at = self.out.clock.now_ms + SEGMENTS_FAILED_WAITS_MS[s.segments_failed];
                s.segments_failed += 1;
                self.queue_request_at(
                    at,
                    Pending::Segments { slot, of, page },
                    Request::GetSegments(pb::GetSegments { channel, group }),
                );
            }
            // The group is followed all the same, without the keys the answer
            // would have brought.
            Pending::Segments { slot, of, page } => {
                let waiting = of.is_some() || page.is_some();
                if of.is_none() {
                    self.group_refused(slot, code, e.message);
                }
                if waiting {
                    self.after_segments(slot, page)?;
                } else {
                    self.idle(slot);
                }
            }
            Pending::Lease { slot, head } => match code {
                // Another device holds the change, or made it: the sync
                // fetches a commit made, and the claim is tried for again.
                ErrorCode::AlreadyDone => {
                    let until = self.out.clock.now_ms + LEASE_AGAIN_MS;
                    let s = self.groups.slots.entry(slot).or_default();
                    s.lease_held_until = Some(until);
                    s.again = true;
                    self.idle(slot);
                }
                // Newer entries came while the claim was under way. The server
                // takes the change this device had its turn for all the same:
                // it is made without the claim, or whoever joins would wait
                // for as long as others keep joining.
                ErrorCode::StaleHead => {
                    let s = self.groups.slots.entry(slot).or_default();
                    s.lease = Some(head);
                    s.again = true;
                    self.idle(slot);
                    self.fetch_entries();
                }
                _ => {
                    self.idle(slot);
                    self.group_refused(slot, code, e.message);
                }
            },
            // A server from before such claims, or nothing to claim any
            // more: the group is looked at again, and the server orders
            // one start of it whoever claims.
            Pending::RestartLease { slot } => {
                self.restart_claimed(slot, &pb::CommitLease::default())
            }
            // Entries wait meanwhile: asked again after a pause that
            // doubles with each refusal (a process behind another's head
            // refuses a sequence past its own).
            Pending::Groups => {
                if self.group_names.refused(self.out.clock.now_ms) {
                    self.fail(
                                    None,
                                    format!("This server hasn't said how this community's encryption is grouped, so nothing new shows yet ({}). Trying again.", e.message),
                                );
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
