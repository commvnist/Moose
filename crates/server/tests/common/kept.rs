//! Conversations whose members are at home on different servers, and
//! the replicas their homes keep: shared by the replica and relay tests.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use moose_core::address::Host;
use moose_server::media::{CopiedFile, Noted};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use super::*;

/// A conversation on `a` that Alice (homed at a.example) started with
/// Bob (homed at b.example), with a text channel; each connected to `a`.
pub struct Conversation {
    pub space: u64,
    pub root: Vec<u8>,
    pub channel: u64,
    pub alice: Person,
    pub bob: Person,
    pub at_a_alice: Client,
}

pub async fn conversation(a: &TestServer, kind: pb::SpaceKind) -> Conversation {
    let alice = Person::new();
    let (mut at_a_alice, _) =
        Client::login_with(a, &alice, alice.document_at("alice@a.example", 1)).await;
    make_home_account(a, &alice, "alice").await;
    let space = at_a_alice.create_space(kind).await.unwrap();
    at_a_alice.open_space(space).await.unwrap();
    let found = sign_entry(
        &alice.identity,
        0,
        None,
        now(),
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(alice.document_at("alice@a.example", 1)),
            kind: kind.into(),
        }),
    );
    let root = entry_hash(&found).to_vec();
    at_a_alice.submit(found).await.unwrap();
    let text = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = at_a_alice.entry(&alice.identity, text).await;
    let channel = at_a_alice.submit(entry).await.unwrap().sequence;
    let bob = Person::new();
    join_by_invite(a, &mut at_a_alice, &alice, &bob, "bob@b.example").await;
    Conversation {
        space,
        root,
        channel,
        alice,
        bob,
        at_a_alice,
    }
}

/// `person`, at `address`, joins the conversation `inviter` has open on
/// `a` by an invite made for them.
pub async fn join_by_invite(
    a: &TestServer,
    inviter_client: &mut Client,
    inviter: &Person,
    person: &Person,
    address: &str,
) {
    let code = person.id().as_bytes()[..8].to_vec();
    let entry = inviter_client
        .entry(&inviter.identity, invite_for(&code, person))
        .await;
    inviter_client.submit(entry).await.unwrap();
    let (mut client, _) = Client::login_with(a, person, person.document_at(address, 1)).await;
    client.open_space(inviter_client.space).await.unwrap();
    let joined = Change::Join(pb::Join {
        invite_code: code,
        identity_document: Some(person.document_at(address, 1)),
        ..Default::default()
    });
    let entry = client.entry(&person.identity, joined).await;
    client.submit(entry).await.unwrap();
}

/// `person` signed in at `server`, their home, where they have an account.
pub async fn at_home(server: &TestServer, person: &Person, address: &str) -> Client {
    let (client, _) = Client::login_with(server, person, person.document_at(address, 1)).await;
    let name = address.split('@').next().unwrap();
    make_home_account(server, person, name).await;
    client
}

/// `KeepReplica` on space 0 of `client`'s server.
pub async fn keep(
    client: &mut Client,
    from: &str,
    space: u64,
    root: &[u8],
) -> Result<pb::ReplicaState, pb::Error> {
    client.space = 0;
    let request = Request::KeepReplica(pb::KeepReplica {
        from: from.into(),
        space,
        root_hash: root.to_vec(),
    });
    client.request(request).await.map(|r| match r {
        Reply::ReplicaState(s) => s,
        other => panic!("unexpected reply {other:?}"),
    })
}

/// How long to wait for what servers do by themselves: on a busy machine a
/// server's card may not be read in its 3 seconds, and isn't read again for
/// a minute then.
const UNTIL: Duration = Duration::from_secs(180);

