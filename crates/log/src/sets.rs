//! Release sets, as their publisher shows that one is theirs: with a secret
//! that each of their devices can make, and that says nothing of who they are.
//!
//! The app that opens a set chooses its id, and from that and the account
//! secret follows the set's [`secret`]. The server keeps only its [`holder`]
//! and gives that to whoever asks which sets are open in a channel, so another
//! device of the person's finds the account secret that fits.

use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use moose_identity::secrets::Secret;

fn derived(account: &Secret, label: &[u8], of: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(None, account.as_bytes())
        .expand(&[label, of].concat(), &mut out)
        .expect("32 bytes is a valid HKDF length");
    out
}

/// What shows that set `set` is its opener's, whose account secret was
/// `account`.
pub fn secret(account: &Secret, set: &[u8; 16]) -> [u8; 32] {
    derived(account, b"moose.v1 set-secret", set)
}

/// What the server keeps of a set's `secret`.
pub fn holder(secret: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"moose.v1 set-holder")
        .chain_update(secret)
        .finalize()
        .into()
}

/// What a person's places of `week` in `space` are drawn from
/// (`moose_crypto::tokens::Blinded::drawn`).
pub fn places(account: &Secret, space: u64, week: u64) -> [u8; 32] {
    let of = [space.to_be_bytes(), week.to_be_bytes()].concat();
    derived(account, b"moose.v1 set-places", &of)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_identity::secrets::Secrets;

    /// All of a person's devices make the same, whichever build they run.
    #[test]
    fn a_sets_secret_stays_the_same_across_versions_and_is_its_own() {
        let ana = Secrets::first([1; 32]);
        let made = secret(ana.newest(), &[2; 16]);
        let hex: String = holder(&made).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "4b58b83e2e11dbbe7abb179412ad5e6f9d588ff97694ab0bdb670c2cfd5c06b6"
        );
        assert_ne!(made, secret(ana.newest(), &[3; 16]));
        assert_ne!(made, secret(ana.renewed().newest(), &[2; 16]));
        assert_ne!(places(ana.newest(), 0, 9), places(ana.newest(), 0, 10));
        assert_ne!(places(ana.newest(), 0, 9), places(ana.newest(), 1, 9));
    }
}
