//! A log with names keys named after someone went, a message timer, and such
//! fields that don't decode, kept as the bytes a server stores. Release
//! 0.9.2, which knows neither field, read it to the state in
//! `data/names-steps.txt`; this one must read the same members, roles and
//! channels out of it.

use std::fmt::Write as _;

use moose_core::address::Address;
use moose_core::community::{self, Community, invite_code_hash};
use moose_core::identity::{self, DocumentContent, RecoveryKey, sign_document};
use moose_core::keys::{PublicKey, Purpose, SigningKey};
use moose_core::names::{self, NamesKeys};
use moose_core::permissions::Permissions;
use moose_core::secrets::Secrets;
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed, community_entry::Change, set_overwrite as set};

const LOG: &[u8] = include_bytes!("data/names-steps.log");
const READ_BY_0_9_2: &str = include_str!("data/names-steps.txt");

/// What decides who may do what, and what the log says of each.
fn summary(c: &Community) -> String {
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let mut out = String::new();
    let mut line = |text: String| writeln!(out, "{text}").unwrap();
    line(format!("head {} {}", c.head_sequence, hex(&c.head_hash)));
    line(format!(
        "rights {} owner {}",
        c.rights,
        hex(c.owner.as_bytes())
    ));
    line(format!(
        "settings {} {:?}",
        c.retention_days, c.verification
    ));
    for (id, m) in &c.members {
        let (name, sealed) = (&m.nickname, hex(&m.sealed_nickname));
        let id = hex(id.as_bytes());
        line(format!("member {id} {:?} {name} {sealed}", m.roles));
    }
    for (id, r) in &c.roles {
        let sealed = hex(&r.sealed_name);
        line(format!(
            "role {id} {} {:x} {sealed}",
            r.name, r.permissions.0
        ));
    }
    line(format!("order {:?}", c.role_order));
    for (id, ch) in &c.channels {
        let sealed = hex(&ch.sealed_name);
        line(format!(
            "channel {id} {} {:?} {sealed}",
            ch.name, ch.category
        ));
        for viewer in c.channel_viewers(*id) {
            line(format!("  seen by {}", hex(viewer.as_bytes())));
        }
    }
    for (id, reason) in &c.bans {
        let sealed = c.sealed_ban_reasons.get(id).map(|r| hex(r));
        line(format!("ban {} {reason} {sealed:?}", hex(id.as_bytes())));
    }
    out
}

fn entries() -> Vec<Signed> {
    pb::Entries::decode(LOG).unwrap().entries
}

#[test]
fn a_log_with_names_key_steps_reads_as_the_release_before_them_reads_it() {
    let state = Community::replay(&entries()).unwrap();
    assert_eq!(summary(&state), READ_BY_0_9_2);
    assert_eq!(state.names_steps.len(), 6);
    // Its last entry removes a device.
    assert_eq!(state.rights, state.head_sequence);
}

struct Maker {
    log: Vec<Signed>,
    state: Option<Community>,
    held: NamesKeys,
    key: Option<names::NamesKey>,
}

impl Maker {
    fn put(&mut self, entry: Signed) -> u64 {
        match &mut self.state {
            Some(state) => drop(state.apply(&entry).unwrap()),
            None => self.state = Some(Community::found(&entry).unwrap().0),
        }
        self.log.push(entry);
        self.state.as_ref().unwrap().head_sequence
    }

