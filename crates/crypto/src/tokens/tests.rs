use super::*;

fn fetched(key: &TokenKey, info: &[u8], count: usize) -> Vec<Token> {
    let blinded = Blinded::new(count);
    let issued = key.issue(info, &blinded.blinded).unwrap();
    blinded
        .finish(&key.public(), info, &issued.evaluated, &issued.proof)
        .unwrap()
}

#[test]
fn a_token_spends_only_for_what_it_was_issued_for() {
    let key = TokenKey::generate();
    let issued = info(0, Class::Send, 7, (40, 9), 500);
    let tokens = fetched(&key, &issued, 3);
    assert_eq!(tokens.len(), 3);
    for token in &tokens {
        assert!(key.check(&issued, token));
    }
    // Inputs are random: no two tokens are alike.
    assert_ne!(tokens[0].input, tokens[1].input);
    // Another channel, class, rights, end, period or space refuses it.
    let token = &tokens[0];
    for other in [
        info(0, Class::Send, 8, (40, 9), 500),
        info(0, Class::SendFiles, 7, (40, 9), 500),
        info(0, Class::Send, 7, (41, 9), 500),
        info(0, Class::Send, 7, (40, 10), 500),
        info(0, Class::Send, 7, (40, 9), 501),
        info(1, Class::Send, 7, (40, 9), 500),
    ] {
        assert!(!key.check(&other, token));
    }
    // So does another server's key, and a changed output.
    assert!(!TokenKey::generate().check(&issued, token));
    let mut forged = token.clone();
    forged.output[0] ^= 1;
    assert!(!key.check(&issued, &forged));
}

#[test]
fn a_stored_key_issues_what_the_original_checks() {
    let key = TokenKey::generate();
    let again = TokenKey::from_secret(&key.secret()).unwrap();
    assert_eq!(again.public(), key.public());
    let issued = info(0, Class::Upload, 0, (1, 9), 2);
    let token = &fetched(&again, &issued, 1)[0];
    assert!(key.check(&issued, token));
    assert!(TokenKey::from_secret(&[0u8; 7]).is_err());
}

#[test]
fn an_answer_under_another_key_or_info_than_published_is_refused() {
    let key = TokenKey::generate();
    let published = TokenKey::generate().public();
    let issued = info(0, Class::Send, 7, (40, 9), 500);
    let blinded = Blinded::new(2);
    let answer = key.issue(&issued, &blinded.blinded).unwrap();
    assert_eq!(
        blinded.finish(&published, &issued, &answer.evaluated, &answer.proof),
        Err(TokenError::BadProof)
    );
    // Evaluated for a narrower info than the member asked for (a tagging
    // server): the proof fails too.
    let blinded = Blinded::new(2);
    let answer = key
        .issue(&info(0, Class::Send, 7, (39, 9), 500), &blinded.blinded)
        .unwrap();
    assert_eq!(
        blinded.finish(&key.public(), &issued, &answer.evaluated, &answer.proof),
        Err(TokenError::BadProof)
    );
    // Too few answers.
    let blinded = Blinded::new(2);
    let answer = key.issue(&issued, &blinded.blinded).unwrap();
    assert_eq!(
        blinded.finish(
            &key.public(),
            &issued,
            &answer.evaluated[..1],
            &answer.proof
        ),
        Err(TokenError::Malformed)
    );
}

#[test]
fn batches_are_bounded_and_counted_by_size() {
    let key = TokenKey::generate();
    let issued = info(0, Class::Send, 7, (40, 9), 500);
    assert!(key.issue(&issued, &[]).is_err());
    assert!(
        key.issue(&issued, &Blinded::new(MAX_BATCH + 1).blinded)
            .is_err()
    );
    assert!(key.issue(&issued, &[vec![1; 32]]).is_err());
    assert_eq!(tokens_for_message(0, false), 1);
    assert_eq!(tokens_for_message(4096, false), 1);
    assert_eq!(tokens_for_message(4097, false), 2);
    assert_eq!(tokens_for_message(65536, false), 16);
    assert_eq!(tokens_for_message(0, true), 5);
    assert_eq!(tokens_for_message(4097, true), 6);
    assert_eq!(tokens_for_upload(1), 1);
    assert_eq!(tokens_for_upload(3 << 20), 3);
    assert!(period_open(10, 10 * 3600 + 5));
    assert!(period_open(9, 10 * 3600 + 5));
    assert!(!period_open(8, 10 * 3600 + 5));
    assert!(!period_open(11, 10 * 3600 + 5));
}

