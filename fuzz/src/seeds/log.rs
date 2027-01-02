use moose_crypto::keys::SigningKey;
use moose_log::permissions::Permissions;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::set_overwrite::{Subject, Target};
use moose_proto::v1::{self as pb, AccountStep, DeviceKind};

use super::Seeds;
use crate::log::{self, COMMUNITY, GROUP, PROVEN_CODE, SHOWN_CODE, bot_card, ids, input, join};
use crate::people::{BOT, JOINER, SPARE, adding, people, traces, unsigned, way};

fn id(n: usize) -> Vec<u8> {
    people()[n].id()
}

/// A change by the owner, a little after the one before.
fn owner(change: Change) -> (usize, usize, Change) {
    (0, 1, change)
}

fn overwrite(target: Target, subject: Subject, allow: Permissions, deny: Permissions) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(target),
        subject: Some(subject),
        allow: allow.0,
        deny: deny.0,
    })
}

fn roles(member: usize, roles: &[u64]) -> Change {
    Change::SetMemberRoles(pb::SetMemberRoles {
        member: id(member),
        roles: roles.to_vec(),
    })
}

/// The steps of a person's account that an entry brings.
fn steps(who: usize, steps: &[AccountStep]) -> Change {
    Change::Account(pb::Account {
        account: id(who),
        steps: steps.iter().map(unsigned).collect(),
    })
}

/// How the accounts of members go on.
fn accounts() -> Seeds {
    let (me, spare) = (&people()[3], &people()[SPARE].device);
    let named = |by, name: &str| AccountStep {
        display_name: name.into(),
        ..me.next_step(by)
    };
    let adds = AccountStep {
        add: vec![adding(&spare.public(), DeviceKind::Browser)],
        ..me.next_step(&me.device)
    };
    let renewal = |who: usize, way_: &SigningKey| AccountStep {
        approver: way_.public().to_vec(),
        password: Some(way(&people()[who].next_password.public())),
        secrets: Some(traces(&people()[who + 1].secrets, 9)),
        ..people()[who].next_step(&people()[who].device)
    };
    let removal = AccountStep {
        remove: vec![spare.public().to_vec()],
        ..renewal(3, &me.password)
    };
    let leaves = AccountStep {
        remove: vec![spare.public().to_vec()],
        ..me.next_step(spare)
    };
    let first = pb::Account {
        account: me.id(),
        steps: me.steps(),
    };
    // From the first step on, where the log's chain goes another way.
    let parts = Change::Account(pb::Account {
        steps: [
            first.steps,
            vec![unsigned(&AccountStep {
                remove: vec![],
                ..removal.clone()
            })],
        ]
        .concat(),
        ..first
    });
    let recovery = AccountStep {
        recovery: Some(way(&people()[0].next_recovery.signing_key().public())),
        ..renewal(0, &people()[0].recovery.signing_key())
    };
    let offers = Change::SetCommunity(pb::SetCommunity {
        offer_to: Some(id(2)),
        ..Default::default()
    });
    let by = |who: usize, device: &SigningKey, change: Change| {
        let entry = pb::CommunityEntry {
            device: device.public().to_vec(),
            change: Some(change),
            ..Default::default()
        };
        (who, 1, entry)
    };
    let own = |change| by(3, &me.device, change);
    let invites = Change::CreateInvite(pb::CreateInvite {
        code_hash: vec![8; 32],
        ..Default::default()
    });
    let owner = &people()[0].device;
    // Approved by somebody else's password.
    let unapproved = pb::CommunityEntry {
        device: owner.public().to_vec(),
        approver: people()[2].password.public().to_vec(),
        change: Some(offers.clone()),
        ..Default::default()
    };
    vec![
        (
            "a device added",
            log::saying(
                COMMUNITY,
                &[
                    // The new device signs the entry that lists it.
                    by(
                        3,
                        spare,
                        steps(3, &[named(&me.device, "Else"), adds.clone()]),
                    ),
                    by(3, spare, invites),
                    // Anybody may bring a member's steps.
                    by(0, owner, steps(3, &[named(spare, "More")])),
                    own(steps(3, &[leaves])),
                ],
            ),
        ),
        (
            "a device taken off",
            log::saying(
                COMMUNITY,
                &[
                    own(steps(3, &[adds])),
                    own(steps(3, &[removal])),
                    own(Change::Leave(pb::Leave {})),
                ],
            ),
        ),
        (
            "a renewal wins",
            log::saying(
                COMMUNITY,
                &[
                    own(steps(3, &[named(&me.device, "Else")])),
                    by(0, owner, parts),
                ],
            ),
        ),
        (
            "a new recovery key",
            log::saying(
                COMMUNITY,
                &[
                    by(0, owner, steps(0, &[recovery])),
                    by(0, owner, offers.clone()),
                ],
            ),
        ),
        (
            "hand-over",
            log::saying(
                COMMUNITY,
                &[
                    by(0, owner, offers),
                    by(
                        2,
                        &people()[2].device,
                        Change::TakeOver(pb::TakeOver { from: id(0) }),
                    ),
                ],
            ),
        ),
        (
            "a deputy",
            log::saying(
                COMMUNITY,
                &[
                    by(0, owner, Change::Deputy(pb::NameDeputy { member: id(2) })),
                    by(2, &people()[2].device, Change::NewBeginning(beginning())),
                ],
            ),
        ),
        (
            "no second signature",
            log::saying(
                COMMUNITY,
                &[
                    (0, 1, unapproved),
                    by(0, owner, Change::Deputy(pb::NameDeputy { member: id(2) })),
                ],
            ),
        ),
    ]
}

