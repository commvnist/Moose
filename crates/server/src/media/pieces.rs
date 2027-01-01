//! Uploads sent in pieces, so that a large file goes on where it stood after
//! its connection dropped: each request says with `Content-Range` which bytes
//! of the sealed file it carries.
//!
//! A piece is written into the part file at its offset and synced, and only
//! then counted in `blobs.received`, and only if that still ends where the
//! piece begins. So a piece cut off counts for nothing, and of two writers of
//! one piece only one counts, in any number of processes.

use std::io::SeekFrom;

use axum::Json;
use axum::body::{Body, BodyDataStream};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use super::{Media, TOKEN_SECONDS, disk_error, i, internal, read_out, status, token_refused};
use crate::App;
use crate::gateway::now_seconds;

/// The largest piece taken, in bytes of the sealed file.
pub const PIECE_BYTES: u64 = 16 * 1024 * 1024;
/// A token lasts while pieces arrive, but not this long after its upload
/// started: a file must be attached within 23 hours
/// ([`super::ATTACH_WITHIN_SECONDS`]). A file of a release set isn't
/// attached, and its token lasts as long as the set can ([`super::sets`]).
const TOKEN_MOST_SECONDS: u64 = 22 * 3600;

/// What a `Content-Range` header of an upload says.
#[derive(Debug, PartialEq, Eq)]
pub struct PieceRange {
    /// The first and last byte the body carries; none where it asks how far
    /// the upload has come.
    pub bytes: Option<(u64, u64)>,
    /// The whole sealed file's.
    pub size: u64,
}

impl PieceRange {
    pub fn parse(header: &HeaderValue) -> Option<Self> {
        let (range, size) = header
            .to_str()
            .ok()?
            .strip_prefix("bytes ")?
            .split_once('/')?;
        let size = number(size)?;
        let bytes = if range == "*" {
            None
        } else {
            let (from, to) = range.split_once('-')?;
            let (from, to) = (number(from)?, number(to)?);
            if from > to || to >= size {
                return None;
            }
            Some((from, to))
        };
        Some(Self { bytes, size })
    }
}

