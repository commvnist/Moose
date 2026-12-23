//! Server networks: servers whose operators agreed to keep copies of each
//! other's conversations.
//!
//! One server keeps a network's list (`MOOSE_NETWORK_SERVERS`): the
//! network's id is that server's key, and the list (`Network`), signed
//! with it, names it and the servers its operator listed; it is signed
//! again only when they change (stored in `network_lists`). Another server
//! joins by the network's invite (`MOOSE_NETWORK`,
//! `moose-network:{id}#{keeper}`), which its operator pastes: it reads
//! the list from the keeper at start and every 10 minutes, keeps the
//! newest the id's key signed (`network_lists`, so a restart while the
//! keeper is down keeps the network), and its card names the id. Two
//! servers are network peers while the list this server holds names both
//! and the other's card names the network (read as cards are, within the
//! hour).
//!
//! A conversation hosted here whose log names a network peer among the
//! servers keeping copies of it (`ReplicaSet`) is listed to that peer
//! (`GET /v1/peer/replicas`), which asks each of its peers every 30
//! seconds and copies each conversation it doesn't hold yet from its hub
//! as a replica (moves.rs, replicas.rs), within the bounds a member's home
//! keeps one, charged to the hub.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use futures_util::StreamExt as _;
use moose_core::address::Host;
use moose_core::keys::{PublicKey, Purpose};
use moose_proto::Message as _;
use moose_proto::v1 as pb;
use sqlx::PgPool;

use crate::account::Failure;
use crate::config::{Config, NetworkConfig};
use crate::error::ServerError;
use crate::gateway::client_ip;
use crate::limits::Episodes;
use crate::servers::Answer;
use crate::{App, community, moves, peer};

/// How often a server that joined a network reads its list again.
const READ_EVERY: Duration = Duration::from_secs(600);
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// A list's largest size: 1,000 servers' domains fit well within it.
const LIST_MAX_BYTES: usize = 256 * 1024;

impl peer::Page for pb::PeerReplicas {
    /// Each names a conversation by a hash of 32 bytes.
    const ROWS: usize = LIST_MAX_BYTES / 32;
}
/// Peers asked at once which conversations to copy, so a slow one doesn't
/// hold up the copies from the rest.
const PEERS_AT_ONCE: usize = 4;
/// How long one peer's conversations are begun to be copied in one round.
const FROM_ONE_FOR: Duration = Duration::from_secs(60);
/// Conversations in one answer to a peer asking which to copy.
const REPLICAS_PAGE: i64 = 1000;
const INVITE_SCHEME: &str = "moose-network:";

/// A network's invite: its id, the key of the server keeping its list,
/// and that server's domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub id: PublicKey,
    pub keeper: Host,
}

impl Invite {
    /// Reads `moose-network:{id}#{keeper}`, the id a 32-byte key in
    /// base64url without padding; `None` for anything else.
    pub fn parse(text: &str) -> Option<Invite> {
        let (id, keeper) = text.trim().strip_prefix(INVITE_SCHEME)?.split_once('#')?;
        let id = PublicKey::from_bytes(&B64.decode(id).ok()?).ok()?;
        Some(Invite {
            id,
            keeper: Host::parse(keeper).ok()?,
        })
    }
}

impl std::fmt::Display for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{INVITE_SCHEME}{}#{}",
            B64.encode(self.id.as_bytes()),
            self.keeper
        )
    }
}

/// The id of the network `config` puts this server in, whose key is
/// `key`: its own key's for a network it keeps.
pub fn id_of(config: &Config, key: &PublicKey) -> Option<String> {
    match config.network.as_ref()? {
        NetworkConfig::Keep(_) => Some(B64.encode(key.as_bytes())),
        NetworkConfig::Join(invite) => Some(B64.encode(invite.id.as_bytes())),
    }
}

/// The invite to the network this server keeps, for `moosed
/// network-invite`; `None` where it keeps none.
pub async fn invite(config: &Config) -> Result<Option<String>, ServerError> {
    if !matches!(config.network, Some(NetworkConfig::Keep(_))) {
        return Ok(None);
    }
    let pool = crate::db::connect(&config.database_url).await?;
    let server = crate::servers::ServerIdentity::load(&pool, config).await?;
    Ok(Some(
        Invite {
            id: server.public(),
            keeper: config.domain.clone(),
        }
        .to_string(),
    ))
}

/// A list this server holds: as signed, and what it says.
pub(crate) struct Held {
    signed: Vec<u8>,
    version: u64,
    pub servers: BTreeSet<Host>,
}

/// Whether another server is a network peer of this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shared {
    Yes,
    No,
    /// Its card couldn't be read: neither taken as a peer nor given up.
    Unknown,
}

