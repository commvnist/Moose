//! Permission bits and their evaluation for one member in one channel.
//!
//! The bit positions are part of the signed log's format: never renumber or
//! reuse one.

/// A set of permissions.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Permissions(pub u64);

macro_rules! permissions {
    ($($name:ident = $bit:expr, $label:expr;)*) => {
        impl Permissions {
            $(pub const $name: Permissions = Permissions(1 << $bit);)*

            /// Every defined permission.
            pub const ALL: Permissions = Permissions(0 $(| (1 << $bit))*);

            /// Each permission with the name the app shows for it.
            pub const NAMED: &'static [(Permissions, &'static str)] = &[$((Permissions::$name, $label)),*];
        }
    };
}

permissions! {
    ADMINISTRATOR = 0, "Administrator";
    MANAGE_SERVER = 1, "Manage Server";
    MANAGE_ROLES = 2, "Manage Roles";
    MANAGE_CHANNELS = 3, "Manage Channels";
    VIEW_AUDIT_LOG = 4, "View Audit Log";
    CREATE_INVITE = 5, "Create Invite";
    CHANGE_NICKNAME = 6, "Change Nickname";
    MANAGE_NICKNAMES = 7, "Manage Nicknames";
    KICK_MEMBERS = 8, "Kick Members";
    BAN_MEMBERS = 9, "Ban Members";
    TIMEOUT_MEMBERS = 10, "Timeout Members";
    VIEW_CHANNEL = 16, "View Channel";
    SEND_MESSAGES = 17, "Send Messages";
    READ_MESSAGE_HISTORY = 18, "Read Message History";
    ATTACH_FILES = 19, "Attach Files";
    EMBED_LINKS = 20, "Embed Links";
    MENTION_EVERYONE = 21, "Mention @everyone";
    MANAGE_MESSAGES = 22, "Manage Messages";
    CONNECT = 32, "Connect";
    SPEAK = 33, "Speak";
    VIDEO = 34, "Video";
    SHARE_SCREEN = 35, "Share Screen";
    MUTE_MEMBERS = 36, "Mute Members";
    DEAFEN_MEMBERS = 37, "Deafen Members";
    MOVE_MEMBERS = 38, "Move Members";
    PRIORITY_SPEAKER = 39, "Priority Speaker";
}

impl Permissions {
    pub const NONE: Permissions = Permissions(0);

    /// Permissions that apply per channel, which overwrites can change.
    pub const CHANNEL: Permissions = Permissions(
        Self::VIEW_CHANNEL.0
            | Self::SEND_MESSAGES.0
            | Self::READ_MESSAGE_HISTORY.0
            | Self::ATTACH_FILES.0
            | Self::EMBED_LINKS.0
            | Self::MENTION_EVERYONE.0
            | Self::MANAGE_MESSAGES.0
            | Self::CONNECT.0
            | Self::SPEAK.0
            | Self::VIDEO.0
            | Self::SHARE_SCREEN.0
            | Self::MUTE_MEMBERS.0
            | Self::DEAFEN_MEMBERS.0
            | Self::MOVE_MEMBERS.0
            | Self::PRIORITY_SPEAKER.0,
    );

    /// What @everyone holds in a community whose founding says nothing else
    /// (`Found.everyone`).
    pub const EVERYONE_DEFAULT: Permissions = Permissions(
        Self::VIEW_CHANNEL.0
            | Self::SEND_MESSAGES.0
            | Self::READ_MESSAGE_HISTORY.0
            | Self::ATTACH_FILES.0
            | Self::EMBED_LINKS.0
            | Self::CREATE_INVITE.0
            | Self::CHANGE_NICKNAME.0
            | Self::CONNECT.0
            | Self::SPEAK.0
            | Self::VIDEO.0
            | Self::SHARE_SCREEN.0,
    );

