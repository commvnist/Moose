//! The key over where accounts signed in from (`sign_in_places`), kept beside
//! members' files rather than in the database.
//!
//! There are few enough IPv4 addresses to try each against a hash whose key
//! one has. So the hashes are made with a second key that is in no copy of
//! the database, and in no backup: `moose backup` leaves out every file whose
//! name ends in `.part`. A server that lost the key, as one put back on
//! another machine did, makes a new one, and each place counts again from the
//! next sign-in there.

use std::path::Path;

use hmac::{Hmac, Mac};
use sha2::Sha256;
use sqlx::PgPool;

use crate::error::ServerError;
use crate::random_bytes;

/// The key's file in the media folder. Every version's backup takes the
/// ending for an upload still under way, and leaves it out.
const KEY_FILE: &str = ".places-key.part";
/// The places sealed at once.
const BATCH: i64 = 1_000;

pub struct Places {
    key: [u8; 32],
}

impl Places {
    /// The key in `dir`, made on first start: one for all the processes that
    /// share the folder, also where they start together.
    pub fn load(dir: &Path) -> Result<Self, ServerError> {
        let path = dir.join(KEY_FILE);
        if let Some(key) = read(&path)? {
            return Ok(Self { key });
        }
        let made = dir.join(format!(
            ".places-key-{}.part",
            crate::media::hex(&random_bytes::<8>())
        ));
        write(&made, &random_bytes())?;
        // The first there stays, whole from the moment it has its name.
        match std::fs::hard_link(&made, &path) {
            Ok(()) => std::fs::remove_file(&made)?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && read(&path)?.is_some() => {
                std::fs::remove_file(&made)?;
            }
            // One that isn't whole, as after a full disk, or a disk without
            // links.
            Err(_) => std::fs::rename(&made, &path)?,
        }
        let key = read(&path)?
            .ok_or_else(|| ServerError::Corrupt(format!("{} isn't 32 bytes", path.display())))?;
        Ok(Self { key })
    }

    /// A key of its own for `what`, which is as lost as this one is without
    /// the file.
    pub(crate) fn derived(&self, what: &[u8]) -> [u8; 32] {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("any key length");
        mac.update(what);
        mac.finalize().into_bytes().into()
    }

    /// A place as it is stored.
    pub fn sealed(&self, place: &[u8]) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("any key length");
        mac.update(place);
        mac.finalize().into_bytes().to_vec()
    }

    /// Seals the places a version up to 0.13 stored, before an update or
    /// after going back to it; the server runs it at its start and hourly.
    pub async fn seal_earlier(&self, pool: &PgPool) -> Result<(), ServerError> {
        loop {
            let earlier: Vec<(String, Vec<u8>)> =
                sqlx::query_as("SELECT name, place FROM sign_in_places WHERE NOT sealed LIMIT $1")
                    .bind(BATCH)
                    .fetch_all(pool)
                    .await?;
            if earlier.is_empty() {
                return Ok(());
            }
            let sealed: Vec<Vec<u8>> = earlier.iter().map(|(_, p)| self.sealed(p)).collect();
            let (names, places): (Vec<String>, Vec<Vec<u8>>) = earlier.into_iter().unzip();
            sqlx::query(
                "WITH taken AS (
                     DELETE FROM sign_in_places p
                     USING unnest($1::text[], $2::bytea[], $3::bytea[]) AS s (name, place, sealed)
                     WHERE p.name = s.name AND p.place = s.place AND NOT p.sealed
                     RETURNING p.name, s.sealed, p.last_at)
                 INSERT INTO sign_in_places AS p (name, place, last_at, sealed)
                 SELECT name, sealed, date_trunc('day', last_at, 'UTC'), true FROM taken
                 ON CONFLICT (name, place) DO UPDATE
                 SET last_at = GREATEST(p.last_at, EXCLUDED.last_at)",
            )
            .bind(names)
            .bind(places)
            .bind(sealed)
            .execute(pool)
            .await?;
        }
    }
}

/// The key at `path`; none where there is no file, or one of another length.
fn read(path: &Path) -> Result<Option<[u8; 32]>, ServerError> {
    match std::fs::read(path) {
        Ok(key) => Ok(key.try_into().ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Writes `key` to a new file that only the server's own user reads.
fn write(path: &Path, key: &[u8; 32]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(key)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_starting_together_share_one_key_and_a_file_cut_short_is_replaced() {
        let dir = std::env::temp_dir().join(crate::media::hex(&random_bytes::<8>()));
        std::fs::create_dir(&dir).unwrap();
        let keys: Vec<[u8; 32]> = std::thread::scope(|s| {
            let starts: Vec<_> = (0..8)
                .map(|_| s.spawn(|| Places::load(&dir).unwrap().key))
                .collect();
            starts.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(keys.iter().all(|key| *key == keys[0]));
        std::fs::write(dir.join(KEY_FILE), b"short").unwrap();
        let again = Places::load(&dir).unwrap().key;
        assert_ne!(again, keys[0]);
        assert_eq!(Places::load(&dir).unwrap().key, again);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "a file is left"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