/// The network this server is in, and the list it holds.
pub struct Network {
    /// The network's id and key; `None` in no network.
    id: Option<(String, PublicKey)>,
    keeper: Option<Host>,
    held: RwLock<Option<Held>>,
}

impl Network {
    /// The network `config` names: a list kept here is the one stored if
    /// it names the servers configured, else signed now with `server`'s
    /// key and stored; one joined is the newest stored, read again by
    /// [`follow`].
    pub async fn load(
        pool: &PgPool,
        config: &Config,
        server: &crate::servers::ServerIdentity,
    ) -> Result<Self, ServerError> {
        let none = || Network {
            id: None,
            keeper: None,
            held: RwLock::new(None),
        };
        let Some(network) = &config.network else {
            return Ok(none());
        };
        let (key, keeper) = match network {
            NetworkConfig::Keep(_) => (server.public(), None),
            NetworkConfig::Join(invite) => (invite.id, Some(invite.keeper.clone())),
        };
        let id = B64.encode(key.as_bytes());
        let stored = stored_list(pool, &id, &key).await?;
        let held = match network {
            NetworkConfig::Keep(listed) => {
                let mut servers = listed.clone();
                servers.insert(config.domain.clone());
                Some(keep(pool, &id, server, servers, stored).await?)
            }
            NetworkConfig::Join(_) => stored,
        };
        Ok(Network {
            id: Some((id, key)),
            keeper,
            held: RwLock::new(held),
        })
    }

    /// Whether the list this server holds names `host`.
    pub fn lists(&self, host: &Host) -> bool {
        self.held
            .read()
            .expect("network lock")
            .as_ref()
            .is_some_and(|h| h.servers.contains(host))
    }

    /// The servers the list held names, but this one.
    pub(crate) fn listed(&self, here: &Host) -> Vec<Host> {
        self.held
            .read()
            .expect("network lock")
            .as_ref()
            .map_or_else(Vec::new, |h| {
                h.servers.iter().filter(|s| *s != here).cloned().collect()
            })
    }

    /// Whether `host` is a network peer of this server: both on the list
    /// held, and `host`'s card names the network. This server is its own.
    pub async fn shares(&self, app: &App, host: &Host) -> Shared {
        let Some((id, _)) = &self.id else {
            return Shared::No;
        };
        if !self.lists(&app.config.domain) || !self.lists(host) {
            return Shared::No;
        }
        if *host == app.config.domain {
            return Shared::Yes;
        }
        match app.peers.card(host, false).await {
            Ok(card) if card.networks.contains(id) => Shared::Yes,
            Ok(_) => Shared::No,
            Err(e) => {
                tracing::info!(error = %e, peer = %host, "whether a server is in this server's network couldn't be read");
                Shared::Unknown
            }
        }
    }

    /// This server's network peers now.
    pub async fn peers(&self, app: &App) -> Vec<Host> {
        let mut peers = Vec::new();
        for host in self.listed(&app.config.domain) {
            if self.shares(app, &host).await == Shared::Yes {
                peers.push(host);
            }
        }
        peers
    }

    /// Reads the list again from its keeper, keeping it if the network's
    /// key signed it and it is no older than the one held.
    async fn read_again(&self, app: &App) -> Result<(), String> {
        let (Some((id, key)), Some(keeper)) = (&self.id, &self.keeper) else {
            return Ok(());
        };
        let Answer { status, body, .. } = app
            .peers
            .get_public(
                keeper,
                "/.well-known/moose/network",
                READ_TIMEOUT,
                LIST_MAX_BYTES,
            )
            .await?;
        if status != reqwest::StatusCode::OK {
            return Err(format!("{keeper} answered {status}"));
        }
        let read = read_list(&body, id, key)?;
        if let Some(h) = self.held.read().expect("network lock").as_ref()
            && h.version > read.version
        {
            // Another of the keeper's processes signed the same servers
            // later: nothing changed.
            if h.servers == read.servers {
                return Ok(());
            }
            return Err(format!("{keeper} served a list older than the one held"));
        }
        sqlx::query(
            "INSERT INTO network_lists (id, signed, version) VALUES ($1, $2, $3)
             ON CONFLICT (id) DO UPDATE SET signed = $2, version = $3, read_at = now()
             WHERE network_lists.version <= $3",
        )
        .bind(id)
        .bind(&read.signed)
        .bind(i64::try_from(read.version).unwrap_or(i64::MAX))
        .execute(&app.pool)
        .await
        .map_err(|e| e.to_string())?;
        *self.held.write().expect("network lock") = Some(read);
        Ok(())
    }
}

/// The list of network `id` stored here, if `key` signed it.
async fn stored_list(
    pool: &PgPool,
    id: &str,
    key: &PublicKey,
) -> Result<Option<Held>, ServerError> {
    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT signed FROM network_lists WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(stored.and_then(|s| match read_list(&s, id, key) {
        Ok(held) => Some(held),
        Err(e) => {
            tracing::error!(error = %e, "the stored network list doesn't verify; replaced by the next read or signed");
            None
        }
    }))
}

