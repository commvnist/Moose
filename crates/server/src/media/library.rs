//! Library channels keep their files for good, so they get limits of their
//! own: a file size, an allowance, and a share of the media cap that leaves
//! chat room for its pictures.

use moose_log::attachment::{padme, sealed_len};
use sqlx::PgConnection;

use crate::App;
use crate::error::ServerError;

pub(super) const FULL: &str = "There is no room for more in the libraries here. Delete old versions, or ask this server's owner for more room.";
/// Files of the largest size each member may upload to libraries an hour.
pub(super) const FILES_PER_HOUR: f64 = 4.0;

pub struct Libraries;

impl Libraries {
    /// What all libraries here may hold of a cap of `cap` bytes.
    pub fn most(cap: u64) -> u64 {
        cap / 2
    }

    /// The largest library file, in bytes before padding: `max_mb`, or what
    /// the libraries' share of `cap` holds, if that is less.
    pub fn largest(max_mb: u64, cap: u64) -> u64 {
        let most = Self::most(cap);
        let fits = |size| sealed_len(padme(size)) <= most;
        let setting = max_mb.saturating_mul(1_000_000).min(most);
        if fits(setting) {
            return setting;
        }
        let (mut low, mut high) = (0, setting);
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if fits(middle) {
                low = middle;
            } else {
                high = middle;
            }
        }
        low
    }

    /// The bytes that the files of the library `channels` of `space` count
    /// against the cap.
    pub async fn used(
        tx: &mut PgConnection,
        space: i64,
        channels: &[i64],
    ) -> Result<u64, ServerError> {
        let used: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(size), 0)::bigint FROM blobs
             WHERE space = $1 AND channel = ANY($2) AND NOT removed AND NOT doomed",
        )
        .bind(space)
        .bind(channels)
        .fetch_one(tx)
        .await?;
        Ok(used as u64)
    }
}

/// The library channels of every community that lives here, by space.
pub(super) async fn places(app: &App) -> Result<Vec<(i64, Vec<i64>)>, ServerError> {
    app.spaces.load_communities().await?;
    let mut places = Vec::new();
    let beside = app.spaces.communities().await;
    for community in std::iter::once(&app.community).chain(&beside) {
        let channels = community.library_ids().await;
        if !channels.is_empty() {
            let channels = channels.into_iter().map(|c| c as i64).collect();
            places.push((community.space() as i64, channels));
        }
    }
    Ok(places)
}

/// What libraries here hold, and may hold, in bytes.
pub(crate) async fn usage(app: &App) -> Result<(u64, u64), ServerError> {
    let places = places(app).await?;
    let mut conn = app.pool.acquire().await?;
    let mut used = 0;
    for (space, channels) in places {
        used += Libraries::used(&mut conn, space, &channels).await?;
    }
    Ok((used, Libraries::most(app.media.cap)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_library_file_is_the_setting_or_what_half_the_cap_holds() {
        let cap = 3_000_000_000;
        assert_eq!(Libraries::largest(5, cap), 5_000_000);
        let held = Libraries::largest(2_000, cap);
        assert!(sealed_len(padme(held)) <= cap / 2);
        assert!(sealed_len(padme(held + 1)) > cap / 2);
    }
}
