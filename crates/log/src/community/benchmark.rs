//! How long a log takes to replay.

use super::*;

/// Times replaying a log the size of a year in a community of the target
/// size: `members` members with three devices each joining (an invite and
/// a join each) while 200 channels are made among them, 50 roles, 100
/// channel permission changes, and role changes up to `entries` entries
/// in all. Beyond the first year's 4,000 a usual mix follows: people who
/// come and go again, new devices, time-outs, topics and roles. It times
/// the replay alone, and the replay as a joining device does it, tracking
/// each channel's readers and what each entry changed in them, from the
/// start, from a joining device's listing, and from the head (a restored
/// device).
#[doc(hidden)]
pub fn benchmark_replay(
    members: usize,
    entries: usize,
    now_ms: &dyn Fn() -> f64,
) -> Result<ReplayBenchmark, EntryError> {
    let started = now_ms();
    let BenchmarkLog {
        log,
        state,
        owner,
        newcomer,
        newcomer_device,
        ..
    } = benchmark_log(members, entries)?;
    let device_of = |identity: &SigningKey| {
        state.members[&identity.public()]
            .identity
            .document()
            .devices[0]
            .device_key
    };
    let owner_device = device_of(&owner);
    let newcomer_device = newcomer_device.public();
    let build_ms = now_ms() - started;
    let started = now_ms();
    let replayed = Community::replay(&log).map_err(|(_, e)| e)?;
    let replay_ms = now_ms() - started;
    assert_eq!(replayed.head_hash, state.head_hash, "the replay diverged");
    let track = |tracker: crate::encryption::ReaderTracker| {
        let mut tracker = tracker;
        let started = now_ms();
        let (mut tracked, _) = Community::found(&log[0])?;
        tracker.observe(&tracked, &Effect::AccessChanged, &|_| None);
        for entry in &log[1..] {
            let applied = tracked.apply(entry)?;
            tracker.observe(&tracked, &applied.effect, &|_| None);
        }
        Ok::<_, EntryError>((now_ms() - started, tracker))
    };
    let with_history = crate::encryption::ReaderTracker::with_history;
    let (tracked_ms, tracker) = track(with_history())?;
    let (joined_ms, joined) =
        track(with_history().waiting_for(newcomer.public(), newcomer_device, 0))?;
    let (restored_ms, restored) =
        track(with_history().waiting_for(owner.public(), owner_device, state.head_sequence))?;
    assert_eq!(
        joined.readers, tracker.readers,
        "the joining device differs"
    );
    assert_eq!(
        restored.readers, tracker.readers,
        "the restored device differs"
    );
    let devices = tracker.readers.values().map(|r| r.devices.len()).max();
    Ok(ReplayBenchmark {
        entries: log.len(),
        members: replayed.members.len(),
        devices: devices.unwrap_or(0),
        build_ms,
        replay_ms,
        tracked_ms,
        joined_ms,
        restored_ms,
    })
}

/// The log [`benchmark_replay`] replays, with the keys of the person who
/// joins at its end, for an engine to replay it as that person's device.
#[doc(hidden)]
pub struct BenchmarkLog {
    pub log: Vec<Signed>,
    pub state: Community,
    pub owner: SigningKey,
    pub newcomer: SigningKey,
    pub newcomer_device: SigningKey,
    /// The newcomer's document, as it joined, and its device's certificate.
    pub newcomer_document: Signed,
    pub newcomer_certificate: Signed,
}

/// The device that signs for `person` in a log made up to be measured or
/// tested, its key found from theirs.
#[doc(hidden)]
pub fn first_device(person: &SigningKey) -> SigningKey {
    let seed = Sha256::digest(person.public().as_bytes());
    SigningKey::from_seed(&seed.into())
}