/// The list this server keeps, naming `servers`: the one stored if it
/// names the same servers, so every process serves one version and a
/// restart signs none; else signed now, newer than the one stored, and
/// stored. Processes starting together with a changed list may each sign
/// one, naming the same servers: the newest is stored, and a joined server
/// reading an older one keeps what it holds.
async fn keep(
    pool: &PgPool,
    id: &str,
    server: &crate::servers::ServerIdentity,
    servers: BTreeSet<Host>,
    stored: Option<Held>,
) -> Result<Held, ServerError> {
    if let Some(held) = stored.as_ref().filter(|h| h.servers == servers) {
        return Ok(Held {
            signed: held.signed.clone(),
            version: held.version,
            servers,
        });
    }
    let version =
        crate::gateway::now_seconds().max(stored.map_or(0, |h| h.version.saturating_add(1)));
    let list = pb::Network {
        id: id.to_string(),
        servers: servers.iter().map(Host::to_string).collect(),
        version,
    };
    let signed = server
        .sign(Purpose::NetworkList, list.encode_to_vec())
        .encode_to_vec();
    sqlx::query(
        "INSERT INTO network_lists (id, signed, version) VALUES ($1, $2, $3)
         ON CONFLICT (id) DO UPDATE SET signed = $2, version = $3, read_at = now()
         WHERE network_lists.version <= $3",
    )
    .bind(id)
    .bind(&signed)
    .bind(i64::try_from(version).unwrap_or(i64::MAX))
    .execute(pool)
    .await?;
    Ok(Held {
        signed,
        version,
        servers,
    })
}

/// The list in `signed`, if `key` signed it for the network `id`.
pub(crate) fn read_list(signed: &[u8], id: &str, key: &PublicKey) -> Result<Held, String> {
    let outer = pb::Signed::decode(signed).map_err(|e| e.to_string())?;
    key.verify(Purpose::NetworkList, &outer)
        .map_err(|_| "the list isn't signed by the network's key".to_string())?;
    let list = pb::Network::decode(outer.body.as_slice()).map_err(|e| e.to_string())?;
    if list.id != id {
        return Err(format!("the list is of network {:?}", list.id));
    }
    let servers = list
        .servers
        .iter()
        .map(|s| Host::parse(s).map_err(|_| format!("the list names {s:?}")))
        .collect::<Result<_, _>>()?;
    Ok(Held {
        signed: signed.to_vec(),
        version: list.version,
        servers,
    })
}

/// Reads the list of a network joined again every 10 minutes (every
/// round while it can't be read), and asks each network peer every
/// `network_every` which conversations to copy, for as long as the
/// server runs.
pub async fn follow(app: Arc<App>) {
    if app.network.id.is_none() {
        return;
    }
    let mut read_at: Option<Instant> = None;
    let full = Episodes::default();
    let mut tick = tokio::time::interval(app.config.network_every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if read_at.is_none_or(|at| at.elapsed() >= READ_EVERY) {
            match app.network.read_again(&app).await {
                Ok(()) => read_at = Some(Instant::now()),
                Err(e) => {
                    tracing::warn!(error = %e, "the network's list couldn't be read from its keeper; trying again shortly");
                }
            }
        }
        if app.config.replicas {
            futures_util::stream::iter(app.network.peers(&app).await)
                .for_each_concurrent(PEERS_AT_ONCE, async |peer| {
                    copy_from(&app, &peer, &full).await;
                })
                .await;
        }
    }
}

