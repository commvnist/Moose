//! What people type, paste or scan, and what stands in a message's text.

use moose_client::mentions::{hex32, mentions_me, wake_hints};
use moose_core::address::{Address, Host, parse_name, suggest_name};
use moose_core::community::{invite_code_hash, invite_code_key};
use moose_core::helpers;
use moose_core::identity::RecoveryKey;
use moose_core::keys::{CodeCheck, check_verification_code, verification_code};
use moose_core::qr;

use crate::log::{COMMUNITY, ids, start};
use crate::people::people;
use crate::reach::reached;

pub fn text(data: &[u8]) {
    let text = &*String::from_utf8_lossy(data);
    if let Ok(host) = Host::parse(text) {
        assert_eq!(Host::parse(host.as_str()), Ok(host));
        reached("host");
    }
    if let Ok(address) = Address::parse(text) {
        assert_eq!(Address::parse(&address.to_string()), Ok(address));
        reached("address");
    }
    if let Ok(name) = parse_name(text) {
        assert_eq!(parse_name(&name), Ok(name));
        reached("name");
    }
    parse_name(&suggest_name(text)).expect("a suggested name is a name");
    if let Ok(key) = RecoveryKey::parse(text) {
        let again = RecoveryKey::parse(&key.to_display()).expect("a shown key can be typed");
        assert_eq!(again.public(), key.public());
        reached("recovery key");
    }
    let home = Address::parse("ada@home.example").expect("an address");
    if let Some(tie) = helpers::tie(text, &home, &[1; 32], &[2; 32], 7) {
        // However it is written.
        let plain: String = text.chars().filter(|c| !" -".contains(*c)).collect();
        let again = helpers::tie(&plain.to_lowercase(), &home, &[1; 32], &[2; 32], 7);
        assert_eq!(again.as_deref(), Some(&*tie));
        let other = helpers::tie(text, &home, &[1; 32], &[3; 32], 7).expect("the same code");
        assert_ne!(*other, *tie, "a code serves for another key");
        let _ = helpers::proof(&tie);
        reached("friends' code");
    }
    let [a, b] = [0, 1].map(|n: usize| people()[n].key.public());
    if check_verification_code(text, &a, &b) == CodeCheck::Matches {
        assert!(text.trim().eq_ignore_ascii_case(&verification_code(&a, &b)));
        reached("safety code");
    }
    if let Some(bytes) = hex32(text) {
        assert_eq!(bytes.len(), 32);
        reached("hex");
    }
    let _ = (invite_code_hash(data), invite_code_key(data).public());
    let community = &start(COMMUNITY).state;
    let _ = wake_hints(text);
    if mentions_me(community, &a, &b, ids().general, text, 200_000) {
        reached("mention");
    }
    if data.len() < 200 {
        let _ = qr::encode(data);
    }
}
