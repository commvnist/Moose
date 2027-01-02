use moose_log::permissions::Permissions;
use moose_proto::Message;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::set_overwrite::{Subject, Target};
use moose_proto::v1::{self as pb, Signed};

use super::Seeds;
use crate::log::{
    self, COMMUNITY, GROUP, PROVEN_CODE, SHOWN_CODE, SPLIT, bot_card, failover, ids, input, join,
};
use crate::people::{BOT, JOINER, SPARE, people, unsigned};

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

fn message<M: Message>(message: M) -> Signed {
    unsigned(&message)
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
                // Signed sending until a time gone by.
                owner(Change::EditChannel(pb::EditChannel {
                    channel: next + 1,
                    signed_until: Some(1),
                    ..Default::default()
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
                owner(Change::CreateWebhook(pb::CreateWebhook {
                    channel: i.general,
                    name: "Builds".into(),
                    token_hash: vec![1; 32],
                    relay_bot: id(BOT),
                })),
                owner(Change::RotateWebhook(pb::RotateWebhook {
                    webhook: i.webhook,
                    token_hash: vec![2; 32],
                })),
                owner(Change::DeleteWebhook(pb::DeleteWebhook {
                    webhook: i.webhook,
                })),
                owner(Change::RemoveBot(pb::RemoveBot { bot: id(BOT) })),
                owner(Change::AddBot(pb::AddBot {
                    card: Some(bot_card(vec![])),
                    grants: vec![],
                })),
            ],
        ),
    ];
    let rotated = pb::IdentityDocument {
        identity_key: id(SPARE),
        devices: vec![people()[SPARE].certificate()],
        ..people()[3].document(2)
    };
    out.push((
        "rotation",
        COMMUNITY,
        vec![
            (
                3,
                1,
                Change::UpdateIdentity(pb::UpdateIdentity {
                    document: Some(message(pb::IdentityDocument {
                        devices: vec![],
                        revoked_devices: vec![people()[3].device.public().to_vec()],
                        ..people()[3].document(2)
                    })),
                }),
            ),
            (
                SPARE,
                1,
                Change::RotateIdentity(pb::RotateIdentity {
                    statement: Some(message(pb::RotationStatement {
                        old_identity_key: id(3),
                        new_identity_key: id(SPARE),
                        issued_at: 5,
                    })),
                    new_document: Some(message(rotated)),
                }),
            ),
        ],
    ));
    out.push((
        "dispute",
        COMMUNITY,
        [SPARE, SPARE + 1]
            .into_iter()
            .map(|new| {
                let document = pb::IdentityDocument {
                    identity_key: id(new),
                    devices: vec![people()[new].certificate()],
                    ..people()[3].document(2)
                };
                (
                    new,
                    1,
                    Change::RotateIdentity(pb::RotateIdentity {
                        statement: Some(message(pb::RotationStatement {
                            old_identity_key: id(3),
                            new_identity_key: id(new),
                            issued_at: 5,
                        })),
                        new_document: Some(message(document)),
                    }),
                )
            })
            .collect(),
    ));
    let recovery_change = message(pb::RecoveryChange {
        identity_key: id(2),
        new_recovery: Some(people()[2].next_recovery.public()),
        issued_at: 9,
    });
    out.push((
        "recovery",
        COMMUNITY,
        vec![
            (
                2,
                1,
                Change::ChangeRecovery(pb::ChangeRecovery {
                    statement: Some(recovery_change.clone()),
                }),
            ),
            (
                2,
                1,
                Change::UpdateIdentity(pb::UpdateIdentity {
                    document: Some(message(pb::IdentityDocument {
                        recovery: Some(people()[2].next_recovery.public()),
                        recovery_changes: vec![recovery_change],
                        ..people()[2].document(2)
                    })),
                }),
            ),
        ],
    ));
    out.push((
        "hand-over",
        COMMUNITY,
        vec![
            owner(Change::SetCommunity(pb::SetCommunity {
                offer_to: Some(id(2)),
                offer_order: Some(Signed::default()),
                ..Default::default()
            })),
            (2, 1, Change::TakeOver(pb::TakeOver { from: id(0) })),
        ],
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
    let replicas = |add: &[&str], remove: &[&str], homes: pb::ReplicaHomes| {
        Change::ReplicaSet(pb::ReplicaSet {
            add: add.iter().map(|d| d.to_string()).collect(),
            remove: remove.iter().map(|d| d.to_string()).collect(),
            homes: homes as i32,
        })
    };
    let group = &log::start(GROUP).state;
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
            (
                2,
                1,
                replicas(&["third.example"], &[], pb::ReplicaHomes::Off),
            ),
            (
                2,
                1,
                replicas(&[], &["third.example"], pb::ReplicaHomes::On),
            ),
            (
                3,
                1,
                Change::HubMove(pb::HubMove {
                    space: 4,
                    to_domain: "third.example".into(),
                    reason: pb::MoveReason::Placement as i32,
                    base_sequence: group.head_sequence + 3,
                    reachability: vec![],
                }),
            ),
            (0, 1, Change::Leave(pb::Leave {})),
        ],
    ));
    let at = group.head_time + 4_000;
    out.push((
        "failover",
        GROUP,
        vec![(1, 4, failover(group, &[1, 2], at))],
    ));
    let lost = |author: usize, change: Change| {
        unsigned(&pb::CommunityEntry {
            author: id(author),
            created_at: group.head_time + 60,
            change: Some(change),
            ..Default::default()
        })
    };
    out.push((
        "lost-branch",
        SPLIT,
        vec![
            (
                1,
                1,
                Change::LostBranch(pb::LostBranch {
                    entries: vec![
                        lost(
                            0,
                            overwrite(
                                Target::Channel(*group.channels.keys().next().expect("one")),
                                Subject::Role(0),
                                Permissions::NONE,
                                Permissions::SEND_MESSAGES,
                            ),
                        ),
                        lost(3, Change::Leave(pb::Leave {})),
                    ],
                }),
            ),
            (
                2,
                1,
                Change::LostBranch(pb::LostBranch {
                    entries: vec![lost(0, Change::Leave(pb::Leave {}))],
                }),
            ),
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
    let naming = log::naming(
        COMMUNITY,
        &[
            (0, 1, named("Moose"), None),
            (0, 1, kicked, step(1, &[0])),
            (1, 1, named("Elk"), step(2, &[1])),
            (1, 1, named("Deer"), step(3, &[2, 0])),
        ],
    );
    let inputs = out.into_iter();
    inputs
        .map(|(name, which, changes)| (name, input(which, &changes)))
        .chain([("names-keys", naming)])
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
