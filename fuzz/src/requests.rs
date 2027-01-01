//! What anyone may send a server before it knows who they are, what an
//! account's app sends it, and the pages it copies from other servers.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_identity::address::Host;
use moose_mls_wire::encryption::{key_package_owner, key_package_ref};
use moose_crypto::keys::{PublicKey, Purpose};
use moose_e2ee::status::SEALED_BYTES;
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};
use moose_server::{delivery, failover, fuzzing, network};

use crate::items::signed_item;
use crate::log::{GROUP, start};
use crate::people::{self, Person, people};
use crate::reach::reached;
use crate::records::Records;
use crate::server::NOW;

/// A `RedeemTicket`, the presentation signed by the ticket's device.
pub const TICKET: u8 = 0;
/// An `Auth`, the challenge signed by its device.
pub const SIGN_IN: u8 = 1;
/// A network's invite.
pub const INVITE: u8 = 2;
/// A `TokenPayment` for as many as the tag says.
pub const PAYMENT: u8 = 3;
/// A request's JSON after a byte that says which.
pub const BODY: u8 = 4;
/// A vault sent whole.
pub const VAULT: u8 = 5;
/// An `InboxItem` its sender signs and posts.
pub const ITEM: u8 = 6;
/// A post or a linked device's message as it is.
pub const POSTED: u8 = 7;
/// What OPAQUE seals; which is in the tag.
pub const PASSWORD: u8 = 8;
/// A `PublishKeyPackages`.
pub const PACKAGES: u8 = 9;
pub const KINDS: u8 = 10;

pub const NONCE: [u8; 32] = [1; 32];
pub const HERE: &str = "home.example";

fn host(name: &str) -> Host {
    Host::parse(name).expect("a host")
}

fn by_device(key: &[u8]) -> Option<&'static Person> {
    people()
        .iter()
        .find(|p| p.device.public().as_bytes() == key)
}

pub fn requests(data: &[u8]) {
    for (tag, bytes) in Records(data).take(8) {
        let choice = tag / KINDS;
        match tag % KINDS {
            TICKET => ticket(bytes),
            SIGN_IN => sign_in(bytes),
            INVITE => {
                if let Some(invite) = network::Invite::parse(&String::from_utf8_lossy(bytes)) {
                    let again = network::Invite::parse(&invite.to_string());
                    assert_eq!(again, Some(invite));
                    reached("invite");
                }
            }
            PAYMENT => {
                if let Ok(payment) = pb::TokenPayment::decode(bytes)
                    && let Some(shown) = fuzzing::payment(&payment, usize::from(choice))
                {
                    assert_eq!(shown, usize::from(choice));
                    reached("payment");
                }
                if fuzzing::uploader(bytes) {
                    reached("uploader");
                }
            }
            BODY => {
                if let Some((&which, body)) = bytes.split_first() {
                    let (name, read) = fuzzing::BODIES[usize::from(which) % fuzzing::BODIES.len()];
                    if let Some(written) = read(body) {
                        assert!(read(&written).is_some(), "{name} isn't read as written");
                        reached(name);
                    }
                    if name == "SetPut"
                        && let Some((friends, needed)) = fuzzing::helper_set(body)
                    {
                        assert!((3..=5).contains(&friends) && 2 * needed > friends);
                        reached("friends chosen");
                    }
                    if name == "Quiet"
                        && let Some(until) = fuzzing::quiet_ends(body)
                    {
                        // PostgreSQL's times end in the year 294276.
                        assert!((0..9_224_318_016_000).contains(&until));
                        reached("quiet until");
                    }
                }
            }
            VAULT => {
                if fuzzing::vault(bytes).is_some_and(|items| items > 0) {
                    reached("vault");
                }
            }
            ITEM => {
                let item = B64.encode(signed_item(bytes).encode_to_vec());
                let post = serde_json::json!({ "item": item }).to_string();
                if fuzzing::inbox_post(post.as_bytes(), NOW).is_some() {
                    reached("inbox post");
                }
            }
            POSTED => {
                fuzzing::inbox_post(bytes, NOW);
                if fuzzing::link_message(bytes).is_some() {
                    reached("link message");
                }
            }
            PASSWORD => {
                if fuzzing::password_message(choice, bytes) {
                    reached("password message");
                }
            }
            _ => {
                if let Ok(p) = pb::PublishKeyPackages::decode(bytes)
                    && delivery::check_key_packages(&p.packages, &p.last_resort).is_ok()
                {
                    for package in &p.packages {
                        let _ = (key_package_ref(package), key_package_owner(package));
                    }
                    reached("packages");
                }
            }
        }
    }
}