    /// What apps found a community with: making invites is for those whom the
    /// owner lets, as whoever invites decides who comes.
    pub const EVERYONE_FOUNDED: Permissions =
        Permissions(Self::EVERYONE_DEFAULT.0 & !Self::CREATE_INVITE.0);

    /// What a member the verification level holds back loses: anything
    /// that puts their words or picture in front of others.
    pub const UNVERIFIED_REVOKES: Permissions =
        Permissions(Self::SEND_MESSAGES.0 | Self::SPEAK.0 | Self::VIDEO.0 | Self::SHARE_SCREEN.0);

    /// What a bot may be granted in a channel: reading and posting, never
    /// moderating, voice or community-wide rights.
    pub const BOT: Permissions = Permissions(
        Self::VIEW_CHANNEL.0
            | Self::SEND_MESSAGES.0
            | Self::READ_MESSAGE_HISTORY.0
            | Self::ATTACH_FILES.0
            | Self::EMBED_LINKS.0,
    );

    /// What a timed-out member loses.
    pub const TIMEOUT_REVOKES: Permissions =
        Permissions(Self::SEND_MESSAGES.0 | Self::CONNECT.0 | Self::SPEAK.0);

    /// Keeps only the defined bits; unknown bits from a newer client are
    /// ignored rather than granted.
    pub const fn from_bits(bits: u64) -> Self {
        Permissions(bits & Self::ALL.0)
    }

    pub const fn contains(self, other: Permissions) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether any permission of `other` is in `self`.
    pub const fn intersects(self, other: Permissions) -> bool {
        self.0 & other.0 != 0
    }

    pub const fn union(self, other: Permissions) -> Self {
        Permissions(self.0 | other.0)
    }

    pub const fn minus(self, other: Permissions) -> Self {
        Permissions(self.0 & !other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::fmt::Debug for Permissions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<_> = Self::NAMED
            .iter()
            .filter(|(p, _)| self.contains(*p))
            .map(|(_, n)| *n)
            .collect();
        write!(f, "Permissions[{}]", names.join(", "))
    }
}

/// One allow/deny pair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overwrite {
    pub allow: Permissions,
    pub deny: Permissions,
}

impl Overwrite {
    fn apply(self, permissions: Permissions) -> Permissions {
        permissions.minus(self.deny).union(self.allow)
    }
}

/// The inputs to one evaluation, gathered by the caller from community
/// state.
pub struct Evaluation {
    pub is_owner: bool,
    /// @everyone's permissions.
    pub everyone: Permissions,
    /// Permissions of every role the member holds, @everyone excluded.
    pub roles: Vec<Permissions>,
    /// The @everyone overwrite of the channel (or its synced category).
    pub everyone_overwrite: Overwrite,
    /// Overwrites for roles the member holds.
    pub role_overwrites: Vec<Overwrite>,
    /// The member's own overwrite.
    pub member_overwrite: Overwrite,
    pub timed_out: bool,
    /// Held back by the community's verification level.
    pub unverified: bool,
}

/// The member's permissions at community level, before any channel.
pub fn base(is_owner: bool, everyone: Permissions, roles: &[Permissions]) -> Permissions {
    let base = roles.iter().fold(everyone, |acc, &r| acc.union(r));
    if is_owner || base.contains(Permissions::ADMINISTRATOR) {
        Permissions::ALL
    } else {
        base
    }
}

/// The member's permissions in one channel.
pub fn in_channel(e: &Evaluation) -> Permissions {
    let base = base(e.is_owner, e.everyone, &e.roles);
    if base.contains(Permissions::ADMINISTRATOR) {
        return Permissions::ALL;
    }
    let mut p = e.everyone_overwrite.apply(base);
    let roles = e
        .role_overwrites
        .iter()
        .fold(Overwrite::default(), |acc, o| Overwrite {
            allow: acc.allow.union(o.allow),
            deny: acc.deny.union(o.deny),
        });
    p = roles.apply(p);
    p = e.member_overwrite.apply(p);
    if !p.contains(Permissions::VIEW_CHANNEL) {
        p = p.minus(Permissions::CHANNEL);
    }
    if e.timed_out {
        p = p.minus(Permissions::TIMEOUT_REVOKES);
    }
    if e.unverified {
        p = p.minus(Permissions::UNVERIFIED_REVOKES);
    }
    p
}

