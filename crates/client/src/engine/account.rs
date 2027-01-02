//! This device and its account in the community: founding and joining,
//! key packages and the account's secrets.

use crate::groups::keys::Inherited;
use crate::*;

impl Engine {
    /// Asks the server for an empty space to found a conversation of
    /// `kind` in; [`Event::SpaceCreated`] names it. Only home accounts of
    /// the server may.
    pub fn create_space(&mut self, kind: pb::SpaceKind, now_ms: u64) {
        self.set_time(now_ms);
        self.request(
            Pending::CreateSpace,
            Request::CreateSpace(pb::CreateSpace { kind: kind.into() }),
        );
        self.pump();
    }

    /// Every epoch key this device holds, by channel, each with who
    /// vouched for it: what is handed to the engine of this browser's next
    /// device with [`Engine::inherit_keys`], so history it could read stays
    /// readable. Secret: the caller sends it nowhere.
    pub fn epoch_keys(&self) -> BTreeMap<Id, Vec<HeldKey>> {
        self.groups.epoch_keys()
    }

    /// Keeps `keys` (from [`Engine::epoch_keys`] of the engine this
    /// browser had before) for channels no group this
    /// engine holds carries yet: once a member adds this device, or it
    /// starts the group as the channel's only reader, they open the
    /// history they sealed.
    pub fn inherit_keys(&mut self, keys: BTreeMap<Id, Vec<HeldKey>>) {
        for (channel, keys) in keys {
            let carried = self
                .slot_of(channel)
                .and_then(|slot| self.groups.group_of(slot))
                .is_some_and(|g| g.channels().contains(&channel));
            if carried {
                continue;
            }
            if let Inherited::First = self.groups.inherit(channel, keys) {
                // So may the messages kept under them be.
                self.messages.deletions_may_be_missed();
            }
        }
    }

    /// Keeps the keys of names and messages that `before` holds, an engine
    /// this one takes the place of in the same community: this device could
    /// read those, and may be the last that holds them.
    pub fn takes_keys_along(&mut self, before: &Engine) {
        self.inherit_keys(before.epoch_keys());
        for key in before.kept_names_keys() {
            self.offer_names_key(key);
        }
    }

    /// Whether this member's log holds all that `intent`, a founding
    /// ([`Intent::Found`] or [`Intent::Start`]), adds after it: the app
    /// keeps the intent to resume ([`Engine::resume_setup`]) until then.
    pub fn is_set_up(&self, intent: &Intent) -> bool {
        self.is_member() && self.setup_missing(intent).is_empty()
    }

    /// Asks how the machine of this server is doing, for the owner of its
    /// own community, or whether it needs that owner, for an administrator:
    /// [`Event::HostState`] follows. Nothing does for anybody else, nor from a
    /// server that doesn't tell.
    pub fn fetch_host_state(&mut self, now_ms: u64) {
        self.set_time(now_ms);
        let me = self.identity();
        let asks = |c: &Community| {
            c.kind == pb::SpaceKind::Community
                && c.base_permissions(&me).contains(Permissions::ADMINISTRATOR)
        };
        if self.space() == 0 && self.signed_in() && self.replay.community.as_ref().is_some_and(asks)
        {
            self.request(
                Pending::HostState,
                Request::GetHostState(pb::GetHostState {}),
            );
            self.pump();
        }
    }

    /// Asks the machine of this server, as its owner, for a backup now or the
    /// next version tonight. [`Event::HostState`] follows, or
    /// [`Event::Failed`] with why not.
    pub fn ask_host(&mut self, wish: pb::HostWish, now_ms: u64) {
        self.set_time(now_ms);
        if self.space() == 0 && self.signed_in() {
            let wish = wish as i32;
            self.request(Pending::AskHost, Request::AskHost(pb::AskHost { wish }));
            self.pump();
        }
    }

    /// Whether an entry joined the log since the last call. A
    /// [`Event::CommunityChanged`] also follows presence and voice, which
    /// change nothing the engine keeps.
    pub fn take_log_moved(&mut self) -> bool {
        std::mem::take(&mut self.replay.log_moved)
    }

