//! This server's key, and the card that publishes it.
//!
//! The key is made on the first start and kept in the database, so every
//! process serving the domain signs with the same one.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use moose_crypto::keys::{PublicKey, Purpose, SigningKey};
use moose_proto::Message as _;
use moose_proto::v1 as pb;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::App;
use crate::config::Config;
use crate::error::ServerError;

/// This server's key and card.
pub struct ServerIdentity {
    key: SigningKey,
    /// The signed card, as served.
    card: axum::body::Bytes,
}

impl ServerIdentity {
    /// Reads the server key, making it on the first start, and signs the
    /// card for `config`.
    pub async fn load(pool: &PgPool, config: &Config) -> Result<Self, ServerError> {
        // Processes starting together each offer a key; the first stored
        // is everyone's.
        let offered = SigningKey::generate().to_seed();
        sqlx::query("INSERT INTO server_key (id, seed) VALUES (1, $1) ON CONFLICT (id) DO NOTHING")
            .bind(offered.as_slice())
            .execute(pool)
            .await?;
        let (seed, made_at): (Vec<u8>, i64) = sqlx::query_as(
            "SELECT seed, extract(epoch FROM created_at)::bigint FROM server_key WHERE id = 1",
        )
        .fetch_one(pool)
        .await?;
        let seed: [u8; 32] = seed
            .try_into()
            .map_err(|_| ServerError::Corrupt("the server key is not 32 bytes".into()))?;
        let key = SigningKey::from_seed(&seed);
        let card = pb::ServerCard {
            domain: config.domain.to_string(),
            server_key: key.public().to_vec(),
            version: 1,
            key_made_at: made_at.try_into().unwrap_or(0),
        };
        let card = key
            .sign(Purpose::ServerCard, card.encode_to_vec())
            .encode_to_vec()
            .into();
        Ok(Self { key, card })
    }

    pub fn public(&self) -> PublicKey {
        self.key.public()
    }

    /// What `sign` makes with this server's key.
    pub(crate) fn signs<T>(&self, sign: impl FnOnce(&SigningKey) -> T) -> T {
        sign(&self.key)
    }

    /// A secret only this server has, the same in each of its processes,
    /// for the use `label` names.
    pub(crate) fn secret(&self, label: &[u8]) -> [u8; 32] {
        Sha256::digest([label, &self.key.to_seed()].concat()).into()
    }
}

/// `GET /.well-known/moose/server`: this server's signed card. A page at
/// any origin may read it: the apps' first page, and another server's page that
/// is given this one's name, ask whether a server is here before they open it.
pub async fn card(State(app): State<Arc<App>>) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/x-protobuf"),
            (header::CACHE_CONTROL, "max-age=3600"),
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
        ],
        app.server.card.clone(),
    )
        .into_response()
}
