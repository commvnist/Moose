//! What the server answers to the requests of messages, reports and posts, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn messages_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::WebhookPosts, Reply::WebhookPosts(p)) => self.take_posts(p.posts),
            (Pending::ReportKey, Reply::Ok(_)) => {}
            (Pending::Reports, Reply::Reports(r)) => self.reports(r.reports),
            (Pending::CloseReport, Reply::Ok(_)) => self.fetch_reports(true),
            (Pending::ReportMessage(filing), Reply::Messages(m)) => {
                self.report_message(filing, m.messages);
            }
            (Pending::ReportKeys(filing, sealed), Reply::ReportKeys(k)) => {
                self.report_to(filing, sealed, k.keys);
            }
            (
                Pending::Report {
                    channel,
                    message,
                    reached,
                    moderators,
                },
                Reply::Ok(_),
            ) => self.events.push(Event::Reported {
                channel,
                message,
                reached,
                moderators,
            }),
            (Pending::History { channel, back }, Reply::Messages(m)) => match back {
                Some(back) => self.read_back(channel, m, back),
                None => {
                    self.history(channel, m.messages);
                }
            },
            (Pending::Posts { channel, before }, Reply::Messages(m)) => {
                self.posts_page(channel, before, m);
            }
            (
                Pending::Thread {
                    channel,
                    root,
                    before,
                },
                Reply::Messages(m),
            ) => self.thread_page(channel, root, before, m.messages),
            (Pending::Numbers { channel, ask }, Reply::Messages(m)) => {
                self.numbers_looked_at(channel, ask, &m.messages);
            }
            (Pending::ControlRows { channel }, Reply::Messages(m)) => {
                let ch = self.groups.channels.entry(channel).or_default();
                let more = m.messages.len() >= BACK_PAGE as usize;
                ch.groups.stays_rows_read(&m.messages, more);
                self.read_page(channel, m.messages);
            }
            (
                Pending::Deletions {
                    channel,
                    after,
                    stuck,
                    from,
                },
                Reply::Messages(m),
            ) => self.deletions(channel, m.messages, after, stuck, from),
            (Pending::PinLists { channel, page }, Reply::Messages(m)) => {
                // A full page with none that counts: read further back.
                let full = m.messages.len() >= PIN_PAGE as usize;
                let oldest = m.messages.iter().map(|m| m.id).min();
                let read = self.history(channel, m.messages);
                let (counted, unopened) = (read.pins_counted, read.unopened);
                if counted || unopened {
                    // Shown, or older than the list shown; or a list this
                    // device can't open yet, read again once a keyring
                    // opens it.
                } else if full
                    && page < PIN_PAGES
                    && let Some(before) = oldest
                {
                    self.ask_pins(channel, before, page + 1);
                } else {
                    // Read back as far as lists are read, and none counts:
                    // the channel pins nothing yet.
                    let ch = self.messages.channels.entry(channel).or_default();
                    if ch.pins.is_none() {
                        ch.pins = Some((0, Vec::new()));
                        self.events.push(Event::Pins {
                            channel,
                            pins: Vec::new(),
                            by: None,
                            id: 0,
                        });
                    }
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn messages_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            // Sent again on the next connection.
            Pending::ReportKey => {}
            Pending::Reports | Pending::CloseReport => self.fail(None, e.message),
            Pending::ReportMessage(moderation::Filing { channel, .. })
            | Pending::ReportKeys(moderation::Filing { channel, .. }, _)
            | Pending::Report { channel, .. } => self.fail(Some(channel), e.message),
            // Asked again at the next post's notice or sign-in.
            Pending::WebhookPosts => self.messages.asking_posts = false,
            // The slot isn't busy with it: another step may be under way.
            // Of a channel closed to this member the log tells.
            Pending::History { channel, back } => {
                if code != ErrorCode::NotPermitted || self.can_read(channel) {
                    self.fail(Some(channel), e.message);
                }
                if back.is_some() {
                    self.newest_was_read(channel, true, false);
                }
            }
            Pending::Posts { channel, before } => self.events.push(Event::PostsRead {
                channel,
                before,
                next: None,
                posts: Vec::new(),
            }),
            Pending::Thread {
                channel,
                root,
                before,
            } => self.events.push(Event::ThreadRead {
                channel,
                root,
                before,
                next: None,
                ids: Vec::new(),
                had: Vec::new(),
            }),
            Pending::Numbers { channel, .. } => self.newest_was_read(channel, true, false),
            // Asked for again on the next connection.
            Pending::PinLists { .. } | Pending::ControlRows { .. } => {}
            Pending::Deletions { channel, from, .. } => {
                if from.is_none() {
                    self.deletions_answered(channel);
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