    /// Signs the Join on top of the head the server gave.
    pub(crate) fn admit_at(&mut self, head: pb::Head) {
        let Intent::Join { invite_code } = self.session.intent().clone() else {
            return;
        };
        if self.session.wrong_root(&head.root_hash) {
            self.history.mark_wrong_community();
            return self.out.tell(Event::AdmissionRefused {
                message: WRONG_COMMUNITY.into(),
            });
        }
        let (Ok(previous), Ok(root)) = (
            <[u8; 32]>::try_from(head.hash.as_slice()),
            <[u8; 32]>::try_from(head.root_hash.as_slice()),
        ) else {
            return self.fail(None, "The server sent an invalid log head.");
        };
        // Without the key that a whole link carries nobody reads the name
        // until this device is told that key and writes it again
        // ([`Engine::name_closed_again`]).
        let key = self.names.key_to_join_by(self.replay.community.as_ref());
        let key = key.unwrap_or_else(moose_core::keys::random_bytes);
        let name = self.session.own_name().unwrap_or_default();
        let sealed_name = core_names::seal_own_name(&key, name);
        // The code of an invite with a code key, as the server's head says, is
        // proven, so the log never holds it; any other is shown.
        let steps = self.keys.account.signed();
        let change = match head.invite_keyed && !invite_code.is_empty() {
            true => pb::Join {
                code_proof: moose_core::community::invite_proof(
                    &invite_code,
                    &root,
                    &self.identity(),
                    &previous,
                ),
                code_hash: moose_core::community::invite_code_hash(&invite_code).to_vec(),
                steps,
                sealed_name,
                ..Default::default()
            },
            false => pb::Join {
                invite_code,
                steps,
                sealed_name,
                ..Default::default()
            },
        };
        let entry = sign_entry_with(
            self.keys.signer(),
            head.sequence + 1,
            Some(previous),
            self.session
                .joins_at(self.out.clock, self.out.requests.joins_late()),
            Change::Join(change),
            None,
        );
        self.submit(entry, String::new());
    }

    pub(super) fn sign_founding(&self, found: Change) -> Signed {
        sign_entry_with(self.keys.signer(), 0, None, self.out.clock.now, found, None)
    }

    pub(super) fn key_packages(&mut self) -> Option<pb::PublishKeyPackages> {
        if let Some(refused) = self.out.requests.take_offered() {
            return Some(refused);
        }
        let packages: Result<Vec<_>, _> = (0..KEY_PACKAGES)
            .map(|_| self.device.key_package())
            .collect();
        match (packages, self.device.last_resort_key_package()) {
            (Ok(packages), Ok(last_resort)) => Some(pb::PublishKeyPackages {
                packages,
                last_resort,
            }),
            _ => {
                self.fail(None, "Couldn't make this device's encryption keys.");
                None
            }
        }
    }

    /// Signs and submits the next queued change on top of the log.
    /// A founding change naming a new names key, which seals a
    /// conversation's name (a community's stays plain for its invite
    /// page); the key is kept, so the setup after it is sealed too.
    pub(super) fn found_change(&mut self, mut found: pb::Found) -> Change {
        let named = <core_names::KeyId>::try_from(found.names_key_id.as_slice())
            .ok()
            .and_then(|id| core_names::recover(&self.keys.secrets, &id));
        let key = named.unwrap_or_else(|| {
            let (key, id) = core_names::new_key(self.keys.secrets.newest());
            found.names_key_id = id.to_vec();
            key
        });
        self.offer_names_key(key);
        let name = self.session.own_name().unwrap_or_default();
        found.sealed_own_name = core_names::seal_own_name(&key, name);
        let community = found.kind == pb::SpaceKind::Community as i32;
        let mut change = Change::Found(found);
        core_names::seal_change(&mut change, &key, community);
        change
    }

