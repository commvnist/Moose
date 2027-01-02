//! One text posted to one channel: [`post`] connects as [`crate::run`]
//! does, sends, and ends once the server has taken it.

use std::path::Path;
use std::time::Duration;

use moose_client::{Engine, Event};
use moose_core::community::Id;
use moose_core::keys::random_bytes;
use moose_core::permissions::Permissions;
use moose_proto::v1 as pb;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::{BotError, Config, Incoming, now_ms, run_connected, waits_in};

/// How long after signing in, and after the last change to the community,
/// the log may still be on its way: only then is a channel or a right that
/// isn't there said to be missing.
const SETTLE: Duration = Duration::from_secs(5);

/// A text on its way, as one run of the bot sees it.
pub(crate) struct Post {
    channel: String,
    text: String,
    within: Duration,
    deadline: Instant,
    send_id: [u8; 16],
    /// When this connection signed in, or the community last changed since.
    signed_in: Option<Instant>,
    /// The channel it was queued for.
    queued: Option<Id>,
    /// What the engine last said went wrong.
    trouble: Option<String>,
    outcome: Option<Result<(), String>>,
}

/// What the run does next for a [`Post`].
pub(crate) enum Step {
    /// The engine has something new to send.
    Send,
    Wait,
    /// Taken by the server, or given up.
    End,
}

impl Post {
    fn new(channel: &str, text: &str, within: Duration) -> Self {
        Self {
            channel: channel.to_owned(),
            text: text.to_owned(),
            within,
            deadline: Instant::now() + within,
            send_id: random_bytes(),
            signed_in: None,
            queued: None,
            trouble: None,
            outcome: None,
        }
    }

    pub(crate) fn connecting(&mut self) {
        self.signed_in = None;
    }

    pub(crate) fn heard(&mut self, event: Event) {
        match event {
            Event::SignedIn { .. } => self.signed_in = Some(Instant::now()),
            Event::CommunityChanged if self.signed_in.is_some() => {
                self.signed_in = Some(Instant::now());
            }
            Event::Failed {
                unsent: Some(unsent),
                message,
                ..
            } if unsent.send_id == self.send_id => self.outcome = Some(Err(message)),
            Event::NoAccount { .. } => self.outcome = Some(Err(NOT_ADDED.into())),
            Event::Failed { message, .. } => self.trouble = Some(message),
            _ => {}
        }
    }

    /// Queues the text once it can go, and sees whether it went.
    pub(crate) fn look(&mut self, engine: &mut Engine) -> Step {
        if self.outcome.is_some() {
            return Step::End;
        }
        if let Some(channel) = self.queued {
            if !engine.queued().iter().any(|u| u.send_id == self.send_id) {
                self.outcome = Some(Ok(()));
                return Step::End;
            }
            if engine.texts_waiting().iter().any(|(c, _)| *c == channel) {
                self.outcome = Some(Err(waits_in(&self.channel)));
                return Step::End;
            }
        } else if let Some(signed_in) = self.signed_in {
            match self.target(engine) {
                Ok(channel) => {
                    let text = pb::Text {
                        body: self.text.clone(),
                        ..Default::default()
                    };
                    let content = pb::Content {
                        kind: Some(pb::content::Kind::Text(text)),
                    };
                    engine.send_as(channel, content, None, self.send_id, now_ms());
                    self.queued = Some(channel);
                    return Step::Send;
                }
                Err(why) if signed_in.elapsed() >= SETTLE => {
                    self.outcome = Some(Err(why));
                    return Step::End;
                }
                Err(_) => {}
            }
        }
        if self.expired() {
            return Step::End;
        }
        Step::Wait
    }

