use super::*;

struct One {
    key: SigningKey,
    party: Party,
    stay: Stay,
}

fn one() -> One {
    let key = SigningKey::generate();
    let party = Party {
        identity: SigningKey::generate().public(),
        device: key.public(),
    };
    One {
        key,
        party,
        stay: random_bytes(),
    }
}

const HERE: Place = Place {
    community: [7; 32],
    channel: 5,
};

fn asks(l: &One, g: &One) -> Asked {
    ask(&l.key, HERE, (l.party, l.stay), g.party, 4, (3, [9; 32]))
}

fn answers(g: &One, l: &One, sent: &Signed) -> Giving {
    let read = Ask::read(sent, HERE, l.party, g.party).unwrap();
    let said = (read.stay, read.number, read.head);
    assert_eq!(said, (l.stay, 4, (3, [9; 32])));
    set_up(&g.key, HERE, (g.party, g.stay), &read).unwrap()
}

fn list(numbers: &[u64]) -> KeyList {
    KeyList {
        keys: numbers.iter().map(|&n| FrameKey::new(n)).collect(),
        void_below: numbers.first().copied().unwrap_or_default(),
    }
}

fn why<T>(done: Result<T, Refused>) -> Refused {
    done.map(|_| ()).unwrap_err()
}

#[test]
fn a_listener_gets_the_keys_it_asked_for_and_confirms_each() {
    let (l, g) = (one(), one());
    let asked = asks(&l, &g);
    let mut giving = answers(&g, &l, &asked.signed);
    let mut hearing = asked.answered(&giving.setup).unwrap();
    assert_eq!((hearing.stay, hearing.ask), (g.stay, 4));
    assert!(hearing.confirms().is_none(), "nothing opened yet");
    for numbers in [&[1][..], &[1, 2], &[7]] {
        let given = list(numbers);
        let boxed = giving.seal(&given);
        assert_eq!(hearing.open(&boxed), Ok(given));
        assert_eq!(hearing.open(&boxed), Err(Refused::Old), "twice");
        let confirmed = hearing.confirms().unwrap();
        assert_eq!(confirmed.number, boxed.number);
        assert_eq!(hearing.confirms().unwrap(), confirmed, "said again");
        assert!(giving.is_confirmed(&confirmed));
    }
    // One lost needs no repair, and is too old once a later one came.
    let (lost, next) = (giving.seal(&list(&[8])), list(&[9]));
    assert_eq!(hearing.open(&giving.seal(&next)), Ok(next));
    assert_eq!(hearing.open(&lost), Err(Refused::Old));
}

#[test]
fn nobody_confirms_what_they_did_not_open() {
    let (l, g, m) = (one(), one(), one());
    let asked = asks(&l, &g);
    let mut giving = answers(&g, &l, &asked.signed);
    let mut hearing = asked.answered(&giving.setup).unwrap();
    let boxed = giving.seal(&list(&[1]));
    hearing.open(&boxed).unwrap();
    let good = hearing.confirms().unwrap();
    // For another box, another ask, by a guess, by the box's own tag, or by
    // another listener.
    let other = asks(&m, &g);
    let mut to_m = answers(&g, &m, &other.signed);
    let mut m_hears = other.answered(&to_m.setup).unwrap();
    m_hears.open(&to_m.seal(&list(&[1]))).unwrap();
    let tag = boxed.sealed[boxed.sealed.len() - 16..].to_vec();
    let with = |change: &dyn Fn(&mut pb::CallKeyConfirmed)| {
        let mut said = good.clone();
        change(&mut said);
        said
    };
    for bad in [
        with(&|c| c.number += 1),
        with(&|c| c.ask += 1),
        with(&|c| c.proof = vec![0; 16]),
        with(&|c| c.proof = vec![]),
        with(&|c| c.proof = tag.clone()),
        m_hears.confirms().unwrap(),
    ] {
        assert!(!giving.is_confirmed(&bad), "{bad:?}");
    }
    assert!(giving.is_confirmed(&good));
}

#[test]
fn an_ask_counts_only_from_the_device_and_to_the_device_it_names() {
    let (l, g, m) = (one(), one(), one());
    let sent = asks(&l, &g).signed;
    let read = |signed: &Signed, from, to| why(Ask::read(signed, HERE, from, to));
    let mut swapped = pb::CallAsk::decode(sent.body.as_slice()).unwrap();
    let theirs = pb::CallAsk::decode(asks(&m, &g).signed.body.as_slice()).unwrap();
    swapped.public_key = theirs.public_key;
    let forged = Signed {
        body: swapped.encode_to_vec(),
        signature: sent.signature.clone(),
        second: Vec::new(),
    };
    assert_eq!(read(&forged, l.party, g.party), Refused::Signature);
    let by_m = m.key.sign(Purpose::CallAsk, swapped.encode_to_vec());
    assert_eq!(read(&by_m, l.party, g.party), Refused::Signature);
    assert_eq!(read(&by_m, m.party, g.party), Refused::Elsewhere);
    assert_eq!(read(&sent, l.party, m.party), Refused::Elsewhere);
    assert_eq!(read(&sent, l.party, l.party), Refused::Elsewhere);
    let named = Party {
        identity: m.party.identity,
        device: l.party.device,
    };
    assert_eq!(read(&sent, named, g.party), Refused::Elsewhere);
    let other_channel = Place { channel: 6, ..HERE };
    let other_community = Place {
        community: [8; 32],
        ..HERE
    };
    for elsewhere in [other_channel, other_community] {
        let refused = why(Ask::read(&sent, elsewhere, l.party, g.party));
        assert_eq!(refused, Refused::Elsewhere);
    }
}