#[doc(hidden)]
pub fn benchmark_log(members: usize, entries: usize) -> Result<BenchmarkLog, EntryError> {
    use moose_identity::address::Address;
    use moose_identity::identity::{
        DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
    };
    const DEVICES: usize = 3;
    const CHANNELS: usize = 200;
    const FIRST_YEAR: usize = 4_000;
    let document_by =
        |key: &SigningKey, recovery: pb::RecoveryPublic, version: u64, devices: Vec<Signed>| {
            sign_document(
                key,
                &DocumentContent {
                    recovery,
                    address: Address::parse("someone@home.example").expect("a valid address"),
                    display_name: "Someone".into(),
                    devices,
                    revoked: vec![],
                    version,
                },
            )
        };
    let document_listing = |key: &SigningKey, devices: Vec<Signed>| {
        document_by(key, RecoveryKey::generate().public(), 1, devices)
    };
    let certificates = |key: &SigningKey, count: usize| {
        let certificate = |n: usize| {
            let device = match n {
                0 => first_device(key),
                _ => SigningKey::generate(),
            };
            issue_device_certificate(key, device.public(), "Device", n as u64)
        };
        (0..count).map(certificate).collect::<Vec<_>>()
    };
    let document = |key: &SigningKey| document_listing(key, certificates(key, DEVICES));
    let owner = SigningKey::generate();
    let owner_signs = first_device(&owner);
    let first = sign_entry(
        Signer {
            account: owner.public(),
            device: &owner_signs,
        },
        0,
        None,
        1_000,
        PbChange::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Friends".into(),
            owner_document: Some(document(&owner)),
            kind: pb::SpaceKind::Community as i32,
        }),
    );
    let (mut state, _) = Community::found(&first)?;
    let mut log = vec![first];
    let mut add = |state: &mut Community, author: &SigningKey, change: PbChange| {
        let signed = sign_entry(
            Signer {
                account: author.public(),
                device: &first_device(author),
            },
            state.head_sequence + 1,
            Some(state.head_hash),
            1_000 + 10 * log.len() as u64,
            change,
        );
        let applied = state.apply(&signed);
        log.push(signed);
        applied.map(|_| state.head_sequence)
    };
    let invite = |person: &SigningKey| {
        PbChange::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(&person.public().to_vec()).to_vec(),
            ..Default::default()
        })
    };
    let join = |person: &SigningKey, document: Signed| {
        PbChange::Join(pb::Join {
            invite_code: person.public().to_vec(),
            identity_document: Some(document),
            ..Default::default()
        })
    };
    let mut roles = Vec::with_capacity(50);
    for n in 0..50 {
        let role = PbChange::CreateRole(pb::CreateRole {
            name: format!("role-{n}"),
            permissions: Permissions::SEND_MESSAGES.0,
            ..Default::default()
        });
        roles.push(add(&mut state, &owner, role)?);
    }
    // Members join over the year while channels are made among them.
    let every = (members / CHANNELS).max(1);
    let mut people = Vec::with_capacity(members);
    let mut channels = Vec::with_capacity(CHANNELS);
    for n in 0..members.max(CHANNELS * every) {
        if n % every == 0 && channels.len() < CHANNELS {
            let channel = PbChange::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Text as i32,
                name: format!("channel-{}", channels.len()),
                ..Default::default()
            });
            channels.push(add(&mut state, &owner, channel)?);
        }
        if n >= members {
            continue;
        }
        let person = SigningKey::generate();
        add(&mut state, &owner, invite(&person))?;
        add(&mut state, &person, join(&person, document(&person)))?;
        people.push(person);
    }
    for n in 0..100 {
        let overwrite = PbChange::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(
                channels[n % channels.len()],
            )),
            subject: Some(pb::set_overwrite::Subject::Role(roles[n % roles.len()])),
            allow: 0,
            deny: Permissions::VIEW_CHANNEL.0,
        });
        add(&mut state, &owner, overwrite)?;
    }
    let mut n = 0;
    while (state.head_sequence as usize) + 1 < entries && !people.is_empty() {
        let member = &people[n % people.len()];
        let change = PbChange::SetMemberRoles(pb::SetMemberRoles {
            member: member.public().to_vec(),
            // Each pass over the members gives each another pair.
            roles: {
                let a = n + n / people.len();
                vec![roles[a % roles.len()], roles[(a + 7) % roles.len()]]
            },
        });
        add(&mut state, &owner, change)?;
        n += 1;
        if state.head_sequence as usize >= FIRST_YEAR {
            break;
        }
    }
    let mut guest = SigningKey::generate();
    for n in 0..entries.saturating_sub(state.head_sequence as usize + 1) {
        // Another person each round of ten.
        let person = &people[n / 10 % people.len()];
        let (author, change) = match n % 10 {
            0 => {
                guest = SigningKey::generate();
                (&owner, invite(&guest))
            }
            1 => (&guest, join(&guest, document(&guest))),
            2 => (&guest, PbChange::Leave(pb::Leave {})),
            3 => {
                let known = state.members[&person.public()].identity.document();
                let version = known.version + 1;
                let recovery = pb::RecoveryPublic {
                    sign_key: known.recovery.sign_key.to_vec(),
                    seal_key: known.recovery.seal_key.to_vec(),
                };
                let devices = certificates(person, DEVICES);
                let document = document_by(person, recovery, version, devices);
                let document = Some(document);
                (
                    person,
                    PbChange::UpdateIdentity(pb::UpdateIdentity { document }),
                )
            }
            4 => {
                let timeout = pb::Timeout {
                    member: person.public().to_vec(),
                    until: state.head_time + 600,
                    ..Default::default()
                };
                (&owner, PbChange::Timeout(timeout))
            }
            5 => {
                let topic = pb::EditChannel {
                    channel: channels[n / 10 % channels.len()],
                    topic: Some(format!("What {n} is about")),
                    ..Default::default()
                };
                (&owner, PbChange::EditChannel(topic))
            }
            _ => {
                let other = n + 1 + n / 50 % (roles.len() - 1);
                let given = pb::SetMemberRoles {
                    member: people[n % people.len()].public().to_vec(),
                    roles: vec![roles[n % roles.len()], roles[other % roles.len()]],
                };
                (&owner, PbChange::SetMemberRoles(given))
            }
        };
        add(&mut state, author, change)?;
    }
    // And one more person joins at the end, with one device.
    let newcomer = SigningKey::generate();
    let newcomer_device = first_device(&newcomer);
    let newcomer_certificate =
        issue_device_certificate(&newcomer, newcomer_device.public(), "Laptop", 0);
    let newcomer_document = document_listing(&newcomer, vec![newcomer_certificate.clone()]);
    add(&mut state, &owner, invite(&newcomer))?;
    add(
        &mut state,
        &newcomer,
        join(&newcomer, newcomer_document.clone()),
    )?;
    Ok(BenchmarkLog {
        log,
        state,
        owner,
        newcomer,
        newcomer_device,
        newcomer_document,
        newcomer_certificate,
    })
}

#[doc(hidden)]
#[derive(Debug)]
pub struct ReplayBenchmark {
    pub entries: usize,
    /// Members in the replayed state, the owner included.
    pub members: usize,
    /// The most devices any channel's readers hold at the end.
    pub devices: usize,
    pub build_ms: f64,
    /// Replaying the whole log from its founding entry.
    pub replay_ms: f64,
    /// The same, tracking each channel's readers from the start, as a
    /// device listed from the start does with no saved state.
    pub tracked_ms: f64,
    /// The same as a device that joins at the end does: it tracks readers
    /// only from the entry that lists it.
    pub joined_ms: f64,
    /// The same as a restored device whose groups all stand at the head
    /// does.
    pub restored_ms: f64,
}
