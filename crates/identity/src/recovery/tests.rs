use super::*;

#[test]
fn recovery_key_round_trips_through_its_display_form() {
    let key = RecoveryKey::generate();
    let shown = key.to_display();
    // 34 bytes = 272 bits -> 55 base32 characters, in groups of 4.
    assert_eq!(shown.replace('-', "").len(), 55);
    let parsed = RecoveryKey::parse(&shown.to_lowercase().replace('-', " ")).unwrap();
    assert_eq!(parsed.signing_key().public(), key.signing_key().public());
    let read = RecoveryKey::parse(&shown.replace('1', "l").replace('0', "o")).unwrap();
    assert_eq!(read.to_display(), shown);
    assert_ne!(RecoveryKey::generate().to_display(), shown);
}

#[test]
fn recovery_key_typo_is_caught_by_the_checksum() {
    let key = RecoveryKey::from_seed([9; 32]);
    let shown = key.to_display();
    let mut chars: Vec<char> = shown.chars().collect();
    chars[0] = if chars[0] == '0' { '1' } else { '0' };
    let typo: String = chars.into_iter().collect();
    assert_eq!(RecoveryKey::parse(&typo).err(), Some(BadRecoveryKey));
    for bad in [
        "short",
        &shown[1..],
        &format!("{shown}0"),
        &shown.replace('-', "!"),
    ] {
        assert_eq!(RecoveryKey::parse(bad).err(), Some(BadRecoveryKey), "{bad}");
    }
    // The last character has three bits that say nothing, which are 0.
    let last = shown.chars().last().unwrap();
    let at = RECOVERY_ALPHABET.iter().position(|&a| a as char == last);
    let other = RECOVERY_ALPHABET[at.unwrap() | 1] as char;
    assert_ne!(other, last);
    let other = format!("{}{other}", &shown[..shown.len() - 1]);
    assert_eq!(RecoveryKey::parse(&other).err(), Some(BadRecoveryKey));
}

#[test]
fn recovery_key_signs_by_a_key_made_from_it_alone() {
    let signs = |seed| RecoveryKey::from_seed(seed).signing_key().public();
    assert_eq!(signs([1; 32]), signs([1; 32]));
    assert_ne!(signs([1; 32]), signs([2; 32]));
    assert_ne!(signs([1; 32]), SigningKey::from_seed(&[1; 32]).public());
}
