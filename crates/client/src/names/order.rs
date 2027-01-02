//! What a names key that comes late, a renewal and a request for a lost key
//! write and tell, and in what order.

use moose_core::community::open_entry;

use crate::names::names_keys::{Read, lost_in_a_group};
use crate::*;
use moose_core::names::{self, NamesKeys};

/// The requests and events of one `take`, in order, by kind, without the
/// log's attestations, which have their own times.
fn taken(r: &mut Read) -> (Vec<String>, Vec<Event>) {
    let (frames, events) = r.e.take();
    let requests = frames
        .iter()
        .map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap())
        .filter_map(|f| f.request)
        .filter(|r| !matches!(r, Request::Attest(_) | Request::GetAttestations(_)))
        .map(|request| match request {
            Request::SubmitEntry(s) => {
                let entry = open_entry(&s.entry.unwrap()).unwrap().0;
                match (entry.change, entry.names_key) {
                    (Some(Change::SetNickname(_)), Some(step)) => match step.older.len() {
                        0 => "nickname naming a key alone".into(),
                        older => format!("nickname naming a key that opens {older}"),
                    },
                    _ => "another entry".into(),
                }
            }
            other => {
                let named = format!("{other:?}");
                named.split('(').next().unwrap().to_owned()
            }
        })
        .collect();
    (requests, events)
}

/// Bob, who is admitted, names a key that opens nothing before it.
fn bob_names_a_key(r: &mut Read) -> (SigningKey, names::NamesKey) {
    let bob = SigningKey::generate();
    r.admit(&bob);
    r.e.after_entry(vec![]);
    let (key, step) = names::next_step(
        Secrets::first(bob.to_seed()).newest(),
        r.log(),
        &NamesKeys::default(),
    );
    let change = Change::SetNickname(pb::SetNickname {
        member: bob.public().to_vec(),
        nickname: "Bobby".into(),
        ..Default::default()
    });
    r.write(&bob, change, Some(step));
    r.e.after_entry(vec![]);
    (bob, key)
}

/// Has the server take the entry it was asked to store.
fn accept(r: &mut Read) {
    let accepted = pb::EntryAccepted::default();
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        Reply::EntryAccepted(accepted),
    );
}

/// `other`'s member comes in, on the device it runs.
fn join_with(r: &mut Read, other: &Engine) {
    let who = SigningKey::from_seed(&other.keys().identity.to_seed());
    let (by, code) = (r.owner_key(), who.public().to_vec());
    let invite = pb::CreateInvite {
        code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
        ..Default::default()
    };
    r.write(&by, Change::CreateInvite(invite), None);
    let join = pb::Join {
        invite_code: code,
        identity_document: Some(other.keys().document.clone()),
        ..Default::default()
    };
    r.write(&who, Change::Join(join), None);
}

const NOTHING: (Vec<String>, Vec<Event>) = (Vec::new(), Vec::new());

fn only(request: &str) -> (Vec<String>, Vec<Event>) {
    (vec![request.to_owned()], Vec::new())
}

/// What follows an entry of this device's that names a key.
fn stored() -> (Vec<String>, Vec<Event>) {
    (vec!["GetCommits".to_owned()], vec![Event::CommunityChanged])
}

#[test]
fn a_key_that_comes_late_is_kept_told_and_then_joined_with_the_one_held() {
    let mut r = Read::owned();
    let (bob, key) = bob_names_a_key(&mut r);
    // It waits for the key, and writes nothing meanwhile.
    assert!(r.e.newest_missing_until().is_some());
    assert_eq!(r.e.names_key_due_at(), None);
    let _ = taken(&mut r);
    r.e.take_keep();

    let heard = CarriedNamesKeys {
        from: bob.public(),
        first: Some(r.first),
        newest: Some(key),
    };
    r.e.offer_carried_names_keys(r.channel, &heard);
    assert_eq!(taken(&mut r), NOTHING);
    assert_eq!(r.e.take_keep(), Keep::State);
    assert_eq!(r.e.newest_missing_until(), None);
    let tells = r.e.telling_wakeup().expect("it is to be told on") - r.e.now_ms();
    assert!((10_000..=60_000).contains(&tells), "{tells}");

    let due = r.e.names_key_due_at().expect("the two are to be joined");
    r.e.tick(due - 1);
    assert_eq!(taken(&mut r), NOTHING);
    r.e.tick(due);
    assert_eq!(taken(&mut r), only("nickname naming a key that opens 2"));
    accept(&mut r);
    assert_eq!(taken(&mut r), stored());
    assert_eq!(r.e.names_keys().roots().len(), 1);
    assert_eq!(r.e.names_key_due_at(), None);
}