#[test]
fn an_answer_counts_only_from_the_giver_and_for_the_ask_that_is_open() {
    let (l, g, m) = (one(), one(), one());
    let asked = asks(&l, &g);
    let mut giving = answers(&g, &l, &asked.signed);
    let refused = |setup: &Signed| why(asked.answered(setup));
    let an_ask = &asked.signed;
    assert_eq!(refused(an_ask), Refused::Signature, "an ask is no answer");
    assert_eq!(
        why(asks(&l, &g).answered(&giving.setup)),
        Refused::Unasked(4)
    );
    let ask = Ask::read(&asked.signed, HERE, l.party, g.party).unwrap();
    let by_m = set_up(&m.key, HERE, (g.party, m.stay), &ask).unwrap();
    assert_eq!(refused(&by_m.setup), Refused::Signature);
    // Every field of it is bound to the secret, whoever signs.
    let boxed = giving.seal(&list(&[1]));
    let mut body = pb::CallSetup::decode(giving.setup.body.as_slice()).unwrap();
    body.stay = m.stay.to_vec();
    let changed = g.key.sign(Purpose::CallSetup, body.encode_to_vec());
    let mut hearing = asked.answered(&changed).unwrap();
    assert_eq!(hearing.open(&boxed), Err(Refused::Unopened));
    body.listener = m.party.identity.to_vec();
    let changed = g.key.sign(Purpose::CallSetup, body.encode_to_vec());
    assert_eq!(refused(&changed), Refused::Elsewhere);
    let mut hearing = asked.answered(&giving.setup).unwrap();
    assert!(hearing.open(&boxed).is_ok());
}

#[test]
fn what_isnt_a_list_of_keys_changes_nothing() {
    let (l, g) = (one(), one());
    let asked = asks(&l, &g);
    let mut giving = answers(&g, &l, &asked.signed);
    let mut hearing = asked.answered(&giving.setup).unwrap();
    let mut void = list(&[3]);
    void.void_below = 4;
    let bad = [&[][..], &[1, 2, 3], &[2, 1], &[4, 4]].map(list);
    for bad in bad.into_iter().chain([void]) {
        let boxed = giving.seal(&bad);
        assert_eq!(hearing.open(&boxed), Err(Refused::Malformed), "{bad:?}");
    }
    let good = giving.seal(&list(&[1]));
    let mut spoilt = good.clone();
    spoilt.sealed[3] ^= 1;
    assert_eq!(hearing.open(&spoilt), Err(Refused::Unopened));
    let far = pb::CallKeyBox {
        ask: 4,
        number: u64::MAX,
        sealed: vec![1; 40],
    };
    assert_eq!(hearing.open(&far), Err(Refused::Unopened));
    let mut elsewhere = good.clone();
    elsewhere.ask = 5;
    assert_eq!(hearing.open(&elsewhere), Err(Refused::Unasked(5)));
    assert!(hearing.confirms().is_none());
    assert!(hearing.open(&good).is_ok(), "the next one still counts");
}

#[test]
fn a_message_fits_what_the_server_passes_on() {
    let (l, g) = (one(), one());
    let asked = asks(&l, &g);
    let mut giving = answers(&g, &l, &asked.signed);
    let mut hearing = asked.answered(&giving.setup).unwrap();
    let boxed = giving.seal(&list(&[u64::MAX - 1, u64::MAX]));
    hearing.open(&boxed).unwrap();
    let ask = pb::CallKeyMessage {
        ask: Some(asked.signed),
        ..Default::default()
    };
    let given = pb::CallKeyMessage {
        setup: Some(giving.setup),
        boxes: vec![boxed.clone()],
        ..Default::default()
    };
    let change = pb::CallKeyMessage {
        boxes: vec![boxed.clone()],
        ..Default::default()
    };
    let confirms = pb::CallKeyMessage {
        confirmed: hearing.confirms().into_iter().collect(),
        ..Default::default()
    };
    let all = pb::CallKeyMessage {
        ask: ask.ask.clone(),
        setup: given.setup.clone(),
        boxes: vec![boxed.clone(), boxed],
        confirmed: confirms.confirmed.clone(),
    };
    let sizes = [&ask, &given, &change, &confirms, &all].map(|m| m.encoded_len());
    println!("ask, give, change, confirms, all at once: {sizes:?} bytes");
    assert!(sizes[4] <= MESSAGE_MOST);
    assert!(sizes[2] <= 128 && sizes[3] <= 40);
}