fn beginning() -> pb::NewBeginning {
    pb::NewBeginning {
        replaces_sequence: 2,
        replaces_hash: vec![7; 32],
        parted_sequence: 1,
        known_after: 1,
        known: vec![7; 32],
        owner_since: None,
    }
}

/// A name, the log it starts from, and who changes what how much later.
type Case = (&'static str, u8, Vec<(usize, usize, Change)>);

pub fn entries() -> Seeds {
    let i = ids();
    let community = &log::start(COMMUNITY).state;
    let next = community.head_sequence + 1;
    let view = Permissions::VIEW_CHANNEL;
    let mut out: Vec<Case> = vec![
        (
            "settings",
            COMMUNITY,
            vec![
                owner(Change::SetCommunity(pb::SetCommunity {
                    message_timer_seconds: Some(86_400),
                    ..Default::default()
                })),
                owner(Change::SetCommunity(pb::SetCommunity {
                    name: Some("Moose".into()),
                    icon: Some(vec![7; 32]),
                    join_policy: Some(pb::JoinPolicy::Open as i32),
                    retention_days: Some(30),
                    verification_level: Some(pb::VerificationLevel::Approval as i32),
                    automod: Some(pb::AutomodRules {
                        rules: vec![
                            pb::AutomodRule {
                                name: "words".into(),
                                trigger: Some(pb::automod_rule::Trigger::Keywords(pb::Keywords {
                                    terms: vec!["spam*".into()],
                                    allow: vec!["spamalot".into()],
                                })),
                                exempt_roles: vec![i.helpers],
                                exempt_channels: vec![i.general],
                            },
                            pb::AutomodRule {
                                name: "links".into(),
                                trigger: Some(pb::automod_rule::Trigger::Links(pb::Links {
                                    allowed_domains: vec!["home.example".into()],
                                })),
                                ..Default::default()
                            },
                        ],
                    }),
                    names_key_id: Some(vec![0]),
                    sealed_name: Some(vec![6; 60]),
                    ..Default::default()
                })),
                (JOINER, 2, join(JOINER, &[])),
                owner(Change::Timeout(pb::Timeout {
                    member: id(JOINER),
                    until: 1,
                    approve: true,
                    ..Default::default()
                })),
            ],
        ),
        (
            "channels",
            COMMUNITY,
            vec![
                owner(Change::CreateCategory(pb::CreateCategory {
                    name: "new".into(),
                    position: 3,
                    ..Default::default()
                })),
                owner(Change::CreateChannel(pb::CreateChannel {
                    name: "board".into(),
                    category: next,
                    topic: "What for".into(),
                    slowmode_seconds: 30,
                    forum: true,
                    ..Default::default()
                })),
                owner(Change::EditChannel(pb::EditChannel {
                    channel: next + 1,
                    name: Some("posts".into()),
                    topic: Some("".into()),
                    category: Some(i.category),
                    position: Some(-1),
                    synced_with_category: Some(false),
                    slowmode_seconds: Some(0),
                    ..Default::default()
                })),
                owner(Change::CreateChannel(pb::CreateChannel {
                    name: "downloads".into(),
                    library: true,
                    ..Default::default()
                })),
                owner(Change::EditChannel(pb::EditChannel {
                    channel: next + 1,
                    tags: Some(pb::ForumTags {
                        tags: vec![pb::ForumTag {
                            id: 1,
                            name: "bug".into(),
                            ..Default::default()
                        }],
                    }),
                    ..Default::default()
                })),
                owner(Change::EditCategory(pb::EditCategory {
                    category: next,
                    name: Some("newer".into()),
                    position: Some(1),
                    ..Default::default()
                })),
                owner(Change::DeleteCategory(pb::DeleteCategory {
                    category: i.category,
                })),
                owner(Change::DeleteChannel(pb::DeleteChannel {
                    channel: i.general,
                })),
            ],
        ),
        (
            "roles",
            COMMUNITY,
            vec![
                (
                    1,
                    1,
                    Change::CreateRole(pb::CreateRole {
                        name: "new".into(),
                        color: 0x00ff_00aa,
                        permissions: view.0,
                        hoist: true,
                        mentionable: true,
                        ..Default::default()
                    }),
                ),
                (1, 1, roles(3, &[next])),
                owner(Change::MoveRole(pb::MoveRole {
                    role: next,
                    position: 3,
                })),
                owner(Change::EditRole(pb::EditRole {
                    role: next,
                    name: Some("newer".into()),
                    color: Some(1),
                    permissions: Some(Permissions::MANAGE_ROLES.0),
                    hoist: Some(false),
                    mentionable: Some(false),
                    ..Default::default()
                })),
                owner(Change::DeleteRole(pb::DeleteRole { role: next })),
            ],
        ),
        (
            "overwrites",
            COMMUNITY,
            vec![
                (
                    1,
                    1,
                    overwrite(
                        Target::Channel(i.in_category),
                        Subject::Member(id(3)),
                        Permissions::NONE,
                        view,
                    ),
                ),
                (
                    1,
                    1,
                    overwrite(
                        Target::Channel(i.voice),
                        Subject::Role(0),
                        Permissions::NONE,
                        Permissions::SPEAK,
                    ),
                ),
                owner(overwrite(
                    Target::Category(i.hidden_category),
                    Subject::Role(i.managers),
                    view,
                    Permissions::NONE,
                )),
                owner(overwrite(
                    Target::Channel(i.hidden),
                    Subject::Role(0),
                    Permissions::NONE,
                    Permissions::NONE,
                )),
            ],
        ),
        (
            "people",
            COMMUNITY,
            vec![
                (JOINER, 1, join(JOINER, PROVEN_CODE)),
                (
                    2,
                    1,
                    Change::Timeout(pb::Timeout {
                        member: id(JOINER),
                        until: community.head_time + 5_000,
                        reason: "Calm down".into(),
                        ..Default::default()
                    }),
                ),
                (
                    2,
                    1,
                    Change::SetNickname(pb::SetNickname {
                        member: id(3),
                        nickname: "Three".into(),
                        ..Default::default()
                    }),
                ),
                (
                    2,
                    1,
                    Change::Kick(pb::Kick {
                        member: id(3),
                        reason: "Bye".into(),
                        ..Default::default()
                    }),
                ),
                (
                    2,
                    1,
                    Change::Ban(pb::Ban {
                        suspend: false,
                        member: id(JOINER),
                        reason: "Spam".into(),
                        sealed_reason: vec![4; 50],
                    }),
                ),
                (2, 1, Change::Unban(pb::Unban { member: id(JOINER) })),
                (3, 1, join(3, SHOWN_CODE)),
                (3, 1, Change::Leave(pb::Leave {})),
            ],
        ),
        (
            "invites",
            COMMUNITY,
            vec![
                (
                    3,
                    1,
                    Change::CreateInvite(pb::CreateInvite {
                        code_hash: vec![8; 32],
                        expires_at: community.head_time + 90_000,
                        max_uses: 3,
                        invitee: id(JOINER),
                        code_key: id(SPARE),
                    }),
                ),
                (
                    3,
                    1,
                    Change::RevokeInvite(pb::RevokeInvite {
                        code_hash: vec![8; 32],
                    }),
                ),
            ],
        ),
        (
            "bots",
            COMMUNITY,
            vec![
                owner(Change::EditBot(pb::EditBot {
                    bot: id(BOT),
                    grants: vec![
                        pb::ChannelGrant {
                            channel: i.general,
                            permissions: Permissions::BOT.0,
                        },
                        pb::ChannelGrant {
                            channel: i.in_category,
                            permissions: view.0,
                        },
                    ],
                    card: Some(bot_card(vec![pb::BotCommand {
                        name: "roll".into(),
                        description: "Rolls a die".into(),
                    }])),
                })),
                owner(Change::RemoveBot(pb::RemoveBot { bot: id(BOT) })),
                owner(Change::AddBot(pb::AddBot {
                    card: Some(bot_card(vec![])),
                    grants: vec![],
                })),
            ],
        ),
    ];
    out.push((
        "starting over",
        COMMUNITY,
        vec![owner(Change::NewBeginning(beginning()))],
    ));
    out.push((
        "messages",
        COMMUNITY,
        vec![(
            2,
            1,
            Change::DeleteMessage(pb::DeleteMessage {
                channel: i.general,
                message_id: 1i64.to_be_bytes().to_vec(),
            }),
        )],
    ));
    out.push((
        "group",
        GROUP,
        vec![
            (
                0,
                1,
                Change::SetCommunity(pb::SetCommunity {
                    name: Some("Us".into()),
                    ..Default::default()
                }),
            ),
            (0, 1, Change::Leave(pb::Leave {})),
        ],
    ));
    let step = |new: u8, older: &[u8]| {
        let older = older.iter().map(|&n| pb::OlderKey {
            key_id: vec![n],
            sealed: vec![],
        });
        Some(pb::NamesKeyStep {
            key_id: vec![new],
            older: older.collect(),
        })
    };
    let named = |name: &str| {
        Change::SetCommunity(pb::SetCommunity {
            name: Some(name.into()),
            names_key_id: Some(vec![0]),
            ..Default::default()
        })
    };
    let kicked = Change::Kick(pb::Kick {
        member: id(3),
        ..Default::default()
    });
    let naming = [
        (0, named("Moose"), None),
        (0, kicked, step(1, &[0])),
        (1, named("Elk"), step(2, &[1])),
        (1, named("Deer"), step(3, &[2, 0])),
    ];
    let naming = naming.map(|(who, change, names_key)| {
        let entry = pb::CommunityEntry {
            change: Some(change),
            names_key,
            ..Default::default()
        };
        (who, 1, entry)
    });
    let naming = log::saying(COMMUNITY, &naming);
    let inputs = out.into_iter();
    inputs
        .map(|(name, which, changes)| (name, input(which, &changes)))
        .chain([("names-keys", naming)])
        .chain(accounts())
        .map(|(name, bytes)| {
            for (n, result) in log::entry(&bytes).into_iter().enumerate() {
                if let Err(e) = result {
                    panic!("seed {name}: change {n} is refused: {e}");
                }
            }
            (name, bytes)
        })
        .collect()
}