impl std::ops::BitOr for Permissions {
    type Output = Permissions;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval() -> Evaluation {
        Evaluation {
            is_owner: false,
            everyone: Permissions::EVERYONE_DEFAULT,
            roles: vec![],
            everyone_overwrite: Overwrite::default(),
            role_overwrites: vec![],
            member_overwrite: Overwrite::default(),
            timed_out: false,
            unverified: false,
        }
    }

    #[test]
    fn owner_and_administrator_have_everything_despite_denies() {
        let deny_all = Overwrite {
            allow: Permissions::NONE,
            deny: Permissions::ALL,
        };
        let mut e = Evaluation {
            is_owner: true,
            member_overwrite: deny_all,
            ..eval()
        };
        assert_eq!(in_channel(&e), Permissions::ALL);
        e.is_owner = false;
        e.roles = vec![Permissions::ADMINISTRATOR];
        assert_eq!(in_channel(&e), Permissions::ALL);
    }

    #[test]
    fn everyone_deny_is_lifted_by_role_allow_and_member_deny_wins_last() {
        let mods = Permissions::MANAGE_MESSAGES;
        let e = Evaluation {
            roles: vec![mods],
            everyone_overwrite: Overwrite {
                allow: Permissions::NONE,
                deny: Permissions::VIEW_CHANNEL,
            },
            role_overwrites: vec![Overwrite {
                allow: Permissions::VIEW_CHANNEL,
                deny: Permissions::NONE,
            }],
            ..eval()
        };
        let p = in_channel(&e);
        assert!(p.contains(Permissions::VIEW_CHANNEL | Permissions::MANAGE_MESSAGES));
        let e = Evaluation {
            member_overwrite: Overwrite {
                allow: Permissions::NONE,
                deny: Permissions::VIEW_CHANNEL,
            },
            ..e
        };
        assert!(in_channel(&e).is_empty() || !in_channel(&e).contains(Permissions::VIEW_CHANNEL));
    }

    #[test]
    fn role_overwrites_combine_with_deny_applied_before_allow() {
        // One role denies Send, another allows it: allow wins within roles.
        let e = Evaluation {
            role_overwrites: vec![
                Overwrite {
                    allow: Permissions::NONE,
                    deny: Permissions::SEND_MESSAGES,
                },
                Overwrite {
                    allow: Permissions::SEND_MESSAGES,
                    deny: Permissions::NONE,
                },
            ],
            ..eval()
        };
        assert!(in_channel(&e).contains(Permissions::SEND_MESSAGES));
    }

    #[test]
    fn without_view_channel_no_channel_permission_remains() {
        let e = Evaluation {
            everyone_overwrite: Overwrite {
                allow: Permissions::NONE,
                deny: Permissions::VIEW_CHANNEL,
            },
            ..eval()
        };
        let p = in_channel(&e);
        assert!(!p.contains(Permissions::SEND_MESSAGES));
        assert!(!p.contains(Permissions::CONNECT));
        // Community-level permissions are untouched.
        assert!(p.contains(Permissions::CHANGE_NICKNAME));
    }

    #[test]
    fn timeout_removes_send_connect_and_speak_only() {
        let e = Evaluation {
            timed_out: true,
            ..eval()
        };
        let p = in_channel(&e);
        assert!(!p.contains(Permissions::SEND_MESSAGES));
        assert!(!p.contains(Permissions::SPEAK));
        assert!(!p.contains(Permissions::CONNECT));
        assert!(p.contains(Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY));
    }

    #[test]
    fn unknown_bits_are_dropped() {
        assert_eq!(Permissions::from_bits(1 << 63), Permissions::NONE);
    }
}
