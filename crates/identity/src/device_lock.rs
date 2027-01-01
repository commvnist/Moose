//! The secret a PIN or passphrase gives for locking a device's stored keys.
//!
//! A device copied with its stored data can be guessed against offline, so
//! each guess must cost memory and time: Argon2id at the parameters the
//! device's lock record names (64 MiB, 3 passes, 1 lane when made).

use argon2::{Algorithm, Argon2, Params, Version};

/// The parameters a new lock uses.
pub const MEMORY_KIB: u32 = 64 * 1024;
pub const PASSES: u32 = 3;
pub const LANES: u32 = 1;

/// The most memory a lock record may ask for, so an altered record can't
/// make the app ask the browser for more than it can give.
const MAX_MEMORY_KIB: u32 = 256 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("lock parameters out of range")]
    Parameters,
}

/// The 32-byte secret for `pin` under `salt` (16 bytes when made; at least
/// 8) and the given cost. Fails for a salt shorter than 8 bytes, or costs
/// Argon2 refuses or past 256 MiB, 10 passes or 4 lanes.
pub fn pin_secret(
    pin: &[u8],
    salt: &[u8],
    memory_kib: u32,
    passes: u32,
    lanes: u32,
) -> Result<[u8; 32], LockError> {
    if memory_kib > MAX_MEMORY_KIB || passes > 10 || lanes > 4 {
        return Err(LockError::Parameters);
    }
    let params =
        Params::new(memory_kib, passes, lanes, Some(32)).map_err(|_| LockError::Parameters)?;
    let mut out = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(pin, salt, &mut out)
        .map_err(|_| LockError::Parameters)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Locks made by earlier releases must open in later ones, so the
    /// output for fixed inputs is pinned: a change of algorithm, version
    /// or output length fails here rather than on people's devices.
    #[test]
    fn pin_secret_keeps_its_output_across_releases() {
        let out = pin_secret(b"123456", b"somesaltsomesalt", 1024, 3, 1).unwrap();
        let hex: String = out.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, PINNED);
    }

    const PINNED: &str = "2e6763af3a87644cdce5bb702fb5ca1ce4b0d36d42bbeddab395d39df62da5cb";
}