/// Asks until the replica is complete; its id at the client's server.
pub async fn until_kept(client: &mut Client, from: &str, space: u64, root: &[u8]) -> u64 {
    let started = Instant::now();
    loop {
        let state = keep(client, from, space, root).await.unwrap();
        if state.state == pb::replica_state::State::Ready as i32 {
            return state.space;
        }
        assert!(
            started.elapsed() < UNTIL,
            "the replica wasn't complete within {UNTIL:?}: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Asks by `MoveSpace` until the copy is complete, and may be moved to; its
/// id at the client's server.
pub async fn until_ready_to_move(client: &mut Client, from: &str, space: u64, root: &[u8]) -> u64 {
    let started = Instant::now();
    loop {
        client.space = 0;
        let ask = Request::MoveSpace(pb::MoveSpace {
            from: from.into(),
            space,
            root_hash: root.to_vec(),
            grant: None,
        });
        let Reply::MoveState(state) = client.request(ask).await.unwrap() else {
            panic!("not how far the copy got");
        };
        if state.state == pb::move_state::State::Ready as i32 {
            return state.space;
        }
        assert!(started.elapsed() < UNTIL, "{state:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `person`, on `client` with the conversation open, moves it to its copy
/// `space` at `to`; again, as an app does, while that has yet to hear the
/// log's last entry.
pub async fn move_there(client: &mut Client, person: &Person, to: &str, space: u64) {
    let started = Instant::now();
    loop {
        let moved = Change::HubMove(pb::HubMove {
            space,
            to_domain: to.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: client.head().await.sequence,
            reachability: vec![],
        });
        let entry = client.entry(&person.identity, moved).await;
        match client.submit(entry).await {
            Err(e) if e.code == pb::ErrorCode::SpaceMoving as i32 => {
                assert!(started.elapsed() < UNTIL, "{e:?}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            done => {
                done.unwrap();
                return;
            }
        }
    }
}

/// Waits until `check` holds, for at most [`UNTIL`].
pub async fn until<F: std::future::Future<Output = bool>>(
    what: &str,
    mut check: impl FnMut() -> F,
) {
    let started = Instant::now();
    while !check().await {
        assert!(
            started.elapsed() < UNTIL,
            "{what} didn't happen within {UNTIL:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Takes `server`'s log away, as `away`, with the next conversation that
/// lands there: the first thing read after it fails.
pub async fn fail_after_landing(server: &TestServer) {
    for fails in [
        "CREATE FUNCTION fail() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN ALTER TABLE governance_log RENAME TO away; RETURN NULL; END $$",
        "CREATE CONSTRAINT TRIGGER fail AFTER UPDATE ON spaces DEFERRABLE INITIALLY DEFERRED
         FOR EACH ROW WHEN (NEW.landed AND NOT OLD.landed) EXECUTE FUNCTION fail()",
    ] {
        sqlx::query(fails).execute(&server.pool).await.unwrap();
    }
}

pub fn stop(server: &mut TestServer) {
    let _ = server.stop.take().unwrap().send(());
    server.task.abort();
}

/// [`stored_traffic`] in `space` from id 100 on, its file (tag 7) counted
/// as an upload's is.
pub async fn stored_file(server: &TestServer, space: u64) {
    stored_traffic(server, space, 100, 7).await;
    sqlx::query("UPDATE media_usage SET bytes = bytes + 4")
        .execute(&server.pool)
        .await
        .unwrap();
}

/// What a member can do with a server of their own: `server` hosts `log`,
/// of kind `kind`, as its space `space`, with [`stored_file`]'s messages.
pub async fn shows_as_its_own(
    server: &TestServer,
    space: u64,
    kind: pb::SpaceKind,
    log: &[Signed],
) {
    sqlx::query("INSERT INTO spaces (id, creator, kind) VALUES ($1, $2, $3)")
        .bind(space as i64)
        .bind([1u8; 32].as_slice())
        .bind(kind as i32 as i16)
        .execute(&server.pool)
        .await
        .unwrap();
    store_log(server, space, log).await;
    stored_file(server, space).await;
    server.app.spaces.land(space).await.unwrap();
}

pub async fn store_log(server: &TestServer, space: u64, log: &[Signed]) {
    for (sequence, entry) in log.iter().enumerate() {
        sqlx::query(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($1, $2, $3, $4)",
        )
        .bind(space as i64)
        .bind(sequence as i64)
        .bind(entry_hash(entry).as_slice())
        .bind(entry.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    }
}

/// Where `server` keeps the file [`stored_file`] stores.
pub fn file_of(server: &TestServer) -> std::path::PathBuf {
    server.app.config.media_dir.join("07".repeat(16))
}

/// The space holding that file and the message carrying it, as `server`
/// has them after a media sweep; nothing once it is deleted.
pub async fn holds_file(server: &TestServer) -> Option<(u64, Option<i64>)> {
    server.app.media.sweep(now()).await.unwrap();
    let row: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT space, message FROM blobs WHERE id = $1")
            .bind([7u8; 16].as_slice())
            .fetch_optional(&server.pool)
            .await
            .unwrap();
    assert_eq!(row.is_some(), file_of(server).exists());
    row.map(|(space, message)| (space as u64, message))
}

/// Notes in `space` of `server`, a copy holding the message `listed` names,
/// that it lacks that file.
pub async fn note(server: &TestServer, space: u64, listed: &pb::PeerBlob) {
    let mut tx = server.pool.begin().await.unwrap();
    let noted = server.app.media.note_missing(&mut tx, space, listed).await;
    assert_eq!(noted.unwrap(), Noted::Missing);
    tx.commit().await.unwrap();
}

/// [`note`], then `bytes` as what its hub sent for it.
pub async fn bring(server: &TestServer, space: u64, listed: &pb::PeerBlob, bytes: &[u8]) {
    note(server, space, listed).await;
    let part = server.app.media.copy_part(&listed.id, space as i64);
    std::fs::write(&part, bytes).unwrap();
    let stored = server.app.media.store_copy(space, listed, &part, None);
    assert_eq!(stored.await.unwrap(), CopiedFile::Stored);
}

/// Forwards each connection `listener` takes to `target` while the link
/// is up; once `cut`, refuses new connections and drops open ones.
fn link(listener: TcpListener, target: SocketAddr, cut: &watch::Sender<bool>) {
    let watching = cut.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut inbound, _)) = listener.accept().await else {
                return;
            };
            let mut down = watching.subscribe();
            if *down.borrow() {
                continue;
            }
            tokio::spawn(async move {
                let Ok(mut outbound) = TcpStream::connect(target).await else {
                    return;
                };
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound) => {}
                    _ = down.wait_for(|cut| *cut) => {}
                }
            });
        }
    });
}

/// Servers `domains`, each `(from, to)` of `links` reaching `to` only
/// through a link the test cuts (all at once); each takes a failover once
/// its replica's hub was out of reach for a second.
pub async fn servers_linking(
    domains: &[&str],
    links: &[(&str, &str)],
) -> (Vec<TestServer>, watch::Sender<bool>) {
    servers_linking_with(domains, links, |_, _, _| {}).await
}

/// As [`servers_linking`], each server further set by `more`, which may
/// set the failover's wait back.
pub async fn servers_linking_with(
    domains: &[&str],
    links: &[(&str, &str)],
    more: impl Fn(usize, &[TestServer], &mut Config),
) -> (Vec<TestServer>, watch::Sender<bool>) {
    let mut fronts = Vec::new();
    for _ in links {
        fronts.push(TcpListener::bind("127.0.0.1:0").await.unwrap());
    }
    let origins: Vec<webauthn_rs::prelude::Url> = fronts
        .iter()
        .map(|f| {
            format!("http://{}", f.local_addr().unwrap())
                .parse()
                .unwrap()
        })
        .collect();
    let all = servers_each(domains, |i, started, c| {
        c.failover_after = Duration::from_secs(1);
        more(i, started, c);
        for ((from, to), origin) in links.iter().zip(&origins) {
            if c.domain.to_string() == *from {
                c.peer_origins
                    .insert(Host::parse(to).unwrap(), origin.clone());
            }
        }
    })
    .await;
    let (cut, _) = watch::channel(false);
    for ((_, to), front) in links.iter().zip(fronts) {
        let target = domains.iter().position(|d| d == to).unwrap();
        link(front, all[target].addr, &cut);
    }
    until_networks_held(&all).await;
    (all, cut)
}

/// The path of a request, and the door that came with it.
type Asked = (String, Option<String>);
/// What a request for a path is answered in place of the body given.
type Changing = Box<dyn FnMut(&str, Vec<u8>) -> Vec<u8> + Send>;

/// What a [`Recorder`] does to one request's answer instead of passing it on.
pub enum Meant {
    /// No answer from the server behind.
    Fails,
    /// The connection is lost after this many bytes of the body.
    CutAfter(usize),
    /// Nothing more comes after this many bytes, and the connection stays.
    Silent(usize),
    /// The body comes in this many pieces, each after this long.
    Slowly(usize, Duration),
    /// The body, and then bytes for ever.
    Endless,
}
type Meddling = Box<dyn FnMut(&str) -> Option<Meant> + Send>;
type Ranged = (String, Option<String>);

/// `body` as `meant` has it arrive.
fn meddled(body: Vec<u8>, meant: &Meant) -> axum::body::Body {
    use futures_util::StreamExt as _;
    type Piece = std::io::Result<Vec<u8>>;
    let at_once = Duration::ZERO;
    let pieces: Vec<(Duration, Piece)> = match *meant {
        Meant::Fails | Meant::Endless => vec![(at_once, Ok(body))],
        Meant::CutAfter(n) => vec![
            (at_once, Ok(body[..n].to_vec())),
            // What was sent is on its way before the connection goes.
            (
                Duration::from_millis(300),
                Err(std::io::Error::other("cut")),
            ),
        ],
        Meant::Silent(n) => vec![(at_once, Ok(body[..n].to_vec()))],
        Meant::Slowly(pieces, every) => body
            .chunks(body.len().div_ceil(pieces))
            .map(|piece| (every, Ok(piece.to_vec())))
            .collect(),
    };
    let stream = futures_util::stream::iter(pieces).then(|(wait, piece)| async move {
        tokio::time::sleep(wait).await;
        piece
    });
    match meant {
        Meant::Silent(_) => {
            axum::body::Body::from_stream(stream.chain(futures_util::stream::pending()))
        }
        Meant::Endless => {
            let more = futures_util::stream::repeat_with(|| Ok(vec![0; 1024]));
            let more = more.then(|piece: Piece| async {
                tokio::time::sleep(Duration::from_millis(5)).await;
                piece
            });
            axum::body::Body::from_stream(stream.chain(more))
        }
        _ => axum::body::Body::from_stream(stream),
    }
}

/// Stands between servers and notes what each request asks for, and the
/// door that came with it.
#[derive(Clone)]
pub struct Recorder {
    pub origin: webauthn_rs::prelude::Url,
    asked: Arc<Mutex<Vec<Asked>>>,
    /// Where requests go on to; without one, each is answered as by a proxy
    /// whose server is off.
    behind: Arc<Mutex<Option<webauthn_rs::prelude::Url>>>,
    changing: Arc<Mutex<Option<Changing>>>,
    meddling: Arc<Mutex<Option<Meddling>>>,
    /// Each request's path and its `Range`.
    ranges: Arc<Mutex<Vec<Ranged>>>,
}

impl Recorder {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let recorder = Self {
            origin: format!("http://{}", listener.local_addr().unwrap())
                .parse()
                .unwrap(),
            asked: Arc::default(),
            behind: Arc::default(),
            changing: Arc::default(),
            meddling: Arc::default(),
            ranges: Arc::default(),
        };
        let noting = recorder.clone();
        let router = axum::Router::new()
            .fallback(move |request: axum::extract::Request| noting.clone().pass(request));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        recorder
    }

    /// Takes the way of `config`'s server to `domain`.
    pub fn between(&self, config: &mut Config, domain: &str) {
        let to = Host::parse(domain).unwrap();
        let behind = config.peer_origins.insert(to, self.origin.clone());
        *self.behind.lock().unwrap() = behind;
    }

    /// Lets nothing through until it is given back what this returns, with
    /// [`Self::opens`].
    pub fn closes(&self) -> Option<webauthn_rs::prelude::Url> {
        self.behind.lock().unwrap().take()
    }

    pub fn opens(&self, to: Option<webauthn_rs::prelude::Url>) {
        *self.behind.lock().unwrap() = to;
    }

    /// Has `change` make of each answer's body what is passed on.
    pub fn change(&self, change: impl FnMut(&str, Vec<u8>) -> Vec<u8> + Send + 'static) {
        *self.changing.lock().unwrap() = Some(Box::new(change));
    }

    /// Has `meddle` say for each request what becomes of its answer.
    pub fn meddle(&self, meddle: impl FnMut(&str) -> Option<Meant> + Send + 'static) {
        *self.meddling.lock().unwrap() = Some(Box::new(meddle));
    }

    /// The `Range` of each request so far whose path holds `part`, in turn.
    pub fn ranges(&self, part: &str) -> Vec<Option<String>> {
        let ranges = self.ranges.lock().unwrap();
        let asked = ranges.iter().filter(|(at, _)| at.contains(part));
        asked.map(|(_, range)| range.clone()).collect()
    }

    /// The paths asked for, without what follows a `?`.
    pub fn paths(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        let path = |(at, _): &Asked| at.split('?').next().unwrap().to_owned();
        asked.iter().map(path).collect()
    }

    /// The doors that came with requests whose path begins with `path`.
    pub fn doors(&self, path: &str) -> Vec<Option<String>> {
        let asked = self.asked.lock().unwrap();
        let asked = asked.iter().filter(|(at, _)| at.starts_with(path));
        asked.map(|(_, door)| door.clone()).collect()
    }

    pub fn forget(&self) {
        self.asked.lock().unwrap().clear();
    }

    async fn pass(self, request: axum::extract::Request) -> axum::response::Response {
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        let (parts, body) = request.into_parts();
        let path = parts.uri.path_and_query().unwrap().to_string();
        let door = parts.headers.get(moose_server::doors::HEADER);
        let door = door.map(|door| door.to_str().unwrap().to_owned());
        self.asked.lock().unwrap().push((path.clone(), door));
        let range = parts.headers.get(header::RANGE);
        let range = range.map(|range| range.to_str().unwrap().to_owned());
        self.ranges.lock().unwrap().push((path.clone(), range));
        let meant = self
            .meddling
            .lock()
            .unwrap()
            .as_mut()
            .and_then(|meddle| meddle(&path));
        if let Some(Meant::Fails) = meant {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        let behind = self.behind.lock().unwrap().clone();
        let Some(behind) = behind else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let url = behind.join(&path).unwrap();
        let mut headers = parts.headers;
        headers.remove(header::HOST);
        let body = axum::body::to_bytes(body, 1 << 24).await.unwrap();
        let answer = reqwest::Client::new()
            .request(parts.method, url)
            .headers(headers)
            .body(body)
            .send()
            .await;
        let Ok(answer) = answer else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let (status, mut headers) = (answer.status(), answer.headers().clone());
        headers.remove(header::TRANSFER_ENCODING);
        if let Some(meant) = meant {
            if let Meant::Endless = meant {
                headers.remove(header::CONTENT_LENGTH);
            }
            let body = answer.bytes().await.unwrap().to_vec();
            return (status, headers, meddled(body, &meant)).into_response();
        }
        if self.changing.lock().unwrap().is_some() {
            let body = answer.bytes().await.unwrap().to_vec();
            headers.remove(header::CONTENT_LENGTH);
            let mut changing = self.changing.lock().unwrap();
            let body = changing.as_mut().expect("just there")(&path, body);
            return (status, headers, body).into_response();
        }
        // As it comes: one that streams has no end to wait for.
        let body = futures_util::stream::unfold(answer, async |mut answer| {
            let chunk = answer.chunk().await.transpose()?;
            Some((chunk, answer))
        });
        (status, headers, axum::body::Body::from_stream(body)).into_response()
    }
}

/// Founds `server`'s own community and bans `person` from it.
pub async fn banned_from(server: &TestServer, person: &Person) {
    let owner = Person::new();
    let (mut client, _) = Client::login(server, &owner).await;
    // A server that was started before gives another only when asked.
    let claim = match server.claim_token.clone() {
        Some(claim) => claim,
        None => {
            let again = server.app.community.new_claim_token().await;
            again.unwrap().unwrap()
        }
    };
    client
        .submit_with_token(found(&owner), &claim)
        .await
        .unwrap();
    let ban = Change::Ban(pb::Ban {
        member: person.id().to_vec(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, ban).await;
    client.submit(entry).await.unwrap();
}

/// Stores step `epoch` of `channel`'s group at the hub, as delivery would.
pub async fn store_step(server: &TestServer, chat: &Conversation, epoch: i64) {
    let mut tx = server.pool.begin().await.unwrap();
    for sql in [
        "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch) VALUES ($1, $2, $3 + 1, 1, 0)
         ON CONFLICT (space, channel) DO UPDATE SET epoch = EXCLUDED.epoch",
        "INSERT INTO group_commits (space, channel, epoch, commit, head_sequence)
         VALUES ($1, $2, $3, int8send($3), 1)",
    ] {
        sqlx::query(sql)
            .bind(chat.space as i64)
            .bind(chat.channel as i64)
            .bind(epoch)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

/// The step the group of copy `space` is at, and the last one it holds.
pub async fn steps(server: &TestServer, space: u64) -> (i64, i64) {
    sqlx::query_as(
        "SELECT coalesce((SELECT max(epoch) FROM groups WHERE space = $1), 0),
                coalesce((SELECT max(epoch) FROM group_commits WHERE space = $1), -1)",
    )
    .bind(space as i64)
    .fetch_one(&server.pool)
    .await
    .unwrap()
}

/// Notes in a server's database that it was put back to a backup, as `moose
/// restore` does. The server is started again afterwards.
pub async fn mark_restored(pool: &sqlx::PgPool) {
    let mut db = pool.acquire().await.unwrap();
    for sql in [
        "SET moose.went_back = 'yes'",
        include_str!("../../../../deploy/after-restore.sql"),
        "RESET moose.went_back",
    ] {
        sqlx::raw_sql(sql).execute(&mut *db).await.unwrap();
    }
}

/// The app of `client` says that its record of the open space ends at
/// `known`, as when it connects.
pub async fn knows(client: &mut Client, known: u64) {
    let asked = pb::GetEntries {
        after: known,
        from_start: false,
        limit: 500,
        reads_take_over: true,
    };
    client.request(Request::GetEntries(asked)).await.unwrap();
}

/// As if the first app that knew the record of `space` had connected ten
/// minutes earlier: nothing more is waited for then.
pub async fn heard_long_ago(pool: &sqlx::PgPool, space: u64) {
    let moved = sqlx::query(
        "UPDATE server_settings SET value = convert_to(jsonb_set(
             convert_from(value, 'UTF8')::jsonb, '{first}',
             to_jsonb((convert_from(value, 'UTF8')::jsonb->>'first')::bigint - 601))::text, 'UTF8')
         WHERE name = $1",
    )
    .bind(format!("collecting/{space}"))
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(moved.rows_affected(), 1, "no app that knows it was heard");
}