#[test]
fn a_new_key_after_someone_left_is_written_once_and_told_by_the_log() {
    let mut r = Read::owned();
    let (bob, carol) = (SigningKey::generate(), SigningKey::generate());
    r.admit(&bob);
    r.admit(&carol);
    r.e.after_entry(vec![]);
    let _ = taken(&mut r);
    r.write(&bob, Change::Leave(pb::Leave {}), None);
    r.e.after_entry(vec![]);
    assert_eq!(taken(&mut r), (vec![], vec![Event::CommunityChanged]));

    let due = r.e.names_key_due_at().expect("one is due");
    r.e.tick(due - 1);
    assert_eq!(taken(&mut r), NOTHING);
    r.e.tick(due);
    assert_eq!(taken(&mut r), only("nickname naming a key that opens 1"));
    accept(&mut r);
    assert_eq!(taken(&mut r), stored());
    assert_ne!(r.e.names_key(), Some(r.first));
    assert_eq!(r.e.names_key_due_at(), None);
}

/// Who holds no key of the names asks a device that shares a channel's group,
/// and then waits much longer.
#[test]
fn a_lost_key_is_asked_for_once_it_is_time() {
    let mut r = Read::owned();
    let other = crate::engine::tests::engine();
    join_with(&mut r, &other);
    let head = moose_core::encryption::Head {
        sequence: r.log().head_sequence,
        hash: r.log().head_hash,
    };
    let mut group = r.e.device().create_group(r.channel, 0, head).unwrap();
    let readers = r.e.current_readers(r.channel).unwrap();
    let package = other.device().key_package().unwrap();
    let theirs = other.device().device_key();
    let of = |d: &PublicKey| (*d == theirs).then(|| package.clone());
    let adds = r.e.device().reconcile(&mut group, &readers, &of, true);
    assert!(adds.unwrap().is_some());
    group.merge_own_commit(r.e.device()).unwrap();
    *r.e.slots_mut().entry(r.channel).or_default().group_mut() = Some(group);
    r.e.set_names_keys(NamesKeys::default());
    let _ = taken(&mut r);

    let asks = |r: &Read| {
        let queued = r.e.outbox().queue(r.channel).iter().filter(|o| {
            let Outgoing::Control(content) = o else {
                return false;
            };
            matches!(&content.kind, Some(pb::content::Kind::KeyringRequest(k)) if k.for_names)
        });
        queued.count()
    };
    let at =
        r.e.names_ask()
            .and_then(|a| a.wakeup())
            .expect("it is planned");
    r.e.tick(at - 1);
    assert_eq!(asks(&r), 0);
    r.e.tick(at);
    assert_eq!(asks(&r), 1);
    assert_eq!(taken(&mut r), only("GetCommits"));
    let next =
        r.e.names_ask()
            .and_then(|a| a.wakeup())
            .expect("again, later");
    assert!(next - at >= 300_000, "{}", next - at);
}

/// Has the server refuse the entry it was asked to store.
fn refuse(r: &mut Read, code: ErrorCode) {
    let refused = pb::Error {
        code: code.into(),
        ..Default::default()
    };
    r.answer(|p| matches!(p, Pending::Submit(_)), Reply::Error(refused));
}

fn not_named() -> Event {
    Event::Failed {
        channel: None,
        message: "The names couldn't be named anew just now. Try again in a moment.".into(),
        unsent: None,
    }
}

#[test]
fn naming_anew_goes_at_once_and_a_stale_one_reads_the_log_first() {
    let (mut r, _) = lost_in_a_group();
    let at = r.e.may_name_anew_at().expect("they may, later");
    r.e.set_time(at);
    let _ = taken(&mut r);
    assert!(r.e.name_anew(at));
    assert_eq!(taken(&mut r), only("nickname naming a key alone"));
    refuse(&mut r, ErrorCode::StaleHead);
    // Whether they may is another thing while the log is read.
    let moved = vec![Event::CommunityChanged];
    assert_eq!(taken(&mut r), (vec!["GetEntries".to_owned()], moved));
    r.e.set_fetching_entries(false);
    r.e.submit_next();
    r.e.pump();
    let moved = vec![Event::CommunityChanged];
    let again = vec!["nickname naming a key alone".to_owned()];
    assert_eq!(taken(&mut r), (again, moved));
    refuse(&mut r, ErrorCode::StaleHead);
    assert_eq!(taken(&mut r), (vec![], vec![not_named()]));

    // Refused for itself, it goes no second time.
    assert!(r.e.name_anew(at));
    let _ = taken(&mut r);
    refuse(&mut r, ErrorCode::NotPermitted);
    assert_eq!(taken(&mut r), (vec![], vec![not_named()]));
}