    /// What `intent` adds after its founding that the log lacks: for
    /// [`Intent::Found`], "#general", the "General" voice channel and the
    /// invite; for [`Intent::Start`], how long messages stay, the text channel
    /// and an invite for each invitee. Each is judged on its own (a text channel of any name
    /// counts, and an invite by its code, revoked or not), so a setup a
    /// restart cut off part way gets only what is missing. Empty for any
    /// other intent, or before the log is known.
    pub(super) fn setup_missing(&self, intent: &Intent) -> Vec<Change> {
        use moose_core::community::{
            ChannelKind, invite_code_hash, invite_code_key, is_proven_code,
        };
        let Some(c) = &self.replay.community else {
            return Vec::new();
        };
        let lacks = |kind| !c.channels.values().any(|ch| ch.kind == kind);
        let mut missing = Vec::new();
        let (text, invites) = match intent {
            Intent::Found { invite_code, .. } => ("general", vec![(None, invite_code)]),
            Intent::Start { name, invitees, .. } => (
                name.as_str(),
                invitees
                    .iter()
                    .map(|(identity, code)| (Some(identity), code))
                    .collect(),
            ),
            _ => return missing,
        };
        if lacks(ChannelKind::Text) {
            // Before there is a channel, so that nothing is written without it.
            if let Intent::Start { timer, .. } = intent
                && *timer != 0
                && c.message_timer == 0
            {
                missing.push(Change::SetCommunity(pb::SetCommunity {
                    message_timer_seconds: Some(*timer),
                    ..Default::default()
                }));
            }
            missing.push(Change::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Text.into(),
                name: text.into(),
                ..Default::default()
            }));
        }
        if matches!(intent, Intent::Found { .. }) && lacks(ChannelKind::Voice) {
            missing.push(Change::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Voice.into(),
                name: "General".into(),
                position: 1,
                ..Default::default()
            }));
        }
        for (invitee, code) in invites {
            let code_hash = invite_code_hash(code);
            if !c.invites.contains_key(&code_hash) {
                missing.push(Change::CreateInvite(pb::CreateInvite {
                    code_hash: code_hash.to_vec(),
                    invitee: invitee.map(|i| i.to_vec()).unwrap_or_default(),
                    code_key: if is_proven_code(code) {
                        invite_code_key(code).public().to_vec()
                    } else {
                        Vec::new()
                    },
                    ..Default::default()
                }));
            }
        }
        missing
    }

    /// Publishes this device's key packages, once, when the log lists it,
    /// unless the server still holds enough of the newest set. A device
    /// whose state was lost, or one whose server was restored from a
    /// backup, finds packages there it has no secrets for, so the count
    /// alone doesn't settle it.
    pub(crate) fn publish_once_listed(&mut self) {
        if !self.log_lists_this_device() {
            return;
        }
        if !self.session.published() {
            self.session.set_published(true);
            let (reference, left) = self.session.packages_held();
            let since = self.out.clock.now.saturating_sub(KEY_PACKAGES_RENEW);
            let newest = (self.device)
                .newest_set_is(reference, since, self.out.clock.now)
                .unwrap_or(false);
            if newest && *left >= KEY_PACKAGES_LOW {
                return self.newest_set_held();
            }
            if let Some(p) = self.key_packages() {
                self.request(Pending::Publish, Request::PublishKeyPackages(p));
            }
        }
    }

    /// The server holds this device's newest set of key packages. A device
    /// can wait for a place in a group without end, while others claim its
    /// packages and so make it publish more: [`SETS_KEPT_WAITING`] and
    /// [`SETS_KEPT_FOR`] bound what it keeps even then.
    pub(crate) fn newest_set_held(&mut self) {
        self.session
            .set_packages_dated(self.device.newest_set_dates(self.out.clock.now));
        self.session.set_old_packages(true);
        self.forget_packages(SETS_KEPT_WAITING);
        self.forget_old_packages();
    }

    /// Deletes the secrets of key packages no welcome should need any more,
    /// as every save writes them all.
    ///
    /// Earlier sets are kept a while because a member may have claimed a
    /// package just before the server replaced it, and welcomes made while
    /// this device was away are opened after it publishes. So the newest
    /// [`SETS_KEPT`] stay, and older ones go only once the server holds the
    /// newest set and this device is in step in every channel it reads.
    pub(super) fn forget_old_packages(&mut self) {
        let in_step = |&id: &Id| self.messages.ready(id);
        if self.session.old_packages() && self.text_channel_ids().iter().all(in_step) {
            self.session.set_old_packages(false);
            self.forget_packages(SETS_KEPT);
        }
    }

    fn forget_packages(&mut self, sets: usize) {
        let since = self.out.clock.now.saturating_sub(SETS_KEPT_FOR);
        match self.device.forget_packages(sets, since, self.out.clock.now) {
            Ok(0) => {}
            Ok(_) => self.keep(Keep::Soon),
            Err(e) => self.fail(
                None,
                format!("Old encryption keys couldn't be deleted ({e})."),
            ),
        }
    }

    /// The log's record of this account lists this device.
    pub fn log_lists_this_device(&self) -> bool {
        self.seen().lists_this_device()
    }

    /// Sets the profile key sent with each text from now on: 32 bytes, or
    /// empty to send none.
    pub fn set_profile_key(&mut self, key: Vec<u8>) {
        if key.is_empty() || key.len() == 32 {
            self.session.set_profile_key(key);
        }
    }

    /// Sets what this person is called here: it stands sealed in the entry by
    /// which they join or found, or is written again where nobody can read it.
    /// A name that stands is changed by [`Change::SetNickname`]. Of a longer
    /// one the end is left out.
    pub fn set_own_name(&mut self, name: &str) {
        let name = name.chars().take(core_names::MAX_OWN_NAME).collect();
        self.session.set_own_name(Some(name));
    }

    /// The account's `secrets` now, as one of its devices renewed them. Where
    /// they make keys of names that this device lacked, it has these then.
    pub fn set_secrets(&mut self, secrets: Secrets, now_ms: u64) {
        self.set_time(now_ms);
        if secrets.newest().number() <= self.keys.secrets.newest().number() {
            return;
        }
        self.keys.secrets = secrets;
        self.names.look_again();
        self.learn_names_keys();
        self.out.keep(Keep::State);
        self.pump();
    }
}
