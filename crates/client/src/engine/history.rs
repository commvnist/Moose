//! The engine's part in the log's history: the server's answers to the
//! requests of the community log, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn history_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Entries, Reply::Entries(e)) => self.entries(e),
            (Pending::Submit(entry), Reply::EntryAccepted(_)) => {
                self.set_submitting(false);
                self.set_retried(false);
                self.set_joins_waited(0);
                self.set_races(0);
                self.clear_offered();
                self.news();
                let plain = self.submitted_mut().take().map(|asked| asked.change);
                self.out.requests.change_landed(&entry);
                if self.took_over_a_shorter_log(&entry) {
                    return Ok(());
                }
                let changed = self.take_entry(&entry);
                self.named_names_key(&entry, plain.as_ref());
                self.after_entry(changed);
            }
            (Pending::Relay(entry), Reply::EntryAccepted(_)) => self.relayed(&entry),
            (Pending::Attestations, Reply::Attestations(a)) => self.stored_attestations(a),
            (Pending::Attest(signed), Reply::Ok(_)) => self.attested(&signed),
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn history_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            // Removed since it signed in, by a change it didn't hear of or
            // couldn't follow: no server gives it that one any more.
            Pending::Entries
                if code == ErrorCode::NotAMember
                    && self.member()
                    && self.replay.community.is_some()
                    && !self.join_lost() =>
            {
                self.set_fetching_entries(false);
                self.no_longer_member();
            }
            Pending::Entries => {
                self.set_fetching_entries(false);
                self.fail(None, e.message);
                self.entries_failed_for_catch_up();
                self.giving_look_failed();
                self.attestations_failed();
            }
            Pending::Submit(entry) if matches!(open_change(&entry), Some(Change::HubMove(_))) => {
                self.set_submitting(false);
                self.set_retried(false);
                self.fail_over_again(&entry);
                self.out.tell(Event::MoveRefused {
                    message: e.message,
                    again: code == ErrorCode::SpaceMoving || code == ErrorCode::StaleHead,
                });
                self.submit_next();
            }
            // A community moved before this device joined it: joined at
            // its hub instead, with the same invite.
            Pending::Submit(_)
                if code == ErrorCode::SpaceMoved
                    && !self.member()
                    && !e.moved_domain.is_empty() =>
            {
                self.set_submitting(false);
                self.out.tell(Event::JoinMoved {
                    domain: e.moved_domain,
                    space: e.moved_space,
                });
            }
            Pending::Submit(entry) => {
                self.set_submitting(false);
                if matches!(
                    open_change(&entry),
                    Some(
                        Change::Found(_)
                            | Change::Join(_)
                            | Change::UpdateIdentity(_)
                            | Change::RotateIdentity(_)
                    )
                ) {
                    // The key packages it carried were never stored.
                    self.clear_published();
                }
                // An identity update meeting another entry is caught up
                // and tried again for as long as entries keep landing first
                // (devices of one identity race to list each other); once
                // the log holds its document, it is dropped (submit_next).
                // A join is signed again on the new head in the same way.
                let tries = match open_change(&entry) {
                    Some(Change::UpdateIdentity(_)) if self.member() => IDENTITY_RACES,
                    Some(Change::Join(_) | Change::RotateIdentity(_)) if !self.member() => {
                        ADMISSION_RACES
                    }
                    _ => 0,
                };
                // The log may end at a change dated later than this device's
                // clock says, which only its members know.
                let early = code == ErrorCode::EntryRefused
                    && tries == ADMISSION_RACES
                    && !self.out.requests.replace_joins_late(true);
                // Nor may that be late enough, for some seconds.
                let still_early = !early
                    && code == ErrorCode::EntryRefused
                    && tries == ADMISSION_RACES
                    && e.message
                        .contains(&EntryError::TimeWentBackwards.to_string());
                if still_early && self.joins_waited() < JOINS_AGAIN {
                    self.set_joins_waited(self.joins_waited() + 1);
                    self.clear_submitted();
                    self.queue_request_at(
                        self.out.clock.now_ms + JOINS_AGAIN_MS,
                        Pending::Head,
                        Request::GetHead(self.head_request()),
                    );
                    return Ok(());
                }
                self.set_joins_waited(0);
                let racing = early || code == ErrorCode::StaleHead && self.races() < tries;
                self.set_races(if racing { self.races() + 1 } else { 0 });
                let submitted = self.submitted_mut().take();
                if let Some(Change::LostBranch(lost)) = open_change(&entry) {
                    let mut lost_at = lost.entries.iter().filter_map(decode_entry);
                    let ahead = lost_at.any(|e| e.created_at > self.out.clock.now);
                    if code == ErrorCode::RateLimited || ahead && code == ErrorCode::NotPermitted {
                        self.carries_later(lost, ahead.then_some(e.message));
                        return Ok(());
                    }
                    if code == ErrorCode::NotPermitted {
                        self.carries_never(e.message);
                        return Ok(());
                    }
                }
                let submitted = match submitted {
                    // Another entry has its place: the log says what became
                    // of a person's change.
                    Some(asked) if asked.made.is_some() && code == ErrorCode::StaleHead => {
                        self.unanswered_refused(&entry, asked);
                        return Ok(());
                    }
                    other => other,
                };
                let deletes = open_change(&entry)
                    .as_ref()
                    .and_then(taken_over::deleted_by);
                if let (ErrorCode::NotFound, Some((channel, id))) = (code, deletes) {
                    self.set_retried(false);
                    self.nothing_to_delete(channel, id);
                    self.submit_next();
                    return Ok(());
                }
                let ends_tokens = |a: &Asked| only_renews(&a.change);
                if submitted.as_ref().is_some_and(ends_tokens) {
                    // Nobody asked for it, so nobody is told.
                    self.renewing_over();
                    self.set_retried(false);
                    if code == ErrorCode::StaleHead {
                        self.fetch_entries();
                    } else {
                        self.submit_next();
                    }
                    return Ok(());
                }
                if submitted.as_ref().is_some_and(|a| only_binds(&a.change)) {
                    self.set_retried(false);
                    if code == ErrorCode::StaleHead {
                        // Another entry landed first.
                        self.plan_binding();
                        self.fetch_entries();
                    } else {
                        self.binding_refused();
                        self.submit_next();
                    }
                    return Ok(());
                }
                let renews = |a: &Asked| self.renews_names_key(&a.change);
                if submitted.as_ref().is_some_and(renews) {
                    if self.names_roots_empty() {
                        self.not_named_anew(code == ErrorCode::StaleHead);
                        return Ok(());
                    }
                    // Another entry landed first, or this server takes none
                    // like it: nobody asked for it, so nobody is told.
                    self.set_retried(false);
                    if code == ErrorCode::StaleHead {
                        self.fetch_entries();
                    } else {
                        self.submit_next();
                    }
                    return Ok(());
                }
                let submitted = submitted.or_else(|| open_change(&entry).map(Asked::from));
                let refused = submitted.clone();
                // A server that shows it as taken isn't sent another.
                let made = submitted.as_ref().is_some_and(|a| a.made.is_some());
                let seen = made && self.out.requests.is_in_the_log(&self.replay.log, &entry);
                let change =
                    submitted.filter(|_| self.member() && !seen && (!self.retried() || racing));
                if let (Some(change), ErrorCode::EntryRefused | ErrorCode::StaleHead) =
                    (change, code)
                {
                    // Perhaps another entry landed first: catch up, then
                    // sign it once more on top of the new head.
                    self.out.requests.signs_anew(&entry, change);
                    self.fetch_entries();
                } else if racing {
                    // Another entry landed between the head and the join.
                    self.request(Pending::Head, Request::GetHead(self.head_request()));
                } else {
                    let again = self.take_retried();
                    if self.member() {
                        if let Some((channel, id)) = deletes.filter(|_| refuses_for_good(code))
                            && self.stays_undeleted(channel, id)
                        {
                            self.out.tell(Event::DeletionRefused {
                                channel,
                                id,
                                message: e.message,
                                ask: false,
                            });
                            self.submit_next();
                            return Ok(());
                        }
                        let anew = code == ErrorCode::Clock && !again && !seen;
                        self.change_refused_for_good(&entry, refused, anew, e.message);
                        return Ok(());
                    }
                    self.clear_changes();
                    let admission = matches!(
                        open_change(&entry),
                        Some(Change::Join(_) | Change::Found(_) | Change::RotateIdentity(_))
                    );
                    if admission {
                        let rotating =
                            matches!(open_change(&entry), Some(Change::RotateIdentity(_)));
                        let message = if code == ErrorCode::StaleHead && rotating {
                            "Many changes reached this server at once. Try changing keys again."
                                .into()
                        } else if code == ErrorCode::StaleHead {
                            // The server's own text promises a retry.
                            "Many changes reached this server at once. Try joining again.".into()
                        } else {
                            e.message
                        };
                        self.out.tell(Event::AdmissionRefused { message });
                    } else {
                        self.fail(None, e.message);
                    }
                }
            }
            Pending::Relay(entry) => self.relay_refused(&entry, code),
            // Asked again on the next connection; a refused attestation is
            // made again at the next hourly one or on reconnecting.
            Pending::Attestations => self.attestations_failed(),
            // Made again in an hour.
            Pending::Attest(_) => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
