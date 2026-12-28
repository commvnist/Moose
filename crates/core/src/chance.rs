//! Where keys, nonces and other random bytes come from: the operating system.
//! Only a test can have them drawn from a number it gives, so that a random run
//! goes the same way each time; nothing of that is in what is released.

#[cfg(not(any(test, feature = "spoiling")))]
pub(crate) use rand_core::OsRng;

#[cfg(any(test, feature = "spoiling"))]
pub use drawn::{OsRng, Seeded};

#[cfg(any(test, feature = "spoiling"))]
mod drawn {
    use std::cell::RefCell;

    use rand_core::{CryptoRng, Error, RngCore};
    use sha2::{Digest, Sha256};

    thread_local! {
        /// The number this thread draws from, and how often it did.
        static DRAWN: RefCell<Option<(u64, u64)>> = const { RefCell::new(None) };
    }

    /// While it lives, this thread's random bytes follow from its number. Not
    /// those the encryption groups draw by themselves.
    pub struct Seeded(());

    impl Seeded {
        pub fn by(seed: u64) -> Self {
            DRAWN.set(Some((seed, 0)));
            Self(())
        }
    }

    impl Drop for Seeded {
        fn drop(&mut self) {
            DRAWN.set(None);
        }
    }

    /// In place of the operating system's.
    pub struct OsRng;

    impl RngCore for OsRng {
        fn next_u32(&mut self) -> u32 {
            rand_core::impls::next_u32_via_fill(self)
        }

        fn next_u64(&mut self) -> u64 {
            rand_core::impls::next_u64_via_fill(self)
        }

        fn fill_bytes(&mut self, dest: &mut [u8]) {
            DRAWN.with_borrow_mut(|drawn| {
                let Some((seed, times)) = drawn else {
                    return rand_core::OsRng.fill_bytes(dest);
                };
                for part in dest.chunks_mut(32) {
                    let bytes = [seed.to_le_bytes(), times.to_le_bytes()].concat();
                    part.copy_from_slice(&Sha256::digest(bytes)[..part.len()]);
                    *times += 1;
                }
            });
        }

        fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Error> {
            self.fill_bytes(dest);
            Ok(())
        }
    }

    impl CryptoRng for OsRng {}
}