fn ticket(bytes: &[u8]) {
    let mut body = bytes.to_vec();
    let mut holder = None;
    if let Ok(mut redeem) = pb::RedeemTicket::decode(bytes) {
        redeem
            .identity_document
            .iter_mut()
            .for_each(people::document);
        if let Some(presented) = &mut redeem.presentation
            && let Ok(shown) = pb::TicketPresentation::decode(presented.body.as_slice())
            && let Some(ticket) = shown.ticket
            && let Ok(ticket) = pb::CallTicket::decode(ticket.body.as_slice())
        {
            holder = by_device(&ticket.device);
            if let Some(holder) = holder {
                let said = std::mem::take(&mut presented.body);
                *presented = holder.device.sign(Purpose::TicketPresentation, said);
            }
        }
        body = redeem.encode_to_vec();
    }
    if let Some((_, device, _)) = fuzzing::ticket(&body, &host(HERE), NOW) {
        let holder = holder.expect("only its device can present it");
        assert_eq!(device, holder.device.public());
        reached("ticket");
        let elsewhere = fuzzing::ticket(&body, &host("other.example"), NOW);
        assert!(elsewhere.is_none(), "a ticket serves at two servers");
    }
}

fn sign_in(bytes: &[u8]) {
    let Ok(mut auth) = pb::Auth::decode(bytes) else {
        return;
    };
    auth.identity_document.iter_mut().for_each(people::document);
    if let (Some(who), Some(challenge)) =
        (by_device(&auth.device_key), &mut auth.challenge_signature)
    {
        let said = std::mem::take(&mut challenge.body);
        *challenge = who.device.sign(Purpose::LoginChallenge, said);
    }
    if let Some((_, device)) = fuzzing::login(HERE, &NONCE, &auth) {
        assert_eq!(device.to_vec(), auth.device_key);
        reached("sign-in");
        for (here, nonce) in [(HERE, [2; 32]), ("other.example", NONCE)] {
            let replayed = fuzzing::login(here, &nonce, &auth);
            assert!(replayed.is_none(), "a sign-in serves twice");
        }
    }
}

/// Pages of a copy, asked for after the id in the tag's rest.
pub const GROUPS: u8 = 0;
pub const MESSAGES: u8 = 1;
pub const IDS: u8 = 2;
/// A `PeerFailover`, its entry signed by whom it names.
pub const TOLD: u8 = 3;
/// A refusal, after a byte that says with which status.
pub const REFUSED: u8 = 4;
/// What is stored or compared as it came: every other page.
pub const OTHER: u8 = 5;
/// The members' statuses.
pub const STATUSES: u8 = 6;
pub const PAGE_KINDS: u8 = 7;

