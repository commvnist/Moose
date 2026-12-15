use super::*;

const KEY: NamesKey = [3; 32];

#[test]
fn a_sealed_name_opens_only_under_its_key_and_field() {
    let sealed = seal(&KEY, Field::ChannelName, "général".as_bytes());
    assert_eq!(
        open_text(&KEY, Field::ChannelName, &sealed).as_deref(),
        Some("général")
    );
    assert_eq!(open_text(&[4; 32], Field::ChannelName, &sealed), None);
    // Moved into another kind of field, it doesn't open.
    assert_eq!(open_text(&KEY, Field::RoleName, &sealed), None);
    let mut changed = sealed.clone();
    *changed.last_mut().unwrap() ^= 1;
    assert_eq!(open_text(&KEY, Field::ChannelName, &changed), None);
    assert_eq!(open_text(&KEY, Field::ChannelName, &sealed[..20]), None);
}

#[test]
fn sealed_names_are_padded_to_a_power_of_two_of_at_least_32_bytes() {
    let overhead = 16 + 24 + 16;
    let len = |n: usize| seal(&KEY, Field::ChannelTopic, &vec![b'a'; n]).len() - overhead;
    assert_eq!(
        [0, 1, 28, 29, 60, 61, 1000].map(len),
        [32, 32, 32, 64, 64, 128, 1024]
    );
}

#[test]
fn a_sealed_value_longer_than_its_field_allows_shows_the_placeholder() {
    let long = seal(&KEY, Field::Nickname, &[b'n'; 33]);
    assert_eq!(
        show(Some(&KEY), Field::Nickname, PLACEHOLDER, &long),
        PLACEHOLDER
    );
    let fits = seal(&KEY, Field::Nickname, &[b'n'; 32]);
    assert_eq!(
        show(Some(&KEY), Field::Nickname, PLACEHOLDER, &fits),
        "n".repeat(32)
    );
    // Nothing sealed: the plain text; no key: the placeholder.
    assert_eq!(show(None, Field::Nickname, "Al", &[]), "Al");
    assert_eq!(show(None, Field::Nickname, PLACEHOLDER, &fits), PLACEHOLDER);
}

#[test]
fn a_change_sealed_twice_keeps_its_first_seal() {
    let mut change = Change::CreateChannel(pb::CreateChannel {
        name: "plans".into(),
        ..Default::default()
    });
    seal_change(&mut change, &KEY, false);
    let once = change.clone();
    seal_change(&mut change, &KEY, false);
    assert_eq!(change, once);
    let Change::CreateChannel(c) = change else {
        unreachable!()
    };
    assert_eq!(c.name, PLACEHOLDER);
    assert!(c.sealed_topic.is_empty(), "an empty topic stays unsealed");
    assert_eq!(
        open_text(&KEY, Field::ChannelName, &c.sealed_name).as_deref(),
        Some("plans")
    );
}

#[test]
fn a_communitys_own_name_stays_plain_for_its_invite_page() {
    let mut found = Change::Found(pb::Found {
        name: "Book club".into(),
        ..Default::default()
    });
    seal_change(&mut found, &KEY, true);
    let Change::Found(f) = found else {
        unreachable!()
    };
    assert_eq!((f.name.as_str(), f.sealed_name.len()), ("Book club", 0));
    assert_eq!(f.names_key_id, key_id(&KEY));
    let mut rename = Change::SetCommunity(pb::SetCommunity {
        name: Some("Books".into()),
        ..Default::default()
    });
    seal_change(&mut rename, &KEY, true);
    let Change::SetCommunity(r) = rename else {
        unreachable!()
    };
    assert_eq!((r.name.as_deref(), r.sealed_name), (Some("Books"), None));
}

#[test]
fn clearing_a_topic_writes_no_name_and_stays_unsealed() {
    let mut change = Change::EditChannel(pb::EditChannel {
        channel: 1,
        topic: Some(String::new()),
        ..Default::default()
    });
    let before = change.clone();
    seal_change(&mut change, &KEY, true);
    assert_eq!(change, before);
}