/// Starts copying each conversation `peer` lists for this server that
/// isn't held here yet. A peer at the limit of copies is warned of once
/// (`full`).
async fn copy_from(app: &Arc<App>, peer: &Host, full: &Episodes<Host>) {
    let began = Instant::now();
    // The operator put both in this network.
    let listed = peer::pull_granted::<pb::PeerReplicas>(
        app,
        peer,
        "/v1/peer/replicas",
        crate::doors::Give::IfTold,
        None,
        READ_TIMEOUT,
        LIST_MAX_BYTES,
    )
    .await;
    let listed = match listed {
        Ok(listed) => listed.replicas,
        Err(e) => {
            tracing::info!(error = %e, peer = %peer, "a network peer didn't say which conversations to copy; asked again shortly");
            return;
        }
    };
    if listed.is_empty() {
        return;
    }
    let held: Result<Vec<i64>, _> =
        sqlx::query_scalar("SELECT moved_space FROM spaces WHERE moved_from = $1")
            .bind(peer.to_string())
            .fetch_all(&app.pool)
            .await;
    let held: BTreeSet<u64> = match held {
        Ok(held) => held.into_iter().map(|s| s as u64).collect(),
        Err(e) => {
            tracing::warn!(error = %e, "the copies held couldn't be read; asked again shortly");
            return;
        }
    };
    // A log whose copy here follows another hub is not copied again from
    // `peer`: the copy follows a move in its hub's log, or a failover it is
    // told of (failover.rs), and a second copy would name the same hub
    // once it did. `peer` may list a log it no longer hosts, too, until it
    // learns of a failover that left it.
    let following: Result<Vec<Vec<u8>>, _> = sqlx::query_scalar(
        "SELECT moved_root FROM spaces
         WHERE replica AND moved_root IS NOT NULL AND moved_from <> $1",
    )
    .bind(peer.to_string())
    .fetch_all(&app.pool)
    .await;
    let following: BTreeSet<Vec<u8>> = match following {
        Ok(roots) => roots.into_iter().collect(),
        Err(e) => {
            tracing::warn!(error = %e, "the copies held couldn't be read; asked again shortly");
            return;
        }
    };
    let mut lacked = listed;
    lacked.retain(|r| !held.contains(&r.space) && !following.contains(&r.root_hash));
    // Each copy started reads the conversation's whole log first: none is
    // tried while every copy place is taken, nor past the 500 copies a
    // peer may have kept here (counting those kept for members too).
    if held.len() >= crate::spaces::MAX_SPACES_PER_CREATOR as usize {
        if !lacked.is_empty() && full.first(peer.clone(), Instant::now()) {
            tracing::warn!(peer = %peer, lacked = lacked.len(), "this server holds 500 copies of a network peer's conversations, the most it keeps for one: the rest have no copy here");
        }
        return;
    }
    for r in lacked {
        if app.copies.available_permits() == 0 || began.elapsed() > FROM_ONE_FOR {
            return;
        }
        let Ok(root) = <[u8; 32]>::try_from(r.root_hash.as_slice()) else {
            continue;
        };
        if let Err(e) = moves::keep_for_network(app, peer, r.space, root).await {
            tracing::info!(error = ?e, peer = %peer, space = r.space, "a network peer's conversation isn't copied yet; asked again shortly");
        }
    }
}

/// `GET /.well-known/moose/network`: the list of this server's network
/// as signed by its keeper. Any site may read it.
pub async fn list(State(app): State<Arc<App>>) -> Response {
    let signed = app
        .network
        .held
        .read()
        .expect("network lock")
        .as_ref()
        .map(|h| h.signed.clone());
    match signed {
        Some(signed) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/x-protobuf"),
                (header::CACHE_CONTROL, "max-age=600"),
            ],
            signed,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `GET /v1/network`: this server's network peers now, as
/// `{"servers": [domain, ...]}` (none in no network), for an app turning
/// on copies of a conversation hosted here on them. Any site may read it;
/// rate-limited per client network.
pub async fn servers(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    let ip = client_ip(app.config.behind_proxy, addr, &headers);
    app.probe_limits
        .take(&community::prefix(ip), Instant::now())
        .map_err(Failure::limited)?;
    let servers: Vec<String> = if app.config.replicas {
        let mut peers = app.network.peers(&app).await;
        peers.sort();
        peers.iter().map(Host::to_string).collect()
    } else {
        Vec::new()
    };
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "servers": servers })),
    )
        .into_response())
}

/// `GET /v1/peer/replicas`: the spaces hosted here (this server's
/// community and its conversations) whose logs name the asking server
/// among those keeping copies, to a network peer.
pub async fn replicas(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let ip = client_ip(app.config.behind_proxy, addr, &headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let asker = peer::authenticate(&app, ip, "GET", path, &headers, &[]).await?;
    if app.network.shares(&app, &asker).await != Shared::Yes {
        return Err(peer::not_named("a server outside this server's network"));
    }
    let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT r.space, l.hash FROM space_replicas r
         JOIN spaces s ON s.id = r.space AND s.landed
         JOIN governance_log l ON l.space = r.space AND l.sequence = 0
         WHERE r.domain = $1 ORDER BY r.space LIMIT $2",
    )
    .bind(asker.to_string())
    .bind(REPLICAS_PAGE)
    .fetch_all(&app.pool)
    .await
    .map_err(ServerError::from)?;
    let mut replicas: Vec<pb::PeerReplica> = rows
        .into_iter()
        .map(|(space, root_hash)| pb::PeerReplica {
            space: space as u64,
            root_hash,
        })
        .collect();
    // This server's own community, which no row indexes, first.
    if let Some(root_hash) = app.community.root_naming_keeper(&asker).await {
        replicas.insert(
            0,
            pb::PeerReplica {
                space: 0,
                root_hash: root_hash.to_vec(),
            },
        );
    }
    Ok(peer::answer(pb::PeerReplicas { replicas }))
}