#[test]
fn whoever_asks_for_a_conversations_pass_gets_the_same_one() {
    let key = TokenKey::generate();
    let issued = info(9, Class::Read, 0, (40, 9), 500);
    let pass = || {
        let blinded = Blinded::of(vec![shared_input(9)]);
        let asked = blinded.blinded.clone();
        let answer = key.issue(&issued, &asked).unwrap();
        let tokens = blinded.finish(&key.public(), &issued, &answer.evaluated, &answer.proof);
        (asked, tokens.unwrap().remove(0))
    };
    let ((one, pass), (other, same)) = (pass(), pass());
    assert_eq!(pass, same);
    assert!(key.check(&issued, &pass));
    // What is asked with still looks like anything.
    assert_ne!(one, other);
    assert_ne!(shared_input(9), shared_input(8));
}

/// A person's devices, and one set up anew, ask for the same places in the same
/// words: what a build makes here another has to make too.
#[test]
fn places_drawn_from_one_secret_are_the_same_each_time_and_work() {
    let key = TokenKey::generate();
    let info = place_info(0, 2950);
    let got = |blinded: Blinded| {
        let issued = key.issue(&info, &blinded.blinded).unwrap();
        blinded
            .finish(&key.public(), &info, &issued.evaluated, &issued.proof)
            .unwrap()
    };
    let asked = Blinded::drawn([7; 32], PLACES);
    assert_eq!(asked.blinded, Blinded::drawn([7; 32], PLACES).blinded);
    assert_ne!(asked.blinded, Blinded::drawn([8; 32], PLACES).blinded);
    let hex: String = (asked.blinded[0].iter())
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        hex,
        "246d648103539df1d009dd21ceb6e4bcfe45c6c912c7469768b24b9ffedb5e7d"
    );
    let places = got(asked);
    assert_eq!(places, got(Blinded::drawn([7; 32], PLACES)));
    assert_ne!(places[0].input, places[1].input);
    for place in &places {
        assert!(key.check(&info, place));
        assert!(!key.check(&place_info(0, 2951), place));
        assert!(!key.check(&place_info(1, 2950), place));
    }
}

#[test]
fn what_an_account_gets_for_its_lines_is_no_spaces_and_ends_by_its_own_number() {
    let key = TokenKey::generate();
    let classes = [
        Class::Line,
        Class::Talk,
        Class::Begin,
        Class::Inbox,
        Class::Wake,
        Class::ReadTalk,
    ];
    for class in classes {
        assert!(class.by_line());
        assert_eq!(Class::from_u32(class.to_u32()), Some(class));
        let issued = info_by_line(class, 3, 500);
        let token = &fetched(&key, &issued, 1)[0];
        assert!(key.check(&issued, token));
        for other in [
            info_by_line(class, 4, 500),
            info_by_line(class, 3, 501),
            info(0, class, 0, (3, 0), 500),
            info(7, class, 0, (0, 3), 500),
        ] {
            assert!(!key.check(&other, token));
        }
        for other in classes.into_iter().filter(|other| *other != class) {
            assert!(!key.check(&info_by_line(other, 3, 500), token));
        }
    }
    assert!(!Class::Send.by_line() && !Class::Read.by_line());
    for (number, class) in [(9, Class::Pin), (12, Class::Report)] {
        assert_eq!(
            (class.to_u32(), Class::from_u32(number)),
            (number, Some(class))
        );
        assert!(!class.by_line());
    }
}