pub fn pages(data: &[u8]) {
    for (tag, bytes) in Records(data).take(8) {
        let after = u64::from(tag / PAGE_KINDS);
        match tag % PAGE_KINDS {
            GROUPS => {
                if let Some(mut groups) = fuzzing::page::<pb::PeerGroups>(bytes) {
                    fuzzing::keep_known(&mut groups, after);
                    let known = |name: u64| name <= 2 * after;
                    assert!(groups.groups.iter().all(|g| known(g.name)));
                    if !groups.segments.is_empty() {
                        reached("groups");
                    }
                }
            }
            MESSAGES => {
                if let Some(page) = fuzzing::page::<pb::PeerMessages>(bytes)
                    && fuzzing::messages_page(&page, after)
                {
                    let ids = || page.messages.iter().map(|m| m.id);
                    assert!(ids().all(|id| after < id && id <= page.through));
                    assert!(page.blobs.iter().all(|b| ids().any(|id| id == b.message)));
                    reached("messages");
                    if !page.blobs.is_empty() {
                        reached("files");
                    }
                }
            }
            IDS => {
                if let Some(page) = fuzzing::page::<pb::PeerMessageIds>(bytes)
                    && fuzzing::ids_page(&page, after)
                {
                    assert!(page.ids.iter().all(|&id| after < id && id <= page.through));
                    reached("ids");
                }
            }
            TOLD => told(bytes),
            STATUSES => {
                if let Some(page) = fuzzing::page::<pb::PeerStatuses>(bytes) {
                    // A hub gives 500; a little is left for later versions.
                    assert!(page.statuses.len() <= 600, "too many are taken");
                    statuses(page);
                } else if pb::PeerStatuses::decode(bytes).is_ok() {
                    reached("too many rows");
                }
            }
            REFUSED => {
                if let Some((&status, body)) = bytes.split_first() {
                    let status = 400 + u16::from(status);
                    let wait = Some(u64::MAX);
                    if let Some([pulled, relayed]) = fuzzing::refusals(status, body, wait) {
                        assert!(pulled || !relayed, "one of two readers takes it");
                        if relayed {
                            reached("refusal");
                        }
                    }
                }
            }
            _ => {
                if fuzzing::page::<pb::PeerCommits>(bytes).is_some_and(|p| !p.commits.is_empty()) {
                    reached("commits");
                }
                if fuzzing::page::<pb::PeerHeads>(bytes).is_some_and(|p| !p.heads.is_empty()) {
                    reached("heads");
                }
                if pb::PeerReach::decode(bytes).is_ok_and(|r| r.out_of_reach) {
                    reached("reach");
                }
                if let Some(answer) = fuzzing::page::<pb::PeerFailoverAnswer>(bytes)
                    && answer.lost
                {
                    reached("answer");
                }
            }
        }
    }
}

fn statuses(page: pb::PeerStatuses) {
    let state = &start(GROUP).state;
    let said = page.clone().statuses;
    for (member, hidden, tag, sealed) in fuzzing::copied_statuses(state, page) {
        let whose = PublicKey::from_bytes(&member).expect("a member's key");
        assert!(state.is_member(&whose), "a stranger's status is kept");
        let row = pb::StatusRow {
            member,
            tag: tag.clone().unwrap_or_default(),
            sealed: sealed.clone().unwrap_or_default(),
        };
        let of = |s: &&pb::PeerStatus| s.row.as_ref().is_some_and(|r| r.member == row.member);
        if let (Some(tag), Some(sealed)) = (&tag, &sealed) {
            assert!(tag.len() == 8 && sealed.len() == SEALED_BYTES);
            let row = Some(row);
            assert!(said.iter().any(|s| s.row == row && s.hidden == hidden));
            reached("status copied");
        } else {
            assert!(tag.is_none() && sealed.is_none(), "half a status");
            assert!(said.iter().filter(of).any(|s| s.hidden == hidden));
            reached("only who appears offline");
        }
    }
}

fn told(bytes: &[u8]) {
    let mut body = bytes.to_vec();
    if let Ok(mut told) = pb::PeerFailover::decode(bytes) {
        if let Some(entry) = &mut told.entry
            && let Ok(named) = pb::CommunityEntry::decode(entry.body.as_slice())
            && let Some(author) = people::person(&named.author)
        {
            let said = std::mem::take(&mut entry.body);
            *entry = author.key.sign(Purpose::CommunityEntry, said);
        }
        body = told.encode_to_vec();
    }
    if fuzzing::told(&body, &host("other.example")).is_some() {
        reached("told");
        let passed_on = fuzzing::told(&body, &host("third.example"));
        assert!(passed_on.is_none(), "told of by another server");
        let entry = pb::PeerFailover::decode(&body[..])
            .expect("it was read")
            .entry;
        // By a failover or by hand.
        let named = pb::CommunityEntry::decode(&entry.unwrap_or_default().body[..]);
        let change = named.expect("it was read").change;
        assert!(matches!(change, Some(pb::community_entry::Change::HubMove(_))));
    }
    if let Ok(any) = Signed::decode(bytes) {
        failover::failover_move(&any);
    }
}