    /// `change` as an app of this release signs it, with `extra` after it.
    fn write(&mut self, by: &SigningKey, mut change: Change, extra: &[u8]) -> u64 {
        let (mut next, mut head, mut step) = (0, None, None);
        if let Some(c) = &self.state {
            (next, head) = (c.head_sequence + 1, Some(c.head_hash));
            let removes = matches!(change, Change::Kick(_) | Change::Ban(_));
            if (c.names_key_due || removes) && !matches!(change, Change::Leave(_)) {
                let (key, new) =
                    names::next_step(Secrets::first(by.to_seed()).newest(), c, &self.held);
                (self.key, step) = (Some(key), Some(new));
            }
        }
        if let Some(key) = self.key {
            names::seal_change(&mut change, &key, true);
        }
        let time = 1_760_000_000 + next * 60;
        let entry = community::sign_entry_with(by, next, head, time, change, step, Vec::new());
        let mut body = entry.body;
        body.extend_from_slice(extra);
        let at = self.put(by.sign(Purpose::CommunityEntry, body));
        if let (Some(key), Some(c)) = (self.key, &self.state) {
            self.held.learn(c, key);
        }
        at
    }
}

/// Writes `names-steps.log` and what this release reads out of it to the
/// folder `MOOSE_FIXTURE`.
#[test]
#[ignore = "makes the log this file reads"]
fn make() {
    let people: [SigningKey; 8] = std::array::from_fn(|_| SigningKey::generate());
    let [owner, ana, bob, carol, dan, erin, finn, gus] = &people;
    let document = |who: &SigningKey| {
        let content = DocumentContent {
            recovery: RecoveryKey::generate().public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![],
            revoked: vec![],
            version: 1,
        };
        Some(sign_document(who, &content))
    };
    let mut m = Maker {
        log: vec![],
        state: None,
        held: NamesKeys::default(),
        key: None,
    };
    let (first, id) = names::new_key(Secrets::first(owner.to_seed()).newest());
    let found = pb::Found {
        name: "Friends".into(),
        owner_document: document(owner),
        names_key_id: id.to_vec(),
        ..Default::default()
    };
    m.key = Some(first);
    m.write(owner, Change::Found(found), &[]);
    let code_hash = invite_code_hash(b"welcome").to_vec();
    let invite = pb::CreateInvite {
        code_hash,
        ..Default::default()
    };
    m.write(owner, Change::CreateInvite(invite), &[]);
    for who in [ana, bob, carol, dan, erin, finn] {
        let join = pb::Join {
            invite_code: b"welcome".to_vec(),
            identity_document: document(who),
            ..Default::default()
        };
        m.write(who, Change::Join(join), &[]);
    }
    let named = |who: &SigningKey, name: &str| {
        Change::SetNickname(pb::SetNickname {
            member: who.public().to_vec(),
            nickname: name.into(),
            ..Default::default()
        })
    };
    let channel = |name: &str| {
        Change::CreateChannel(pb::CreateChannel {
            name: name.into(),
            ..Default::default()
        })
    };
    let manages =
        Permissions::MANAGE_ROLES | Permissions::MANAGE_CHANNELS | Permissions::VIEW_CHANNEL;
    let role = pb::CreateRole {
        name: "Keepers".into(),
        permissions: (manages | Permissions::BAN_MEMBERS).0,
        ..Default::default()
    };
    let keepers = m.write(owner, Change::CreateRole(role), &[]);
    let given = pb::SetMemberRoles {
        member: ana.public().to_vec(),
        roles: vec![keepers],
    };
    m.write(owner, Change::SetMemberRoles(given), &[]);
    m.write(ana, channel("general"), &[]);
    let ban = pb::Ban {
        member: bob.public().to_vec(),
        reason: "spam".into(),
        ..Default::default()
    };
    m.write(ana, Change::Ban(ban), &[]);
    let plans = m.write(ana, channel("plans"), &[]);
    let hide = pb::SetOverwrite {
        target: Some(set::Target::Channel(plans)),
        subject: Some(set::Subject::Role(0)),
        allow: 0,
        deny: Permissions::VIEW_CHANNEL.0,
    };
    m.write(owner, Change::SetOverwrite(hide), &[]);
    m.write(dan, Change::Leave(pb::Leave {}), &[]);
    m.write(carol, named(carol, "Caz"), &[]);
    let kick = pb::Kick {
        member: ana.public().to_vec(),
        ..Default::default()
    };
    m.write(owner, Change::Kick(kick), &[]);
    let timed = pb::SetCommunity {
        retention_days: Some(30),
        message_timer_seconds: Some(86_400),
        ..Default::default()
    };
    m.write(owner, Change::SetCommunity(timed), &[]);
    // An own nickname written again for the key it names, by one who has
    // one and one who has none.
    for (leaves, who) in [(erin, carol), (finn, owner)] {
        m.write(leaves, Change::Leave(pb::Leave {}), &[]);
        let log = m.state.as_ref().unwrap();
        let again = names::nickname_again(log, &m.held, &who.public()).unwrap();
        m.write(who, again, &[]);
    }
    // Field 90 as a number, as no message, and with a key id of 1 byte;
    // field 24 of the settings (field 11) as bytes.
    let broken: [&[u8]; 4] = [
        &[0xd0, 0x05, 1],
        &[0xd2, 0x05, 2, 0xff, 0xff],
        &[0xd2, 0x05, 3, 0x0a, 1, 7],
        &[0x5a, 5, 0xc2, 0x01, 2, 1, 1],
    ];
    for (n, extra) in broken.into_iter().enumerate() {
        let change = match n {
            3 => Change::SetCommunity(pb::SetCommunity {
                retention_days: Some(7),
                ..Default::default()
            }),
            n => channel(&format!("room {n}")),
        };
        m.write(owner, change, extra);
    }
    // The owner, who holds no key any more, names one that opens none before
    // it, and writes a name again.
    let log = m.state.as_ref().unwrap();
    let (key, step) = names::next_step(
        Secrets::first(owner.to_seed()).newest(),
        log,
        &NamesKeys::default(),
    );
    assert_eq!(step.older, []);
    let mut again = Change::EditChannel(pb::EditChannel {
        channel: plans,
        name: Some("lobby".into()),
        ..Default::default()
    });
    names::seal_change(&mut again, &key, true);
    let (next, head) = (log.head_sequence + 1, Some(log.head_hash));
    let time = 1_760_000_000 + next * 60;
    m.put(community::sign_entry_with(
        owner,
        next,
        head,
        time,
        again,
        Some(step),
        Vec::new(),
    ));
    m.held = NamesKeys::of(m.state.as_ref().unwrap(), [key]);
    m.key = Some(key);
    // Someone with a long list of revoked keys adds a device and removes it.
    let device = |who: &SigningKey| {
        let device = SigningKey::generate().public();
        identity::issue_device_certificate(who, device, "Phone", 1)
    };
    let content = DocumentContent {
        recovery: RecoveryKey::generate().public(),
        address: Address::parse("someone@home.example").unwrap(),
        display_name: "Someone".into(),
        devices: vec![device(gus)],
        revoked: (0..identity::MAX_REVOKED)
            .map(|_| SigningKey::generate().public())
            .collect(),
        version: 1,
    };
    let mut version = sign_document(gus, &content);
    let join = pb::Join {
        invite_code: b"welcome".to_vec(),
        identity_document: Some(version.clone()),
        ..Default::default()
    };
    m.write(gus, Change::Join(join), &[]);
    let phone = device(gus);
    let phone_key = pb::DeviceCertificate::decode(phone.body.as_slice()).unwrap();
    let phone_key = PublicKey::from_bytes(&phone_key.device_key).unwrap();
    for removes in [false, true] {
        version = identity::next_document(gus, &version, |c| {
            if removes {
                identity::revoke_device(c, &phone_key);
            } else {
                identity::add_device(c, &phone);
            }
        })
        .unwrap();
        let update = pb::UpdateIdentity {
            document: Some(version.clone()),
        };
        m.write(gus, Change::UpdateIdentity(update), &[]);
    }
    let folder = std::path::PathBuf::from(std::env::var("MOOSE_FIXTURE").unwrap());
    let log = pb::Entries {
        entries: m.log,
        ..Default::default()
    };
    std::fs::write(folder.join("names-steps.log"), log.encode_to_vec()).unwrap();
}
