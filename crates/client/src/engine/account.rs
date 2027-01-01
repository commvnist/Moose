//! This device and its account in the community: founding and joining,
//! key packages, the account's document, the hub and what moving needs.

use crate::*;

impl Engine {
    // -- Placement ------------------------------------------------------------

    /// Whether this device is due to share its round trips at `now_ms`:
    /// it hasn't in the hour before.
    pub fn measure_due(&self, now_ms: u64) -> bool {
        self.presence
            .measured
            .due(&self.device.device_key(), now_ms / 1000)
    }

    /// Shares this device's round trips to the hub and the servers the
    /// conversation may move to (`(domain, ms)`), measured at `now_ms`,
    /// with its members, inside the group of its first text channel this
    /// identity may view; keeps them as the others will. Does nothing
    /// unless due, or with no such channel.
    pub fn measure(&mut self, round_trips: &[(String, u32)], now_ms: u64) {
        let device = self.device.device_key();
        let at = now_ms / 1000;
        let Some(&channel) = self.text_channel_ids().first() else {
            return;
        };
        if !self.presence.measured.due(&device, at) {
            return;
        }
        self.set_time(now_ms);
        let m = pb::Measurements {
            at,
            round_trips: round_trips
                .iter()
                .map(|(domain, ms)| pb::RoundTrip {
                    domain: domain.clone(),
                    ms: *ms,
                })
                .collect(),
            activity_weight: self.presence.measured.weight(&device, at),
        };
        if !self
            .presence
            .measured
            .take(device, &m, at, self.out.clock.now)
        {
            return;
        }
        let content = pb::Content {
            kind: Some(pb::content::Kind::Measurements(m)),
        };
        self.messages.channels.entry(channel).or_default();
        self.outbox
            .queues
            .entry(channel)
            .or_default()
            .push_back(Outgoing::Control(content));
        self.sync_channel(channel);
        self.pump();
    }

    /// What placement weighs for this conversation: its hub now, the
    /// `candidates` given (by domain; any not a domain is passed over),
    /// what the members shared and when it last moved.
    fn placing<T>(
        &self,
        candidates: &[String],
        then: impl FnOnce(&moose_core::placement::Placement) -> T,
    ) -> Option<T> {
        let hub = moose_core::address::Host::parse(self.hub_name()).ok()?;
        let candidates: Vec<_> = candidates
            .iter()
            .filter_map(|c| moose_core::address::Host::parse(c).ok())
            .collect();
        let last_moved_at = self
            .replay
            .community
            .as_ref()?
            .hub_moved_at
            .and_then(|sequence| self.replay.log.get(usize::try_from(sequence).ok()?))
            .and_then(decode_entry)
            .map(|entry| entry.created_at);
        Some(then(&moose_core::placement::Placement {
            hub: &hub,
            candidates: &candidates,
            measurements: self.presence.measured.list(),
            last_moved_at,
        }))
    }

    /// The `candidates` that have scored better than the hub by the
    /// margin for the last 24 hours at `now_ms`, whose load cards
    /// [`Engine::hub_choice`] weighs.
    pub fn hub_contenders(&self, candidates: &[String], now_ms: u64) -> Vec<String> {
        self.placing(candidates, |p| p.contenders(now_ms / 1000))
            .unwrap_or_default()
            .into_iter()
            .map(|h| h.to_string())
            .collect()
    }

    /// The server this device should move the conversation to at `now_ms`,
    /// by `loads` (each contender's verified load card), if it is this
    /// device's turn to sign the move: then ask that server for a copy
    /// ([`Engine::ask_move`]) and sign it with reason `Placement`.
    pub fn hub_choice(
        &self,
        candidates: &[String],
        loads: &[(String, moose_core::placement::Load)],
        now_ms: u64,
    ) -> Option<String> {
        let now = now_ms / 1000;
        let me = self.device.device_key();
        if moose_core::placement::signer(self.presence.measured.list(), now) != Some(me) {
            return None;
        }
        let loads = loads
            .iter()
            .filter_map(|(d, l)| Some((moose_core::address::Host::parse(d).ok()?, *l)))
            .collect();
        self.placing(candidates, |p| p.choose(&loads, now))
            .flatten()
            .map(|h| h.to_string())
    }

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
    /// vouched for it: what a key change hands to the engine of this
    /// browser's new device with [`Engine::inherit_keys`], so history it
    /// could read stays readable. Secret: the caller sends it nowhere.
    pub fn epoch_keys(&self) -> BTreeMap<Id, Vec<HeldKey>> {
        let mut all: BTreeMap<Id, Vec<HeldKey>> = BTreeMap::new();
        for (&channel, ch) in &self.groups.channels {
            if !ch.kept_keys.is_empty() {
                all.entry(channel)
                    .or_default()
                    .extend(ch.kept_keys.iter().cloned());
            }
        }
        for group in self.groups.slots.values().filter_map(|s| s.group.as_ref()) {
            for channel in group.channels() {
                let keys = group.channel_keys(channel);
                if !keys.is_empty() {
                    all.entry(channel).or_default().extend(keys);
                }
            }
        }
        all
    }

