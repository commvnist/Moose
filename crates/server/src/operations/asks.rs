//! The owner's two buttons: a backup now, and the next version tonight. This
//! process can do neither. It writes a byte into one of two files the machine
//! made for it (`MOOSE_HOST_ASKED`), which can't make, rename or delete any
//! there. The machine sees that a file isn't empty, never reads what is in it,
//! and decides itself whether, when and what it does (deploy/install.sh, and
//! crates/host/src/tick.rs, which takes one byte and no more for a wish).

use std::io::Write;
use std::path::PathBuf;

use moose_proto::v1::{ErrorCode, HostWish};

use crate::App;
use crate::community::Failure;
use crate::config::Config;
use crate::error::ApiError;

fn file(wish: HostWish) -> Option<&'static str> {
    match wish {
        HostWish::Backup => Some("backup"),
        HostWish::Update => Some("update"),
        HostWish::Unspecified => None,
    }
}

fn path(config: &Config, name: &str) -> Option<PathBuf> {
    Some(config.host_asked.as_ref()?.join(name))
}

/// Whether `wish` was asked for and the machine hasn't done it yet.
pub(crate) fn is_open(config: &Config, wish: HostWish) -> bool {
    file(wish)
        .and_then(|name| path(config, name))
        .and_then(|path| std::fs::metadata(path).ok())
        .is_some_and(|file| file.is_file() && file.len() > 0)
}

/// Asks the machine for `wish`, given as the number the app sent. Whether the
/// one who asks may is for the caller to see to.
pub(crate) async fn ask(app: &App, wish: i32) -> Result<(), Failure> {
    let Some(name) = HostWish::try_from(wish).ok().and_then(file) else {
        return Err(ApiError::malformed().into());
    };
    let deaf = || {
        ApiError::new(
            ErrorCode::Unavailable,
            "The server's machine doesn't take this from the app. Use the command.",
        )
    };
    if !crate::host::machine(app).await.hears {
        return Err(deaf().into());
    }
    let taken: Option<String> = sqlx::query_scalar(
        "INSERT INTO host_asks AS h (wish, asked_at) VALUES ($1, now())
         ON CONFLICT (wish) DO UPDATE SET asked_at = now()
         WHERE h.asked_at <= now() - interval '1 hour' OR h.asked_at > now()
         RETURNING wish",
    )
    .bind(name)
    .fetch_optional(&app.pool)
    .await?;
    if taken.is_none() {
        return Err(ApiError::new(
            ErrorCode::RateLimited,
            "That was asked for less than an hour ago.",
        )
        .into());
    }
    let handed = path(&app.config, name).map(|path| {
        // One that isn't there isn't made: then the machine wouldn't look.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)?;
        file.write_all(b"1")
    });
    match handed {
        Some(Ok(())) => return Ok(()),
        Some(Err(e)) => {
            tracing::warn!(error = %e, "what the owner asked for couldn't be handed to the machine");
        }
        None => {}
    }
    // It wasn't asked for, so it may be again.
    sqlx::query("DELETE FROM host_asks WHERE wish = $1")
        .bind(name)
        .execute(&app.pool)
        .await?;
    Err(deaf().into())
}
