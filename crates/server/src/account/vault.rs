//! The encrypted vault: what an account's devices keep here for each other.
//! Its items arrive sealed, and the server can open none of them.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_crypto::keys::PublicKey;
use moose_identity::account::RecoveryOrder;
use moose_proto::v1::ErrorCode;
use serde::{Deserialize, Serialize};

use crate::App;
use crate::account::{
    Failure, bearer_hash, check_order, code_name, commit_changed, decode_b64, lock_account,
    signed_in,
};
use crate::json::Json;

const MAX_ITEM_BYTES: usize = 256 * 1024;
const MAX_ITEMS: i64 = 1000;
/// All of a vault's items together: what a key change, which sends the
/// whole vault again, can carry under its request limit.
const MAX_VAULT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultWrite {
    pub item: String,
    pub ciphertext: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultItem {
    pub item: String,
    pub ciphertext: String,
    pub version: i64,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultItems {
    pub items: Vec<VaultItem>,
}

/// Replaces an item. `version` is the version being replaced, 0 for a new
/// item; a mismatch returns 409 with the current item, for the client to
/// merge and retry.
#[derive(Deserialize, Serialize, Debug)]
pub struct VaultPut {
    pub ciphertext: String,
    pub version: i64,
    /// For `wrap/recovery/identity`: the recovery key's order for this
    /// ciphertext (`RecoveryOrder::Account`), unpadded base64url.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultPutResult {
    pub version: i64,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Conflict {
    pub code: String,
    pub message: String,
    pub current: Option<VaultItem>,
}

/// Checks a whole vault sent at once (a new account's, or a key change's):
/// valid item names, each once, within the item, count and total caps.
pub(crate) fn parse_vault(vault: &[VaultWrite]) -> Result<Vec<(String, Vec<u8>)>, Failure> {
    let items = vault
        .iter()
        .map(|w| Ok((check_item(&w.item)?, decode_b64(&w.ciphertext)?)))
        .collect::<Result<Vec<_>, Failure>>()?;
    let total: usize = items.iter().map(|(_, c)| c.len()).sum();
    if items.len() as i64 > MAX_ITEMS
        || items.iter().any(|(_, c)| c.len() > MAX_ITEM_BYTES)
        || total > MAX_VAULT_BYTES
    {
        return Err(Failure::bad_request("The vault is too large."));
    }
    let names: std::collections::BTreeSet<_> = items.iter().map(|(item, _)| item).collect();
    if names.len() != items.len() {
        return Err(Failure::bad_request("Each vault item is named once."));
    }
    Ok(items)
}

fn check_item(item: &str) -> Result<String, Failure> {
    let valid = (1..=128).contains(&item.len())
        && item
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"/_.-".contains(&b));
    if valid {
        Ok(item.to_string())
    } else {
        Err(Failure::bad_request(
            "A vault item name has 1 to 128 lowercase letters, digits or / _ . -",
        ))
    }
}

pub async fn vault_list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<VaultItems>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let rows: Vec<(String, Vec<u8>, i64)> = sqlx::query_as(
        "SELECT item, ciphertext, version FROM vault_items WHERE name = $1 ORDER BY item",
    )
    .bind(&name)
    .fetch_all(&app.pool)
    .await?;
    let items = rows
        .into_iter()
        .map(|(item, ciphertext, version)| VaultItem {
            item,
            ciphertext: B64.encode(ciphertext),
            version,
        })
        .collect();
    Ok(Json(VaultItems { items }))
}

pub async fn vault_put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(item): Path<String>,
    Json(body): Json<VaultPut>,
) -> Result<Response, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let item = check_item(&item)?;
    // Set with the password it opens with, and only with proof of who does:
    // a session alone may not change it.
    if item == "wrap/password" {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "That changes only with the password it belongs to.",
        ));
    }
    let ciphertext = decode_b64(&body.ciphertext)?;
    if ciphertext.len() > MAX_ITEM_BYTES {
        return Err(Failure::bad_request("A vault item holds at most 256 KiB."));
    }
    let mut tx = app.pool.begin().await?;
    // The account's row is locked, so concurrent creates cannot pass the cap.
    lock_account(&mut tx, &name, &headers).await?;
    // The recovery key's own word, which nobody without the key changes.
    if item == "wrap/recovery/identity" {
        let order = RecoveryOrder::Account(&ciphertext);
        let signature = body.recovery.as_deref().unwrap_or_default();
        let session = bearer_hash(&headers)?;
        check_order(&app, &mut tx, &name, order, signature, &session).await?;
    }
    let others: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(length(ciphertext)), 0)::bigint FROM vault_items
         WHERE name = $1 AND item <> $2",
    )
    .bind(&name)
    .bind(&item)
    .fetch_one(&mut *tx)
    .await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(length(ciphertext)), 0)::bigint FROM vault_items WHERE name = $1",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    // A write that doesn't grow the vault is taken even past the cap.
    let after = others as usize + ciphertext.len();
    if after > MAX_VAULT_BYTES && after > total as usize {
        return Err(Failure::bad_request("The vault is full."));
    }
    let written: Option<i64> = if body.version == 0 {
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM vault_items WHERE name = $1")
            .bind(&name)
            .fetch_one(&mut *tx)
            .await?;
        if count >= MAX_ITEMS {
            return Err(Failure::bad_request("The vault is full."));
        }
        sqlx::query_scalar(
            "INSERT INTO vault_items (name, item, ciphertext, version) VALUES ($1, $2, $3, 1)
             ON CONFLICT DO NOTHING RETURNING version",
        )
        .bind(&name)
        .bind(&item)
        .bind(&ciphertext)
        .fetch_optional(&mut *tx)
        .await?
    } else {
        sqlx::query_scalar(
            "UPDATE vault_items SET ciphertext = $3, version = version + 1
             WHERE name = $1 AND item = $2 AND version = $4 RETURNING version",
        )
        .bind(&name)
        .bind(&item)
        .bind(&ciphertext)
        .bind(body.version)
        .fetch_optional(&mut *tx)
        .await?
    };
    if let Some(version) = written {
        let identity: Vec<u8> =
            sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
                .bind(&name)
                .fetch_one(&mut *tx)
                .await?;
        match PublicKey::from_bytes(&identity) {
            Ok(identity) => commit_changed(&app, tx, identity).await?,
            Err(_) => tx.commit().await?,
        }
        return Ok(Json(VaultPutResult { version }).into_response());
    }
    let current: Option<(Vec<u8>, i64)> =
        sqlx::query_as("SELECT ciphertext, version FROM vault_items WHERE name = $1 AND item = $2")
            .bind(&name)
            .bind(&item)
            .fetch_optional(&mut *tx)
            .await?;
    let conflict = Conflict {
        code: code_name(ErrorCode::StaleHead),
        message: "This changed on another device. The app will merge and save again.".into(),
        current: current.map(|(c, version)| VaultItem {
            item: item.clone(),
            ciphertext: B64.encode(c),
            version,
        }),
    };
    Ok((StatusCode::CONFLICT, Json(conflict)).into_response())
}
