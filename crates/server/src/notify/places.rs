//! The channels and threads a device chose (`SetWake`), by which a wake goes
//! beside the device's level: with the app closed the same messages notify
//! as with it open.

use std::collections::HashMap;

use moose_proto::Message;
use moose_proto::v1 as pb;

use crate::error::ApiError;
use crate::push::{LEVEL_ALL, LEVEL_MENTIONS, LEVEL_NONE, Why};

/// The most channels, and the most threads, one device names.
const MOST: usize = 200;

/// A `WakeLevel` as stored.
pub(crate) fn stored_level(level: i32) -> Result<i16, ApiError> {
    match pb::WakeLevel::try_from(level) {
        Ok(pb::WakeLevel::All) => Ok(LEVEL_ALL),
        Ok(pb::WakeLevel::Mentions | pb::WakeLevel::Unspecified) => Ok(LEVEL_MENTIONS),
        Ok(pb::WakeLevel::None) => Ok(LEVEL_NONE),
        Err(_) => Err(ApiError::malformed()),
    }
}

#[derive(Default)]
pub(crate) struct Places {
    channels: HashMap<u64, i16>,
    /// By channel and thread: followed, or turned off.
    threads: HashMap<(u64, u64), bool>,
}

impl Places {
    pub(crate) fn parse(w: &pb::SetWake) -> Result<Self, ApiError> {
        if w.channels.len() > MOST || w.threads.len() > MOST {
            return Err(ApiError::malformed());
        }
        let mut places = Self::default();
        for c in &w.channels {
            places.channels.insert(c.channel, stored_level(c.level)?);
        }
        for t in &w.threads {
            places.threads.insert((t.channel, t.thread), t.follow);
        }
        Ok(places)
    }

    /// `w`'s two lists as a row keeps them; empty where it names nothing.
    pub(crate) fn kept(w: &pb::SetWake) -> Vec<u8> {
        pb::SetWake {
            channels: w.channels.clone(),
            threads: w.threads.clone(),
            ..Default::default()
        }
        .encode_to_vec()
    }

    /// What a row keeps.
    pub(crate) fn of_row(kept: &[u8]) -> Self {
        if kept.is_empty() {
            return Self::default();
        }
        let read = pb::SetWake::decode(kept)
            .ok()
            .and_then(|w| Self::parse(&w).ok());
        read.unwrap_or_else(|| {
            tracing::warn!("a stored wake's places can't be read; it goes by its level alone");
            Self::default()
        })
    }

    /// Whether some channel notifies of anything by a level of its own.
    pub(crate) fn any_loud(&self) -> bool {
        self.channels.values().any(|level| *level != LEVEL_NONE)
    }

    /// The level that counts in `channel`, where `whole` is the community's.
    pub(crate) fn level(&self, channel: u64, whole: i16) -> i16 {
        self.channels.get(&channel).copied().unwrap_or(whole)
    }

    /// What a message in `thread` of `channel` (0: in the channel itself) is
    /// to this device: a reply in a thread it follows is more than any
    /// message, and of one turned off only a mention is left.
    pub(crate) fn why(&self, channel: u64, thread: u64, why: Why) -> Option<Why> {
        let chosen = match thread {
            0 => None,
            _ => self.threads.get(&(channel, thread)),
        };
        match chosen {
            Some(true) if why == Why::Other => Some(Why::Followed),
            Some(false) if why != Why::Mention => None,
            _ => Some(why),
        }
    }
}