    /// Keeps `keys` (from [`Engine::epoch_keys`] of this browser's engine
    /// under the account's previous keys) for channels no group this
    /// engine holds carries yet: once a member adds this device, or it
    /// starts the group as the channel's only reader, they open the
    /// history they sealed.
    pub fn inherit_keys(&mut self, keys: BTreeMap<Id, Vec<HeldKey>>) {
        for (channel, keys) in keys {
            let carried = self
                .slot_of(channel)
                .and_then(|slot| self.groups.slots.get(&slot))
                .and_then(|s| s.group.as_ref())
                .is_some_and(|g| g.channels().contains(&channel));
            if carried {
                continue;
            }
            let ch = self.groups.channels.entry(channel).or_default();
            if ch.kept_keys.is_empty() {
                ch.inherited = true;
                // So may the messages kept under them be.
                self.messages.deletions_missed = true;
            }
            ch.kept_keys.extend(keys);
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

    /// When a join is dated: once refused, as late as the server takes it,
    /// which is no earlier than any change it holds; by this device's own
    /// clock no later than one some minutes behind the server's would say.
    fn joins_at(&self) -> u64 {
        if self.out.requests.joins_late() {
            let latest = self
                .session
                .server_clock()
                .at(self.out.clock.now)
                .saturating_add(LATEST_SECONDS);
            latest.clamp(self.out.clock.now, self.out.clock.now + 2 * LATEST_SECONDS)
        } else {
            self.out.clock.now
        }
    }

    /// Signs the Join, or the RotateIdentity, on top of the head the
    /// server gave.
    pub(crate) fn admit_at(&mut self, head: pb::Head) {
        if !matches!(
            self.session.intent(),
            Intent::Join { .. } | Intent::Rotate { .. }
        ) {
            return;
        }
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
        let change = match self.session.intent().clone() {
            // The code of an invite with a code key, as the server's head
            // says, is proven, so the log never holds it; any other is
            // shown, as apps before 0.3.0 need (they read no proof).
            Intent::Join { invite_code } if head.invite_keyed && !invite_code.is_empty() => {
                Change::Join(pb::Join {
                    code_proof: moose_core::community::invite_proof(
                        &invite_code,
                        &root,
                        &self.keys.identity.public(),
                        &previous,
                    ),
                    code_hash: moose_core::community::invite_code_hash(&invite_code).to_vec(),
                    identity_document: Some(self.keys.document.clone()),
                    ..Default::default()
                })
            }
            Intent::Join { invite_code } => Change::Join(pb::Join {
                invite_code,
                identity_document: Some(self.keys.document.clone()),
                ..Default::default()
            }),
            Intent::Rotate { statement } => Change::RotateIdentity(pb::RotateIdentity {
                statement: Some(statement),
                new_document: Some(self.keys.document.clone()),
            }),
            _ => return,
        };
        let entry = sign_entry_with(
            &self.keys.identity,
            head.sequence + 1,
            Some(previous),
            self.joins_at(),
            change,
            None,
            self.own_commitment(),
        );
        self.submit(entry, String::new());
    }

    pub(super) fn sign_founding(&self, found: Change) -> Signed {
        let commitment = self.own_commitment();
        sign_entry_with(
            &self.keys.identity,
            0,
            None,
            self.out.clock.now,
            found,
            None,
            commitment,
        )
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
            .and_then(|id| core_names::recover(&self.keys.identity, &id));
        let key = named.unwrap_or_else(|| {
            let (key, id) = core_names::new_key(&self.keys.identity);
            found.names_key_id = id.to_vec();
            key
        });
        self.offer_names_key(key);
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
        let in_step = |id| self.messages.channels.get(id).is_some_and(|ch| ch.ready);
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

    /// The log's document of this identity lists this device.
    pub fn log_lists_this_device(&self) -> bool {
        self.replay
            .community
            .as_ref()
            .and_then(|c| c.members.get(&self.identity()))
            .is_some_and(|m| {
                m.identity
                    .document()
                    .devices
                    .iter()
                    .any(|d| d.device_key == self.keys.device.public())
            })
    }

    /// The log should take this device's document: it doesn't list this
    /// device, or holds an older document of this identity.
    pub(super) fn log_needs_document(&self) -> bool {
        let logged = self
            .replay
            .community
            .as_ref()
            .and_then(|c| c.members.get(&self.identity()))
            .map(|m| m.identity.document().version);
        match logged {
            Some(version) => !self.log_lists_this_device() || version < self.document_version(),
            None => false,
        }
    }

    /// The version of this device's own document.
    pub(super) fn document_version(&self) -> u64 {
        moose_core::identity::verify_document(&self.keys.document).map_or(0, |d| d.version)
    }

    /// Sets the profile key sent with each text from now on: 32 bytes, or
    /// empty to send none.
    pub fn set_profile_key(&mut self, key: Vec<u8>) {
        if key.is_empty() || key.len() == 32 {
            self.session.set_profile_key(key);
        }
    }

    /// Takes a newer document of this identity, one the app stored at the
    /// home or read from it: sends it for the server to push to everyone
    /// who shares a space with this identity, and carries it into the log
    /// once caught up. An older or foreign document, or one that no longer
    /// lists this device, is ignored.
    pub fn set_document(&mut self, document: Signed, now_ms: u64) {
        self.set_time(now_ms);
        let newer = moose_core::identity::verify_document(&document).is_ok_and(|d| {
            d.identity_key == self.keys.identity.public()
                && d.version > self.document_version()
                && !moose_core::identity::version_leaps(d.version, self.out.clock.now)
                && d.device(&self.keys.device.public()).is_ok()
        });
        if !newer {
            return;
        }
        self.keys.document = document.clone();
        if self.keys.renew_certificate() {
            let certificate = &self.keys.certificate;
            // Of this device, or `renew_certificate` had left it.
            let _ = self.device.set_certificate(certificate.clone());
            // The key packages the server holds show the one before.
            self.clear_published();
            self.session.set_packages_dated(None);
            self.clear_offered();
        }
        // A queued entry carries the newest document, not the one it was
        // queued with.
        for asked in self.changes_mut() {
            if let Change::UpdateIdentity(u) = &mut asked.change {
                u.document = Some(document.clone());
            }
        }
        if self.signed_in() {
            self.request(
                Pending::PublishIdentity,
                Request::PublishIdentity(pb::PublishIdentity {
                    identity_document: Some(document),
                }),
            );
            if self.member() {
                self.caught_up();
            }
        }
        self.pump();
    }

    pub(super) fn queued_identity_update(&self) -> bool {
        self.changes()
            .iter()
            .any(|a| matches!(a.change, Change::UpdateIdentity(_)))
    }

    /// Raises [`Event::OwnDocument`] for an applied entry carrying a newer
    /// document of this identity than this device's, which another of its
    /// devices put in the log (a device added, say), once per version; and
    /// for one at this device's own version that differs from its own (two
    /// devices changed it apart, as a move and a removal at an old home),
    /// once per such document, for the app to merge by the tie rule.
    pub(super) fn offer_logged_document(&mut self, entry: &pb::CommunityEntry) {
        let Some(Change::UpdateIdentity(u)) = &entry.change else {
            return;
        };
        if let Some(document) = u.document.clone() {
            self.offer_document(document);
        }
    }

    /// [`Self::offer_logged_document`], for a document from anywhere.
    pub(crate) fn offer_document(&mut self, document: Signed) {
        let Ok(d) = moose_core::identity::verify_document(&document) else {
            return;
        };
        if d.identity_key != self.keys.identity.public() {
            return;
        }
        let own = self.document_version();
        if d.version > own && d.version > self.session.offered_version() {
            self.session.set_offered_version(d.version);
            self.out.tell(Event::OwnDocument { document });
        } else if d.version == own
            && document != self.keys.document
            && self.session.offered_fork() != Some(d.digest)
        {
            self.session.set_offered_fork(Some(d.digest));
            self.out.tell(Event::OwnDocument { document });
        }
    }
}