    /// The channel the text goes to, or why there is none.
    fn target(&self, engine: &Engine) -> Result<Id, String> {
        if !engine.is_member() {
            return Err(
                "This bot isn't in the community: an admin adds it by its card (`moose-bot card`)."
                    .into(),
            );
        }
        let wanted = self.channel.strip_prefix('#').unwrap_or(&self.channel);
        let channels = engine.text_channels();
        let named: Vec<Id> = channels
            .iter()
            .filter(|(_, name)| name == wanted)
            .map(|(id, _)| *id)
            .collect();
        let channel = match named[..] {
            [one] => one,
            [] => wanted
                .parse()
                .ok()
                .filter(|id| channels.iter().any(|(c, _)| c == id))
                .ok_or_else(|| {
                    format!(
                        "There is no channel {} that this bot may read. An admin grants channels \
                         in Community settings > Bots.",
                        self.channel
                    )
                })?,
            _ => {
                let ids: Vec<String> = named.iter().map(Id::to_string).collect();
                return Err(format!(
                    "More than one channel is named {wanted}: say which by its id ({}).",
                    ids.join(", ")
                ));
            }
        };
        let may = engine.community().is_some_and(|c| {
            c.channel_permissions(&engine.identity(), channel, now_ms())
                .contains(Permissions::SEND_MESSAGES)
        });
        if !may {
            return Err(format!(
                "This bot may not send in {}. An admin grants Send Messages in Community \
                 settings > Bots.",
                self.channel
            ));
        }
        Ok(channel)
    }

    /// When to look again though nothing arrives.
    pub(crate) fn wake(&self) -> Instant {
        match self.signed_in {
            Some(at) if self.queued.is_none() => self.deadline.min(at + SETTLE),
            _ => self.deadline,
        }
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub(crate) fn over(&self) -> bool {
        self.outcome.is_some() || self.expired()
    }

    /// Takes a text that didn't go out of the queue, so a later run doesn't
    /// send what this one says it didn't.
    pub(crate) fn withdraw(&self, engine: &mut Engine) {
        if self.queued.is_some() && !matches!(self.outcome, Some(Ok(()))) {
            engine.forget_queued(&self.send_id);
        }
    }

    /// What became of it; `said` is the last the run said went wrong.
    fn end(self, said: Option<String>) -> Result<(), BotError> {
        let seconds = self.within.as_secs();
        let why = said
            .or(self.trouble)
            .map_or_else(String::new, |why| format!(" {why}"));
        match self.outcome {
            Some(Ok(())) => Ok(()),
            Some(Err(why)) => Err(BotError::NotPosted(why)),
            None if self.queued.is_some() => Err(BotError::NotPosted(format!(
                "The server didn't confirm the message within {seconds} s, and it isn't tried \
                 again. If the connection failed as it went, it may still have arrived.{why}"
            ))),
            None => Err(BotError::NotPosted(format!(
                "The server couldn't be reached and signed in to within {seconds} s.{why}"
            ))),
        }
    }
}

/// Posts `text` in `channel` (its name, or its id) as the bot in `dir`, and
/// returns once the server has taken it. Gives up after `within`, which
/// includes waiting for another `post` from the same folder to end.
pub async fn post(
    dir: &Path,
    config: Config,
    channel: &str,
    text: &str,
    within: Duration,
) -> Result<(), BotError> {
    let text = text.trim_end_matches(['\r', '\n']);
    if text.trim().is_empty() {
        return Err(BotError::NotPosted("There is nothing to post.".into()));
    }
    let mut post = Post::new(channel, text, within);
    // Two at once would each write the bot's encryption state over the
    // other's.
    let _lock = loop {
        match crate::lock(dir) {
            Err(BotError::Running(_)) if !post.expired() => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            locked => break locked?,
        }
    };
    let (incoming, mut heard) = mpsc::unbounded_channel();
    // Held, so that the run lasts until the text is done with.
    let (_outgoing, asked) = mpsc::unbounded_channel();
    let ran = run_connected(dir, config, incoming, asked, Some(&mut post)).await;
    let mut said = None;
    while let Ok(handing) = heard.try_recv() {
        if let Incoming::Error { message } = handing.done() {
            said = Some(message);
        }
    }
    // Taken by the server, it is posted whether or not the state was saved.
    if !matches!(post.outcome, Some(Ok(()))) {
        ran?;
    }
    post.end(said)
}