fn number(digits: &str) -> Option<u64> {
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn stands_at(code: StatusCode, at: u64) -> Response {
    (code, Json(serde_json::json!({ "at": at }))).into_response()
}

/// Why a piece's bytes aren't in the part file.
enum Unwritten {
    /// The part file that held the earlier pieces is gone.
    Lost,
    Refused(Response),
}

impl Media {
    /// Takes one piece of an upload, or says how far it has come.
    pub(super) async fn put_piece(
        &self,
        app: &App,
        id: [u8; 16],
        range: PieceRange,
        token: &str,
        body: Body,
    ) -> Response {
        let upload = match self.upload(id, token, now_seconds()).await {
            Ok(Some(upload)) => upload,
            Ok(None) => return token_refused(),
            Err(e) => return internal(e),
        };
        let mut stream = body.into_data_stream();
        let length = range.bytes.map_or(0, |(from, to)| to - from + 1);
        let unread = length.min(upload.size);
        if upload.complete {
            // The answer to its last piece may have been lost.
            if range.bytes.is_none() && range.size == upload.size {
                return StatusCode::NO_CONTENT.into_response();
            }
            read_out(&mut stream, unread).await;
            return token_refused();
        }
        if let Some(refused) = self.shut_out(app, &upload.uploader, token).await {
            read_out(&mut stream, unread).await;
            return refused;
        }
        if range.size != upload.size || length > PIECE_BYTES {
            read_out(&mut stream, unread).await;
            return status(
                StatusCode::BAD_REQUEST,
                "That piece doesn't fit this upload.",
            );
        }
        let Some((from, to)) = range.bytes else {
            while let Some(chunk) = stream.next().await {
                if chunk.map_or(true, |c| !c.is_empty()) {
                    return status(StatusCode::BAD_REQUEST, "That request takes no body.");
                }
            }
            // All there, but not yet made the file: a server stopped between.
            return if upload.received == upload.size {
                self.finish(id, upload.size).await
            } else {
                stands_at(StatusCode::ACCEPTED, upload.received)
            };
        };
        if from != upload.received {
            read_out(&mut stream, unread).await;
            return stands_at(StatusCode::CONFLICT, upload.received);
        }
        match self.write_piece(id, from, length, &mut stream).await {
            Ok(()) => {}
            Err(Unwritten::Lost) => {
                read_out(&mut stream, unread).await;
                return self.start_again(id, from).await;
            }
            Err(Unwritten::Refused(refused)) => {
                self.tidy(id).await;
                return refused;
            }
        }
        match self.count(id, from, to + 1).await {
            Ok(true) if to + 1 == upload.size => self.finish(id, upload.size).await,
            Ok(true) => stands_at(StatusCode::ACCEPTED, to + 1),
            Ok(false) => self.stands(id).await,
            Err(e) => internal(e),
        }
    }

    /// Writes the `length` bytes of `stream` into the part file at `from`,
    /// and has them on the disk.
    async fn write_piece(
        &self,
        id: [u8; 16],
        from: u64,
        length: u64,
        stream: &mut BodyDataStream,
    ) -> Result<(), Unwritten> {
        let refused = |why| Unwritten::Refused(status(StatusCode::BAD_REQUEST, why));
        // Only the first piece makes the file: a later one whose upload
        // ended meanwhile leaves none behind.
        let opened = tokio::fs::OpenOptions::new()
            .write(true)
            .create(from == 0)
            .open(self.part(&id))
            .await;
        let mut file = match opened {
            Ok(file) => file,
            Err(e) if from > 0 && e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Unwritten::Lost);
            }
            Err(e) => {
                read_out(stream, length).await;
                return Err(Unwritten::Refused(disk_error(e)));
            }
        };
        if let Err(e) = file.seek(SeekFrom::Start(from)).await {
            read_out(stream, length).await;
            return Err(Unwritten::Refused(disk_error(e)));
        }
        let mut written: u64 = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| refused("The upload was cut off."))?;
            if chunk.len() as u64 > length - written {
                return Err(refused("The piece is longer than it says."));
            }
            if let Err(e) = file.write_all(&chunk).await {
                read_out(stream, length - written).await;
                return Err(Unwritten::Refused(disk_error(e)));
            }
            written += chunk.len() as u64;
        }
        if written < length {
            return Err(refused("The piece is shorter than it says."));
        }
        let synced = async {
            file.flush().await?;
            file.sync_all().await?;
            // A new file's name too, or a power cut could lose what is
            // counted.
            if from == 0 {
                tokio::fs::File::open(&self.dir).await?.sync_all().await?;
            }
            Ok::<_, std::io::Error>(())
        };
        synced.await.map_err(|e| Unwritten::Refused(disk_error(e)))
    }

    /// Counts the piece from `from` to `to`, if the upload still stands at
    /// `from`, and gives its token, or its set, more time.
    async fn count(&self, id: [u8; 16], from: u64, to: u64) -> Result<bool, sqlx::Error> {
        let counted = sqlx::query(
            "UPDATE blobs SET received = $3, token_expires =
               CASE WHEN file_set IS NULL THEN LEAST($4, created_at + $5) ELSE token_expires END
             WHERE id = $1 AND received = $2 AND NOT complete AND NOT removed AND NOT doomed",
        )
        .bind(id.as_slice())
        .bind(i(from))
        .bind(i(to))
        .bind(i(now_seconds() + TOKEN_SECONDS))
        .bind(i(TOKEN_MOST_SECONDS))
        .execute(&self.pool)
        .await?;
        let counted = counted.rows_affected() > 0;
        if counted {
            super::sets::touch(&self.pool, &id, now_seconds()).await?;
        }
        Ok(counted)
    }

    /// Makes the part file, all of whose bytes are counted, the blob's file.
    async fn finish(&self, id: [u8; 16], size: u64) -> Response {
        let part = self.part(&id);
        if !tokio::fs::metadata(&part)
            .await
            .is_ok_and(|m| m.len() == size)
        {
            return self.start_again(id, size).await;
        }
        match self.complete(id, &part).await {
            Ok(true) => StatusCode::NO_CONTENT.into_response(),
            Ok(false) => self.stands(id).await,
            Err(e) => internal(e),
        }
    }

    /// The part file no longer holds the `counted` bytes: the upload starts
    /// from the beginning, unless another writer has made the file since.
    async fn start_again(&self, id: [u8; 16], counted: u64) -> Response {
        let reset = sqlx::query(
            "UPDATE blobs SET received = 0 WHERE id = $1 AND received = $2 AND NOT complete",
        )
        .bind(id.as_slice())
        .bind(i(counted))
        .execute(&self.pool)
        .await;
        match reset {
            Ok(_) => self.stands(id).await,
            Err(e) => internal(e),
        }
    }

    /// The answer to a writer another one overtook.
    async fn stands(&self, id: [u8; 16]) -> Response {
        self.tidy(id).await;
        let row: Result<Option<(i64, bool)>, _> = sqlx::query_as(
            "SELECT received, complete FROM blobs WHERE id = $1 AND NOT removed AND NOT doomed",
        )
        .bind(id.as_slice())
        .fetch_optional(&self.pool)
        .await;
        match row {
            Ok(Some((_, true))) => StatusCode::NO_CONTENT.into_response(),
            Ok(Some((at, false))) => stands_at(StatusCode::CONFLICT, at as u64),
            Ok(None) => token_refused(),
            Err(e) => internal(e),
        }
    }

    /// Deletes the part file a writer may have made after its upload ended,
    /// which nothing else would delete if the row is gone.
    async fn tidy(&self, id: [u8; 16]) {
        let counting: Result<bool, _> = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM blobs
             WHERE id = $1 AND NOT complete AND NOT removed AND NOT doomed)",
        )
        .bind(id.as_slice())
        .fetch_one(&self.pool)
        .await;
        if matches!(counting, Ok(false)) {
            // Mostly there is none.
            let _ = tokio::fs::remove_file(self.part(&id)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_content_range_names_bytes_within_the_size_or_asks_where_it_stands() {
        let parse = |text| PieceRange::parse(&HeaderValue::from_static(text));
        let range = |bytes, size| Some(PieceRange { bytes, size });
        assert_eq!(parse("bytes 0-9/20"), range(Some((0, 9)), 20));
        assert_eq!(parse("bytes */20"), range(None, 20));
        for bad in [
            "bytes 9-0/20",
            "bytes 0-20/20",
            "bytes 0-9/*",
            "bytes +0-9/20",
            "bytes -9/20",
            "0-9/20",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
