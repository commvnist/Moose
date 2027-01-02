//! A Moose bot: a member of one community with keys of its own, kept in
//! a state folder on its owner's machine. An admin adds it by its card
//! (printed by [`State::card`]) and grants it channels; it reads and sends
//! only there, end to end encrypted like any member.
//!
//! [`run`] keeps the bot connected, hands each message and each command
//! sealed to it to the caller as an [`Incoming`], sends each [`Outgoing`]
//! the caller gives, and, with a forward URL, posts each one as signed
//! JSON. The `moose-bot` CLI wraps it, speaking JSON lines. [`post`] sends
//! one text and ends.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use moose_client::{Engine, Event, HISTORY_PAGE, Intent, Keys, Message, Unsure, rich};
use moose_core::address::{Address, suggest_name};
use moose_core::bot_commands::{self, CommandSecret};
use moose_core::community::{Id, MAX_BOT_NAME, sign_card, valid_bot_name};
use moose_core::identity::{DocumentContent, RecoveryKey, issue_device_certificate, sign_document};
use moose_core::keys::{PublicKey, SigningKey, random_bytes};
use moose_core::names;
use moose_core::secrets::Secrets;
use moose_proto::Message as _;
use moose_proto::v1::Signed;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;

mod post;

pub use post::post;
use post::{Post, Step};

/// Held by the one run or post that uses the state folder.
const LOCK_FILE: &str = "lock";
/// The state file in the state folder.
pub const STATE_FILE: &str = "bot.json";
/// The host part of every bot's address: bots have no home server.
pub const BOT_HOST: &str = "bot.invalid";
/// Pauses between connection attempts: 1 s, doubling to 30 s.
const RECONNECT_FIRST: Duration = Duration::from_secs(1);
const RECONNECT_MOST: Duration = Duration::from_secs(30);
/// How often the engine's state is saved while connected.
const SAVE_EVERY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
/// How often the server is pinged, which closes a connection silent for 120
/// seconds; one that says nothing at all for four times as long is gone. No
/// less: nothing is heard until a frame is whole, and the server gives its
/// largest (16 MiB) up to 158 seconds on a slow line.
const PING_EVERY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 40 });
/// How long connecting may take.
const CONNECT_WITHIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
/// A forward POST's timeout, and the pauses before its retries.
const FORWARD_TIMEOUT: Duration = Duration::from_secs(10);
const FORWARD_RETRIES: [u64; 3] = [1, 3, 9];
/// How long a run that ends waits for its receivers to be done.
const LAST_RECEIPTS: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum BotError {
    #[error("no bot in {0}: run `moose-bot init --name <name>` first")]
    NoState(PathBuf),
    #[error("a bot is already set up in {0}")]
    Exists(PathBuf),
    #[error("the state file {0} doesn't parse ({1})")]
    BadState(PathBuf, String),
    #[error("a bot's name is 1 to {MAX_BOT_NAME} characters, with no control characters")]
    BadName,
    #[error("a command is `name: description`, its name 1 to 32 of a-z 0-9 _ -")]
    BadCommand,
    #[error(
        "that isn't a private server's link: its owner gives it, as https://<server>/<32 letters and digits>/"
    )]
    BadDoor,
    #[error("the bot in {0} is already running; a second one would spoil its state")]
    Running(PathBuf),
    #[error("{0}")]
    NotPosted(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// What the state file holds. The seeds are secrets: the file is written
/// readable by its owner only, and goes nowhere.
#[derive(Serialize, Deserialize)]
struct Saved {
    name: String,
    identity: String,
    device: String,
    recovery: String,
    command_secret: String,
    forward_secret: String,
    /// The identity document and device certificate, base64url.
    document: String,
    certificate: String,
    commands: Vec<(String, String)>,
    /// The engine's snapshot, base64url, once it has run.
    engine: Option<String>,
    /// The secret path a private server's addresses start with.
    #[serde(default)]
    door: Option<String>,
}

/// A bot's keys and its engine's saved state.
pub struct State {
    dir: PathBuf,
    saved: Saved,
    /// What was handed on in each channel, kept in a file of its own
    /// ([`HANDED_FILE`]), written each time it changes.
    handed: BTreeMap<Id, Handed>,
}

/// Where a bot keeps which messages it handed on in each channel, beside
/// [`STATE_FILE`]: small, so it is written after every message handed on,
/// where the engine's state is written only now and then.
pub const HANDED_FILE: &str = "handed-on.json";
/// Its form before, read once where [`HANDED_FILE`] isn't there yet: the
/// newest id handed on in each channel. A bot of then still reads it.
const NEWEST_HANDED_FILE: &str = "handed.json";

/// Which messages of a channel were handed on. The newest id alone can't
/// say it: what was said while the bot was stopped comes as a page of
/// history, after messages sent as it starts, so one stopped again in
/// between would never hand on that page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Handed {
    /// Messages up to this id aren't handed on from history: they were
    /// said before the bot first read here, or went long ago.
    start: u64,
    /// The newest ids handed on after `start`, at most a page of history,
    /// since a restart reads only that. Replies in threads aren't noted:
    /// the page holds none.
    ids: BTreeSet<u64>,
    /// What the newest handed on were, replies too, by their writers' own
    /// name for them: a server put back to a backup gives a message another
    /// id when its writer's app, which never heard that it arrived, sends it
    /// again, and the bot would do what it says twice.
    #[serde(default)]
    said: VecDeque<String>,
}

impl Handed {
    fn from(start: u64) -> Self {
        Self {
            start,
            ids: BTreeSet::new(),
            said: VecDeque::new(),
        }
    }

    fn lacks(&self, id: u64) -> bool {
        id > self.start && !self.ids.contains(&id)
    }

    fn add(&mut self, id: u64) {
        if id > self.start {
            self.ids.insert(id);
        }
        while self.ids.len() > HISTORY_PAGE as usize {
            self.start = self.ids.pop_first().expect("more than a page");
        }
    }

    fn done_with(&mut self, waited: Waited) {
        waited.ids.into_iter().for_each(|id| self.add(id));
        self.said.push_back(waited.said);
        if self.said.len() > SAID_KEPT {
            self.said.pop_front();
        }
    }
}

/// What the JSON file at `path` holds; `None` where there is none.
fn read_json<T: serde::de::DeserializeOwned>(path: PathBuf) -> Result<Option<T>, BotError> {
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| BotError::BadState(path, e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn seed(text: &str) -> Option<[u8; 32]> {
    B64.decode(text).ok()?.try_into().ok()
}

impl State {
    /// Makes a bot named `name` in `dir`: new identity, device, recovery,
    /// command and forward keys, and an identity document at
    /// `<name>@bot.invalid`. Refuses a folder that already holds one.
    pub fn init(dir: &Path, name: &str) -> Result<Self, BotError> {
        if !valid_bot_name(name) {
            return Err(BotError::BadName);
        }
        let path = dir.join(STATE_FILE);
        if path.exists() {
            return Err(BotError::Exists(path));
        }
        let identity = SigningKey::generate();
        let device = SigningKey::generate();
        let recovery_seed: [u8; 32] = random_bytes();
        let recovery = RecoveryKey::from_seed(recovery_seed);
        let certificate = issue_device_certificate(&identity, device.public(), "Bot", 1);
        let address = Address::parse(&format!("{}@{BOT_HOST}", suggest_name(name)))
            .expect("a suggested name is a valid address name");
        let document = sign_document(
            &identity,
            &DocumentContent {
                recovery: recovery.public(),
                address,
                display_name: name.to_owned(),
                devices: vec![certificate.clone()],
                revoked: vec![],
                version: 1,
            },
        );
        let state = Self {
            dir: dir.to_owned(),
            saved: Saved {
                name: name.to_owned(),
                identity: B64.encode(identity.to_seed()),
                device: B64.encode(device.to_seed()),
                recovery: B64.encode(recovery_seed),
                command_secret: B64.encode(*CommandSecret::generate().to_bytes()),
                forward_secret: B64.encode(random_bytes::<32>()),
                document: B64.encode(document.encode_to_vec()),
                certificate: B64.encode(certificate.encode_to_vec()),
                commands: vec![],
                engine: None,
                door: None,
            },
            handed: BTreeMap::new(),
        };
        std::fs::create_dir_all(dir)?;
        state.save()?;
        Ok(state)
    }

    pub fn load(dir: &Path) -> Result<Self, BotError> {
        let path = dir.join(STATE_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(BotError::NoState(dir.to_owned()));
            }
            Err(e) => return Err(e.into()),
        };
        let saved: Saved = serde_json::from_str(&text)
            .map_err(|e| BotError::BadState(path.clone(), e.to_string()))?;
        let handed = match read_json(dir.join(HANDED_FILE))? {
            Some(handed) => handed,
            None => read_json::<BTreeMap<Id, u64>>(dir.join(NEWEST_HANDED_FILE))?
                .unwrap_or_default()
                .into_iter()
                .map(|(channel, newest)| (channel, Handed::from(newest)))
                .collect(),
        };
        let state = Self {
            dir: dir.to_owned(),
            saved,
            handed,
        };
        // Every key is read once here, so a damaged file fails at start.
        state
            .parts()
            .ok_or_else(|| BotError::BadState(path, "a key doesn't decode".into()))?;
        Ok(state)
    }

    /// Writes the state file, readable by its owner only, replacing the
    /// old one only once the new one is whole.
    pub fn save(&self) -> Result<(), BotError> {
        let text = serde_json::to_string_pretty(&self.saved).expect("the state serialises");
        self.write(STATE_FILE, &text)
    }

    /// Writes [`HANDED_FILE`] as [`State::save`] writes the state.
    fn save_handed(&self) -> Result<(), BotError> {
        let text = serde_json::to_string(&self.handed).expect("the ids serialise");
        self.write(HANDED_FILE, &text)
    }

    fn write(&self, name: &str, text: &str) -> Result<(), BotError> {
        let path = self.dir.join(name);
        let partial = self.dir.join(format!("{name}.partial"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        {
            use std::io::Write as _;
            let mut file = options.open(&partial)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&partial, &path)?;
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    fn parts(
        &self,
    ) -> Option<(
        SigningKey,
        SigningKey,
        CommandSecret,
        [u8; 32],
        Signed,
        Signed,
    )> {
        let s = &self.saved;
        Some((
            SigningKey::from_seed(&seed(&s.identity)?),
            SigningKey::from_seed(&seed(&s.device)?),
            CommandSecret::from_bytes(seed(&s.command_secret)?),
            seed(&s.forward_secret)?,
            Signed::decode(B64.decode(&s.document).ok()?.as_slice()).ok()?,
            Signed::decode(B64.decode(&s.certificate).ok()?.as_slice()).ok()?,
        ))
    }

    pub fn name(&self) -> &str {
        &self.saved.name
    }

    /// The bot's identity key.
    pub fn identity(&self) -> PublicKey {
        self.parts().expect("checked at load").0.public()
    }

    /// The secret that signs forwarded messages (HMAC-SHA256), as hex.
    pub fn forward_secret(&self) -> String {
        hex(&self.parts().expect("checked at load").3)
    }

    /// Sets the commands the card lists, each `(name, description)`.
    pub fn set_commands(&mut self, commands: Vec<(String, String)>) -> Result<(), BotError> {
        let valid = commands.len() <= 25
            && commands.iter().all(|(name, description)| {
                moose_core::community::valid_command_name(name) && description.len() <= 100
            });
        if !valid {
            return Err(BotError::BadCommand);
        }
        self.saved.commands = commands;
        self.save()
    }

    /// Keeps the door of the private server the bot runs at: `link` is the
    /// address its owner gives, `https://<server>/<door>/`, or the door
    /// alone. The server tells of a later one itself.
    pub fn set_door(&mut self, link: &str) -> Result<(), BotError> {
        let link = link.trim().trim_end_matches('/');
        let door = link.rsplit('/').next().unwrap_or_default();
        if !is_door(door) {
            return Err(BotError::BadDoor);
        }
        self.saved.door = Some(door.to_owned());
        self.save()
    }

    /// Takes in what `engine` holds, for the next save.
    fn keep(&mut self, engine: &Engine) {
        self.saved.engine = Some(B64.encode(engine.snapshot()));
        if let Some(door) = engine.door().filter(|door| is_door(door)) {
            self.saved.door = Some(door.to_owned());
        }
    }

    /// The bot's card, as the code an admin pastes to add it: its
    /// identity document, name, command key and commands, signed by its
    /// device.
    pub fn card(&self) -> String {
        let (_, device, command, _, document, _) = self.parts().expect("checked at load");
        B64.encode(
            sign_card(
                &device,
                document,
                &self.saved.name,
                command.public(),
                &self.saved.commands,
            )
            .encode_to_vec(),
        )
    }

    fn engine(&self, server_name: &str) -> Result<Engine, String> {
        if let Some(snapshot) = &self.saved.engine {
            let bytes = B64.decode(snapshot).map_err(|e| e.to_string())?;
            return Engine::restore(&bytes, server_name).map_err(|e| e.to_string());
        }
        let (identity, device, _, _, document, certificate) =
            self.parts().expect("checked at load");
        let keys = Keys {
            // A bot is one device and renews nothing: its key is all it has.
            secrets: Secrets::first(identity.to_seed()),
            identity,
            device,
            document,
            certificate,
        };
        Engine::new(keys, server_name, Intent::SignIn).map_err(|e| e.to_string())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Parses `name: description` (the description may be empty).
pub fn parse_command(text: &str) -> Result<(String, String), BotError> {
    let (name, description) = text.split_once(':').unwrap_or((text, ""));
    let name = name.trim().trim_start_matches('/').to_owned();
    if !moose_core::community::valid_command_name(&name) {
        return Err(BotError::BadCommand);
    }
    Ok((name, description.trim().to_owned()))
}

/// Whether `text` may be a private server's door: 32 hexadecimal digits.
fn is_door(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The gateway's URL at `server`, behind `door` where it has one.
fn gateway_at(server: &str, door: Option<&str>) -> String {
    match door {
        Some(door) => format!("wss://{server}/{door}/v1/gateway"),
        None => format!("wss://{server}/v1/gateway"),
    }
}

/// Why connecting to `url` failed, without the secret its path may hold.
fn unreached(server: &str, url: &str, error: &str) -> String {
    let path = url.splitn(4, '/').nth(3).unwrap_or_default();
    let mut error = error.replace(url, server);
    if !path.is_empty() {
        error = error.replace(path, "…");
    }
    error
}

fn unsaved(e: &BotError) -> Incoming {
    Incoming::Error {
        message: format!("The state couldn't be saved ({e}); trying again."),
    }
}

/// Where the bot connects.
#[derive(Clone, Debug)]
pub struct Config {
    /// The community server's domain (with `:port` if not 443).
    pub server: String,
    /// The gateway's URL; by default `wss://<server>/v1/gateway`.
    pub gateway: Option<String>,
    /// A URL each message and command is also POSTed to, signed.
    pub forward: Option<String>,
}

/// What the bot hears, in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Incoming {
    /// Signed in as a member, or still waiting for an admin to add it.
    #[serde(rename_all = "camelCase")]
    Ready {
        member: bool,
    },
    /// A message another member sent in a channel the bot reads.
    #[serde(rename_all = "camelCase")]
    Message {
        channel: Id,
        channel_name: String,
        id: u64,
        /// The sender's key here, hex: what tells one member from another.
        sender: String,
        /// What they call themselves; empty where that isn't known.
        sender_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        sender_doubt: Option<SenderDoubt>,
        text: String,
        /// Whether the sender is a bot.
        bot: bool,
    },
    /// A command sealed to this bot, opened.
    #[serde(rename_all = "camelCase")]
    Command {
        channel: Id,
        channel_name: String,
        id: u64,
        sender: String,
        sender_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        sender_doubt: Option<SenderDoubt>,
        name: String,
        args: String,
    },
    Error {
        message: String,
    },
}

/// Why it isn't certain that the sender is who their name says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SenderDoubt {
    /// Somebody else may be using their key.
    MaybeSomeoneElse,
    /// Nothing confirmed the name yet, and nothing speaks against it.
    NotConfirmed,
    /// Their keys changed; the name is the one they had before.
    KeysChanged,
}

impl SenderDoubt {
    /// As the app says it beside a name.
    pub fn words(self) -> &'static str {
        Unsure::from(self).words()
    }
}

impl From<Unsure> for SenderDoubt {
    fn from(unsure: Unsure) -> Self {
        match unsure {
            Unsure::Doubted => Self::MaybeSomeoneElse,
            Unsure::Unconfirmed => Self::NotConfirmed,
            Unsure::Unread => Self::KeysChanged,
        }
    }
}

impl From<SenderDoubt> for Unsure {
    fn from(doubt: SenderDoubt) -> Self {
        match doubt {
            SenderDoubt::MaybeSomeoneElse => Self::Doubted,
            SenderDoubt::NotConfirmed => Self::Unconfirmed,
            SenderDoubt::KeysChanged => Self::Unread,
        }
    }
}

/// An [`Incoming`] on its way to whoever reads the bot's messages.
#[derive(Debug)]
pub struct Handing {
    pub incoming: Incoming,
    receipt: Option<Receipt>,
}

impl Handing {
    /// Takes what came, once it is dealt with. A message or command this
    /// wasn't said of comes again when the bot next starts.
    pub fn done(self) -> Incoming {
        Receipt::give(self.receipt);
        self.incoming
    }
}

impl From<Incoming> for Handing {
    fn from(incoming: Incoming) -> Self {
        Self {
            incoming,
            receipt: None,
        }
    }
}

/// Says that one receiver of message `id` of `channel` is done with it.
#[derive(Clone, Debug)]
struct Receipt {
    channel: Id,
    id: u64,
    done: mpsc::UnboundedSender<(Id, u64)>,
}

impl Receipt {
    fn give(receipt: Option<Self>) {
        if let Some(Self { channel, id, done }) = receipt {
            // Where the run has ended, nobody notes it any more.
            let _ = done.send((channel, id));
        }
    }
}

/// What the bot is asked to do.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Outgoing {
    /// Sends `text` in `channel` (a channel the bot may send in).
    Send { channel: Id, text: String },
}

/// Takes the state folder for one run, until the file returned is dropped.
fn lock(dir: &Path) -> Result<std::fs::File, BotError> {
    if !dir.join(STATE_FILE).exists() {
        return Err(BotError::NoState(dir.to_owned()));
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    let file = options.open(dir.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(BotError::Running(dir.to_owned())),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Runs the bot in `dir` until `outgoing` closes: connects, reconnecting
/// after 1 s doubling to 30 s; gives each message and command to
/// `incoming`, again at the next run unless [`Handing::done`] was said of
/// it; sends each [`Outgoing`]; saves the engine's state before sending
/// anything that changes it, every 10 s, and on return.
pub async fn run(
    dir: &Path,
    config: Config,
    incoming: mpsc::UnboundedSender<Handing>,
    outgoing: mpsc::UnboundedReceiver<Outgoing>,
) -> Result<(), BotError> {
    let _lock = lock(dir)?;
    run_connected(dir, config, incoming, outgoing, None).await
}

/// [`run`], for the one who holds the state folder. With `post` it hands on
/// no message and ends once that text is done with.
async fn run_connected(
    dir: &Path,
    config: Config,
    incoming: mpsc::UnboundedSender<Handing>,
    mut outgoing: mpsc::UnboundedReceiver<Outgoing>,
    mut post: Option<&mut Post>,
) -> Result<(), BotError> {
    let mut state = State::load(dir)?;
    let server_name = config.server.clone();
    // A server may have opened, or closed again, since the bot heard its
    // door: where one way fails the next try goes the other.
    let mut by_door = true;
    let mut engine = match state.engine(&server_name) {
        Ok(engine) => engine,
        Err(e) => {
            let _ = incoming.send(
                Incoming::Error {
                    message: format!("The saved state didn't restore ({e}); starting afresh."),
                }
                .into(),
            );
            state.saved.engine = None;
            state
                .engine(&server_name)
                .map_err(|e| BotError::BadState(dir.join(STATE_FILE), e))?
        }
    };
    let (_, _, secret, forward_key, _, _) = state.parts().expect("checked at load");
    let me = state.identity();
    let (done, given) = mpsc::unbounded_channel();
    let mut receipts = Receipts {
        done,
        given,
        waiting: BTreeMap::new(),
    };
    let forward = config.forward.clone().map(|url| Forward {
        url,
        key: forward_key,
        client: reqwest::Client::new(),
    });
    // What was handed on before this run, the only messages the engine may
    // show again: within one run it shows none twice, live and again from
    // history, however old a message it opens late.
    let mut before = state.handed.clone();
    let mut pause = RECONNECT_FIRST;
    // Said once, however often the server is asked until then.
    let mut awaits_adding = false;
    loop {
        let mut within = CONNECT_WITHIN;
        if let Some(post) = post.as_deref_mut() {
            post.connecting();
            within = within.min(post.deadline() - tokio::time::Instant::now());
        }
        let session = Session {
            engine: &mut engine,
            secret: &secret,
            me,
            incoming: &incoming,
            forward: forward.as_ref(),
            waiting: BTreeMap::new(),
            awaits_adding: &mut awaits_adding,
            post: post.as_deref_mut(),
        };
        let door = state.saved.door.as_deref().filter(|_| by_door);
        let gateway = config
            .gateway
            .clone()
            .unwrap_or_else(|| gateway_at(&config.server, door));
        let connecting = tokio_tungstenite::connect_async(gateway.as_str());
        let connected = match tokio::time::timeout(within, connecting).await {
            Ok(connected) => connected.map_err(|e| e.to_string()),
            Err(_) => Err("it didn't answer in time".into()),
        };
        let ended = match connected {
            Ok((socket, _)) => {
                session
                    .run(
                        socket,
                        &mut outgoing,
                        &mut receipts,
                        &mut before,
                        &mut state,
                        &mut pause,
                    )
                    .await
            }
            Err(e) => {
                by_door = !by_door;
                let server = &config.server;
                let e = unreached(server, &gateway, &e);
                let _ = incoming.send(
                    Incoming::Error {
                        message: format!(
                            "Couldn't reach {server} ({e}); trying again in {}s.",
                            pause.as_secs()
                        ),
                    }
                    .into(),
                );
                Ended::Dropped
            }
        };
        by_door |= engine.door().is_some();
        engine.disconnected();
        let over = post.as_deref().is_some_and(Post::over);
        if over && let Some(post) = post.as_deref() {
            post.withdraw(&mut engine);
        }
        state.keep(&engine);
        // Tried again after the next connection: what changed is still held.
        let saved = state.save();
        if let Err(e) = &saved {
            let _ = incoming.send(unsaved(e).into());
        }
        let deadline = post.as_deref().map(Post::deadline);
        let closed = over
            || ended == Ended::Closed
            || tokio::select! {
                () = tokio::time::sleep(pause) => false,
                // Looked at again here: what was queued is taken back.
                () = sleep_until(deadline) => {
                    if let Some(post) = post.as_deref() {
                        post.withdraw(&mut engine);
                        state.keep(&engine);
                    }
                    state.save()?;
                    true
                }
                // Sends asked for while away wait in the channel; a closed
                // one ends the run.
                () = outgoing.closed_or_never() => true,
            };
        if closed {
            // What was just handed on is likely dealt with in a moment.
            let _ = tokio::time::timeout(LAST_RECEIPTS, async {
                while !receipts.waiting.is_empty() {
                    receipts.next(&mut state.handed).await;
                }
            })
            .await;
            if saved.is_err() {
                state.save()?;
            }
            return state.save_handed();
        }
        pause = (pause * 2).min(RECONNECT_MOST);
    }
}

trait ClosedOrNever {
    async fn closed_or_never(&mut self);
}

impl<T> ClosedOrNever for mpsc::UnboundedReceiver<T> {
    /// Returns once no sender is left; never while one is.
    async fn closed_or_never(&mut self) {
        loop {
            if self.is_closed() && self.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// How many messages of a channel a bot knows again under another id: more
/// than all that one app sends again after a restore.
const SAID_KEPT: usize = 500;

/// A message handed on whose receivers aren't all done with it.
struct Waited {
    /// How many aren't: who reads the bot's messages, and the URL they are
    /// forwarded to.
    receivers: usize,
    said: String,
    /// Its ids, but for a reply's, which no page of history holds.
    ids: Vec<u64>,
}

/// The messages handed on whose receivers aren't done with them yet.
struct Receipts {
    done: mpsc::UnboundedSender<(Id, u64)>,
    given: mpsc::UnboundedReceiver<(Id, u64)>,
    /// By channel, and the id each was handed on with.
    waiting: BTreeMap<(Id, u64), Waited>,
}

impl Receipts {
    fn expect(&mut self, channel: Id, id: u64, waited: Waited) -> Receipt {
        self.waiting.insert((channel, id), waited);
        Receipt {
            channel,
            id,
            done: self.done.clone(),
        }
    }

    /// Whether the message `said`, now stored as `id`, waits here under
    /// another id: then it is done with once that one is.
    fn is_again(&mut self, channel: Id, id: u64, said: &str, reply: bool) -> bool {
        let mut waiting = self.waiting.iter_mut();
        let same =
            waiting.find(|((of, first), w)| *of == channel && *first != id && w.said == said);
        let Some((_, waited)) = same else {
            return false;
        };
        if !reply {
            waited.ids.push(id);
        }
        true
    }

    /// Waits for a receipt, and notes in `handed` each message that every
    /// receiver is done with.
    async fn next(&mut self, handed: &mut BTreeMap<Id, Handed>) {
        let mut given = self.given.recv().await;
        while let Some((channel, id)) = given {
            if let Some(waited) = self.waiting.get_mut(&(channel, id)) {
                waited.receivers -= 1;
                if waited.receivers == 0
                    && let Some(waited) = self.waiting.remove(&(channel, id))
                {
                    handed.entry(channel).or_default().done_with(waited);
                }
            }
            given = self.given.try_recv().ok();
        }
    }
}

#[derive(PartialEq, Eq)]
enum Ended {
    /// The connection dropped: connect again.
    Dropped,
    /// The caller closed `outgoing`: stop.
    Closed,
}

struct Forward {
    url: String,
    key: [u8; 32],
    client: reqwest::Client,
}

impl Forward {
    /// POSTs `body` signed with `X-Moose-Signature: sha256=<hex HMAC>`,
    /// retried after 1, 3 and 9 s; a body that never lands is reported.
    fn send(
        &self,
        receipt: Option<Receipt>,
        body: String,
        incoming: mpsc::UnboundedSender<Handing>,
    ) {
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&self.key).expect("any key length");
        mac.update(body.as_bytes());
        let signature = format!("sha256={}", hex(&mac.finalize().into_bytes()));
        let (client, url) = (self.client.clone(), self.url.clone());
        tokio::spawn(async move {
            let mut last = String::new();
            for wait in std::iter::once(0).chain(FORWARD_RETRIES) {
                tokio::time::sleep(Duration::from_secs(wait)).await;
                let sent = client
                    .post(&url)
                    .timeout(FORWARD_TIMEOUT)
                    .header("content-type", "application/json")
                    .header("x-moose-signature", &signature)
                    .body(body.clone())
                    .send()
                    .await;
                match sent {
                    Ok(r) if r.status().is_success() => {
                        Receipt::give(receipt);
                        return;
                    }
                    Ok(r) => last = format!("answered {}", r.status()),
                    Err(e) => last = e.to_string(),
                }
            }
            let _ = incoming.send(
                Incoming::Error {
                    message: format!(
                        "A message couldn't be forwarded to {url} ({last}); it was dropped."
                    ),
                }
                .into(),
            );
            Receipt::give(receipt);
        });
    }
}

struct Session<'a> {
    engine: &'a mut Engine,
    secret: &'a CommandSecret,
    me: PublicKey,
    incoming: &'a mpsc::UnboundedSender<Handing>,
    forward: Option<&'a Forward>,
    /// The channels it was said of that posts wait there, by what for.
    waiting: BTreeMap<Id, u64>,
    /// Whether it was said that nobody added the bot yet.
    awaits_adding: &'a mut bool,
    /// The one text this run is for; `None` for a run that hands on.
    post: Option<&'a mut Post>,
}

/// What a bot's owner hears where its posts wait.
fn waits_in(channel: &str) -> String {
    format!(
        "What this bot posts in {channel} waits: the server let people in there against the \
         community's rules. It goes once somebody who may manage the channel sets again who \
         sees it."
    )
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// By a clock nobody sets, from the first call on.
fn steady_ms() -> u64 {
    static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);
    STARTED.elapsed().as_millis() as u64
}

impl Session<'_> {
    async fn run(
        mut self,
        mut socket: tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        outgoing: &mut mpsc::UnboundedReceiver<Outgoing>,
        receipts: &mut Receipts,
        before: &mut BTreeMap<Id, Handed>,
        state: &mut State,
        pause: &mut Duration,
    ) -> Ended {
        let mut save = tokio::time::interval(SAVE_EVERY);
        // Not made up for: after a quiet night each change would be saved.
        save.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut ping =
            tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
        let mut heard_at = tokio::time::Instant::now();
        // Whether the engine may hold something the state file doesn't.
        let mut changed = false;
        loop {
            let (frames, events) = self.engine.take();
            // Not needed beside a state saved whole; left there they pile up.
            self.engine.take_queued();
            // Events first: the engine shows each once, and a frame that can't
            // be sent ends the connection.
            let saved = state.handed.clone();
            // History of a channel the bot never read before is what was
            // said before it could read there: it only marks where to start,
            // opened or not (an empty one starts at 0).
            let posting = self.post.is_some();
            for event in &events {
                if !posting && let Event::HistoryRead { channel, newest } = *event {
                    for known in [&mut *before, &mut state.handed] {
                        known
                            .entry(channel)
                            .or_insert_with(|| Handed::from(newest.unwrap_or(0)));
                    }
                }
            }
            for event in events {
                if matches!(event, Event::SignedIn { .. }) {
                    *pause = RECONNECT_FIRST;
                }
                // A post leaves what others say to the next run.
                match self.post.as_deref_mut() {
                    Some(post) => post.heard(event),
                    None => self.heard(event, before, receipts, &mut state.handed),
                }
            }
            if state.handed != saved
                && let Err(e) = state.save_handed()
            {
                let _ = self.incoming.send(unsaved(&e).into());
            }
            let waiting: BTreeMap<Id, u64> = self.engine.texts_waiting().into_iter().collect();
            for (channel, mark) in &waiting {
                if self.waiting.get(channel) != Some(mark) {
                    self.tell(waits_in(&format!("#{}", self.channel_name(*channel))));
                }
            }
            self.waiting = waiting;
            // Saved before the server sees what the frames change, so a
            // bot stopped at any moment restarts with the groups it holds.
            if !frames.is_empty() {
                state.keep(self.engine);
                if state.save().is_err() {
                    // Said once the connection is closed, where it is so still.
                    return Ended::Dropped;
                }
            }
            for frame in frames {
                if socket.send(WsMessage::Binary(frame.into())).await.is_err() {
                    return Ended::Dropped;
                }
            }
            match self.post.as_deref_mut().map(|post| post.look(self.engine)) {
                Some(Step::Send) => {
                    changed = true;
                    continue;
                }
                Some(Step::End) => {
                    let _ = socket.close(None).await;
                    return Ended::Closed;
                }
                Some(Step::Wait) | None => {}
            }
            let look_again = self.post.as_deref().map(Post::wake);
            let wakeup = self.engine.next_wakeup().map(|at| {
                tokio::time::Instant::now() + Duration::from_millis(at.saturating_sub(now_ms()))
            });
            tokio::select! {
                () = sleep_until(look_again) => {}
                frame = socket.next() => {
                    heard_at = tokio::time::Instant::now();
                    match frame {
                        Some(Ok(WsMessage::Binary(bytes))) => {
                            changed = true;
                            self.engine.steady(now_ms(), steady_ms());
                            if let Err(e) = self.engine.receive(&bytes, now_ms()) {
                                self.tell(format!("The server sent something unreadable ({e}); reconnecting."));
                                return Ended::Dropped;
                            }
                        }
                        Some(Ok(_)) => {}
                        Some(Err(_)) | None => return Ended::Dropped,
                    }
                }
                _ = ping.tick() => {
                    if heard_at.elapsed() > 4 * PING_EVERY
                        || socket.send(WsMessage::Ping(Default::default())).await.is_err()
                    {
                        return Ended::Dropped;
                    }
                }
                asked = outgoing.recv() => match asked {
                    Some(Outgoing::Send { channel, text }) => {
                        changed = true;
                        self.engine.send_text(channel, &text, now_ms());
                    }
                    None => {
                        let _ = socket.close(None).await;
                        return Ended::Closed;
                    }
                },
                // Written once its receivers are done with a message: a bot
                // killed in between hands it on twice, not never.
                () = receipts.next(&mut state.handed) => {
                    if let Err(e) = state.save_handed() {
                        let _ = self.incoming.send(unsaved(&e).into());
                    }
                }
                () = sleep_until(wakeup) => {
                    changed = true;
                    self.engine.steady(now_ms(), steady_ms());
                    self.engine.tick(now_ms());
                }
                _ = save.tick(), if changed => {
                    state.keep(self.engine);
                    match state.save() {
                        Ok(()) => changed = false,
                        Err(e) => {
                            let _ = self.incoming.send(unsaved(&e).into());
                        }
                    }
                }
            }
        }
    }

    fn tell(&self, message: String) {
        let _ = self.incoming.send(Incoming::Error { message }.into());
    }

    /// Hands on what `event` says, unless `before` holds it already.
    fn heard(
        &mut self,
        event: Event,
        before: &mut BTreeMap<Id, Handed>,
        receipts: &mut Receipts,
        handed: &mut BTreeMap<Id, Handed>,
    ) {
        match event {
            // The server lets a bot in once its community added it.
            Event::NoAccount { .. } => {
                if !std::mem::replace(self.awaits_adding, true) {
                    let _ = self.incoming.send(Incoming::Ready { member: false }.into());
                }
            }
            Event::SignedIn { member } => {
                *self.awaits_adding = !member;
                let _ = self.incoming.send(Incoming::Ready { member }.into());
            }
            Event::Failed { message, .. }
            | Event::EditRefused { message, .. }
            | Event::ChangeLost { message } => self.tell(message),
            // Nothing said: a program would take it for a text.
            Event::Message(m)
                if matches!(
                    m.kind,
                    rich::Kind::Deletion { .. } | rich::Kind::Vote { .. }
                ) => {}
            Event::Message(m) if m.sender != self.me => {
                let (channel, id) = (m.channel, m.id);
                if m.history && !before.get(&channel).is_some_and(|g| g.lacks(id)) {
                    return;
                }
                // The first message read in a channel, where its history
                // hasn't come yet, marks where the bot started.
                for known in [&mut *before, &mut *handed] {
                    known
                        .entry(channel)
                        .or_insert_with(|| Handed::from(id.saturating_sub(1)));
                }
                let reply = m.thread.is_some();
                let said = hex(&m.reference);
                if receipts.is_again(channel, id, &said, reply) {
                    return;
                }
                let known = handed.entry(channel).or_default();
                let again = known.said.contains(&said);
                let Some(incoming) = (!again).then(|| self.opened(*m)).flatten() else {
                    if !reply {
                        handed.entry(channel).or_default().add(id);
                    }
                    return;
                };
                // A channel's page of history holds no replies, and noting
                // their ids would push out messages that it does hold.
                let waited = Waited {
                    receivers: 1 + usize::from(self.forward.is_some()),
                    said,
                    ids: if reply { vec![] } else { vec![id] },
                };
                let receipt = Some(receipts.expect(channel, id, waited));
                if let Some(forward) = self.forward {
                    forward.send(
                        receipt.clone(),
                        serde_json::to_string(&incoming).expect("serialises"),
                        self.incoming.clone(),
                    );
                }
                let _ = self.incoming.send(Handing { incoming, receipt });
            }
            _ => {}
        }
    }

    fn channel_name(&self, channel: Id) -> String {
        let community = self.engine.community();
        let named = community.and_then(|c| c.channels.get(&channel)).map(|c| {
            let field = names::Field::ChannelName;
            names::show(self.engine.names_keys(), field, &c.name, &c.sealed_name)
        });
        named.unwrap_or_default()
    }

    /// The message or command `m` is to the bot; `None` where it is a
    /// command for another bot, or one that doesn't open.
    fn opened(&self, m: Message) -> Option<Incoming> {
        let community = self.engine.community();
        // Names as members see them: sealed ones opened, and a member
        // key's holder by the identity its profile names, with what is
        // uncertain about that.
        let channel_name = self.channel_name(m.channel);
        let (sender_name, sender_doubt) = named(self.engine, &m.sender);
        let bot = community.is_some_and(|c| c.is_bot(&m.sender));
        match &m.command {
            Some(command) if command.bot == self.me.as_bytes().as_slice() => {
                let Some((name, args)) =
                    bot_commands::open(self.secret, command, m.channel, &m.sender)
                else {
                    let from = sender_in_words(&sender_name, sender_doubt);
                    self.tell(format!(
                        "A command for this bot in #{channel_name} from {from} didn't open, or names another channel or sender; it was dropped."
                    ));
                    return None;
                };
                Some(Incoming::Command {
                    channel: m.channel,
                    channel_name,
                    id: m.id,
                    sender: hex(m.sender.as_bytes()),
                    sender_name,
                    sender_doubt,
                    name,
                    args,
                })
            }
            Some(_) => None,
            None => Some(Incoming::Message {
                channel: m.channel,
                channel_name,
                id: m.id,
                sender: hex(m.sender.as_bytes()),
                sender_name,
                sender_doubt,
                text: m.text,
                bot,
            }),
        }
    }
}

/// What `sender` is called, empty where nothing says, and why that may not be who
/// wrote.
fn named(engine: &Engine, sender: &PublicKey) -> (String, Option<SenderDoubt>) {
    let called = engine.called(sender);
    let name = called.name.unwrap_or_default();
    (name, called.unsure.map(SenderDoubt::from))
}

/// A sender for a person to read: with the word that says so where it isn't
/// certain who they are.
pub fn sender_in_words(name: &str, doubt: Option<SenderDoubt>) -> String {
    let name = if name.is_empty() { "someone" } else { name };
    match doubt {
        Some(doubt) => format!("{name} ({})", doubt.words()),
        None => name.to_owned(),
    }
}

async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt as _;

    /// Whoever holds a member key writes the name in its document themselves.
    #[test]
    fn a_program_is_given_the_logs_name_for_an_identity_and_not_for_a_member_key() {
        use moose_core::community::{first_device, invite_code_hash, sign_entry};
        use moose_core::keys::Signer;
        use moose_core::member;
        use moose_proto::v1::{self as pb, community_entry::Change};
        let document = |key: &SigningKey, name: &str, address: String| {
            let content = DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse(&address).unwrap(),
                display_name: name.into(),
                devices: vec![issue_device_certificate(
                    key,
                    first_device(key).public(),
                    "Laptop",
                    1,
                )],
                revoked: vec![],
                version: 1,
            };
            sign_document(key, &content)
        };
        let [bot, device, owner, known, silent, wrote, ada] =
            std::array::from_fn(|_| SigningKey::generate());
        let mut log: Vec<Signed> = Vec::new();
        let mut write = |by: &SigningKey, change| {
            let head = log.last().map(moose_core::community::entry_hash);
            let signer = Signer {
                account: by.public(),
                device: &first_device(by),
            };
            log.push(sign_entry(signer, log.len() as u64, head, 1_000, change));
        };
        let found = pb::Found {
            name: "Friends".into(),
            owner_document: Some(document(&owner, "Olga", "olga@a.example".into())),
            ..Default::default()
        };
        write(&owner, Change::Found(found));
        for key in [&known, &silent, &wrote] {
            let made = member::address(&key.public()).to_string();
            let is_known = key.public() == known.public();
            let address = if is_known {
                "al@a.example".into()
            } else {
                made
            };
            let code = key.public().to_vec();
            let invite = pb::CreateInvite {
                code_hash: invite_code_hash(&code).to_vec(),
                ..Default::default()
            };
            write(&owner, Change::CreateInvite(invite));
            let join = pb::Join {
                invite_code: code,
                identity_document: Some(document(key, "Alice", address)),
                ..Default::default()
            };
            write(key, Change::Join(join));
        }
        let certificate = issue_device_certificate(&bot, device.public(), "Bot", 1);
        let content = DocumentContent {
            recovery: RecoveryKey::generate().public(),
            address: Address::parse("news@bot.invalid").unwrap(),
            display_name: "News".into(),
            devices: vec![certificate.clone()],
            revoked: vec![],
            version: 1,
        };
        let keys = Keys {
            secrets: Secrets::first(bot.to_seed()),
            document: sign_document(&bot, &content),
            identity: bot,
            device,
            certificate,
        };
        let e = Engine::new(keys, "chat.example", Intent::SignIn).unwrap();
        let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        state.log = log;
        let of = document(&ada, "Ada", "ada@a.example".into());
        let of = moose_core::identity::verify_document(&of).unwrap();
        state.member_profiles = vec![member::bound_profile(&ada, &of, &wrote)];
        state.behind_keys = vec![pb::BehindKey {
            member_key: wrote.public().to_vec(),
            uncounted: true,
            ..Default::default()
        }];
        let e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        assert_eq!(e.community().unwrap().members.len(), 4);
        assert_eq!(named(&e, &known.public()), ("Alice".into(), None));
        assert_eq!(named(&e, &silent.public()), (String::new(), None));
        let doubt = Some(SenderDoubt::NotConfirmed);
        assert_eq!(named(&e, &wrote.public()), ("Ada".into(), doubt));
    }

    #[test]
    fn a_program_is_told_where_it_isnt_certain_who_the_sender_is() {
        let given = |sender_doubt| {
            let text = Incoming::Message {
                channel: 1,
                channel_name: "general".into(),
                id: 1,
                sender: "ab".into(),
                sender_name: "Ann".into(),
                sender_doubt,
                text: "hello".into(),
                bot: false,
            };
            let command = Incoming::Command {
                channel: 1,
                channel_name: "general".into(),
                id: 1,
                sender: "ab".into(),
                sender_name: "Ann".into(),
                sender_doubt,
                name: "ban".into(),
                args: String::new(),
            };
            [text, command].map(|one| {
                let given = serde_json::to_value(one).unwrap();
                assert_eq!(given["senderName"], "Ann");
                given.get("senderDoubt").cloned()
            })
        };
        assert_eq!(given(None), [None, None]);
        for (unsure, name) in [
            (Unsure::Doubted, "maybeSomeoneElse"),
            (Unsure::Unconfirmed, "notConfirmed"),
            (Unsure::Unread, "keysChanged"),
        ] {
            let name = Some(serde_json::Value::from(name));
            assert_eq!(given(Some(unsure.into())), [name.clone(), name]);
        }
    }

    #[test]
    fn a_bot_goes_on_from_the_newest_id_an_earlier_version_kept() {
        let dir = std::env::temp_dir().join(format!("moose-bot-kept-{}", std::process::id()));
        State::init(&dir, "Weather").unwrap();
        std::fs::write(dir.join(NEWEST_HANDED_FILE), r#"{"7":41}"#).unwrap();
        let handed = State::load(&dir).unwrap().handed;
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((handed[&7].lacks(41), handed[&7].lacks(42)), (false, true));
    }

    /// A server put back to a backup gives messages another id as their
    /// writers' apps send them again.
    #[tokio::test]
    async fn a_message_stored_again_under_another_id_is_handed_on_once_also_after_a_restart() {
        let dir = std::env::temp_dir().join(format!("moose-bot-said-{}", std::process::id()));
        let mut state = State::init(&dir, "Weather").unwrap();
        let (done, given) = mpsc::unbounded_channel();
        let mut receipts = Receipts {
            done,
            given,
            waiting: BTreeMap::new(),
        };
        let waited = |said: &str, ids: Vec<u64>| Waited {
            receivers: 2,
            said: said.into(),
            ids,
        };
        let first = receipts.expect(1, 9, waited("a", vec![9]));
        assert!(!receipts.is_again(1, 9, "a", false), "the same one");
        assert!(!receipts.is_again(1, 10, "b", false) && !receipts.is_again(2, 10, "a", false));
        // It comes again while the first isn't dealt with: a bot killed now
        // gets it at its next start.
        assert!(receipts.is_again(1, 700, "a", false));
        Receipt::give(Some(first.clone()));
        receipts.next(&mut state.handed).await;
        assert!(state.handed.is_empty());
        Receipt::give(Some(first));
        receipts.next(&mut state.handed).await;
        // A reply's id is no page's.
        let reply = receipts.expect(1, 701, waited("c", vec![]));
        assert!(receipts.is_again(1, 702, "c", true));
        Receipt::give(Some(reply.clone()));
        Receipt::give(Some(reply));
        receipts.next(&mut state.handed).await;
        state.save_handed().unwrap();
        let handed = State::load(&dir).unwrap().handed;
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(handed[&1].ids, BTreeSet::from([9, 700]));
        assert_eq!(handed[&1].said, ["a", "c"]);
        // One of a bot from before.
        let old: Handed = serde_json::from_str(r#"{"start":3,"ids":[5]}"#).unwrap();
        assert!(old.said.is_empty() && !old.lacks(5));
    }

    /// A server put back to a backup stores a message again after the bot
    /// dealt with it.
    #[test]
    fn a_message_dealt_with_is_not_handed_on_under_another_id() {
        let dir = std::env::temp_dir().join(format!("moose-bot-again-{}", std::process::id()));
        let state = State::init(&dir, "Weather").unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let mut engine = state.engine("chat.example").unwrap();
        let (incoming, mut heard) = mpsc::unbounded_channel();
        let secret = state.parts().unwrap().2;
        let mut session = Session {
            engine: &mut engine,
            secret: &secret,
            me: state.identity(),
            incoming: &incoming,
            forward: None,
            waiting: BTreeMap::new(),
            awaits_adding: &mut false,
            post: None,
        };
        let (done, given) = mpsc::unbounded_channel();
        let mut receipts = Receipts {
            done,
            given,
            waiting: BTreeMap::new(),
        };
        let handed = Handed {
            said: VecDeque::from([hex(&[7; 16])]),
            ..Handed::from(9)
        };
        let mut before = BTreeMap::from([(1, handed)]);
        let mut now = before.clone();
        let mut hears = |id: u64, reference: [u8; 16]| {
            let event = Event::Message(Box::new(message(id, reference)));
            session.heard(event, &mut before, &mut receipts, &mut now);
            now[&1].lacks(id)
        };
        assert!(!hears(700, [7; 16]), "noted, so no start asks for it again");
        assert!(heard.try_recv().is_err());
        assert!(hears(701, [8; 16]));
        assert!(matches!(
            heard.try_recv().unwrap().incoming,
            Incoming::Message { id: 701, .. }
        ));
    }

    /// One said in channel 1.
    fn message(id: u64, reference: [u8; 16]) -> Message {
        let sender = SigningKey::generate().public();
        Message {
            secret: 0,
            channel: 1,
            id,
            sender,
            device: sender,
            sent_at: 0,
            server_time: 0,
            disappears_after: 0,
            kind: rich::Kind::Text,
            text: "hello".into(),
            attachments: vec![],
            profile_key: vec![],
            reference,
            reply_to: None,
            target_ref: None,
            emoji: vec![],
            previews: vec![],
            history: false,
            thread: None,
            title: String::new(),
            hash: [0; 32],
            replies: 0,
            last_reply_at: 0,
            last_reply: 0,
            held: None,
            command: None,
            call: Default::default(),
            poll: None,
            server_knows: true,
            by_moderator: false,
            tags: None,
            library: None,
        }
    }

    /// As on a disk that is full for some seconds.
    #[tokio::test]
    async fn a_bot_whose_state_cannot_be_saved_for_a_while_goes_on() {
        let dir = std::env::temp_dir().join(format!("moose-bot-full-{}", std::process::id()));
        State::init(&dir, "Weather").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = Config {
            server: "chat.example".into(),
            gateway: Some(format!("ws://{}/", listener.local_addr().unwrap())),
            forward: None,
        };
        let (incoming, mut heard) = mpsc::unbounded_channel::<Handing>();
        let (outgoing, asked) = mpsc::unbounded_channel();
        // Each connection ends at once, and the state is saved after each.
        let serving = async {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                drop(tokio_tungstenite::accept_async(stream).await);
            }
        };
        // Nothing can be written where a folder is in the way.
        let partial = dir.join(format!("{STATE_FILE}.partial"));
        std::fs::create_dir(&partial).unwrap();
        let written = || {
            let file = std::fs::metadata(dir.join(STATE_FILE)).unwrap();
            file.modified().unwrap()
        };
        let first = written();
        let watching = async {
            let mut told = 0;
            while told < 2 {
                let Incoming::Error { message } = heard.recv().await.unwrap().done() else {
                    continue;
                };
                told += usize::from(message.contains("couldn't be saved"));
            }
            std::fs::remove_dir(&partial).unwrap();
            while written() == first {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            drop(outgoing);
            std::future::pending::<()>().await;
        };
        let ended = tokio::select! {
            ended = run(&dir, config, incoming, asked) => ended,
            () = serving => unreachable!(),
            () = watching => unreachable!(),
            () = tokio::time::sleep(Duration::from_secs(60)) => panic!("not back in a minute"),
        };
        std::fs::remove_dir_all(&dir).unwrap();
        ended.unwrap();
    }

    #[test]
    fn a_bot_is_named_within_what_a_community_takes() {
        let dir = std::env::temp_dir().join(format!("moose-bot-name-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for refused in ["", &"w".repeat(MAX_BOT_NAME + 1), "Weather\n"] {
            assert!(
                matches!(State::init(&dir, refused), Err(BotError::BadName)),
                "{refused:?}"
            );
        }
        let longest = "w".repeat(MAX_BOT_NAME);
        let made = State::init(&dir, &longest);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(made.is_ok(), "{} characters refused", MAX_BOT_NAME);
    }

    /// What becomes of the connections a bot makes.
    #[derive(Clone, Copy)]
    enum Fate {
        /// Taken, and never answered.
        Unanswered,
        /// Gone once open, with no word of it.
        Dead,
        /// Open and quiet, as in a channel where nobody writes.
        Quiet,
        /// Open, with a frame that takes three pings to arrive.
        Slow,
    }

    /// How many connections a bot makes in `seconds` where each meets
    /// `fate`, and when its state file was written after two and at the end.
    async fn connections(
        name: &str,
        fate: Fate,
        seconds: u64,
    ) -> (usize, [std::time::SystemTime; 2]) {
        let dir = std::env::temp_dir().join(format!("moose-bot-{name}-{}", std::process::id()));
        State::init(&dir, "Weather").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = Config {
            server: "chat.example".into(),
            gateway: Some(format!("ws://{}/", listener.local_addr().unwrap())),
            forward: None,
        };
        let (incoming, _heard) = mpsc::unbounded_channel();
        let (_outgoing, asked) = mpsc::unbounded_channel();
        let mut came = 0;
        let mut open = tokio::task::JoinSet::new();
        let taking = async {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                came += 1;
                open.spawn(async move {
                    if matches!(fate, Fate::Unanswered) {
                        std::future::pending::<()>().await;
                    }
                    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                    if matches!(fate, Fate::Dead) {
                        std::future::pending::<()>().await;
                    }
                    if matches!(fate, Fate::Slow) {
                        // One text of 300 bytes, ten at a time.
                        let mut frame = vec![0x81, 126, 1, 44];
                        frame.resize(4 + 300, b'a');
                        let mut step = tokio::time::interval(Duration::from_millis(100));
                        for part in frame.chunks(10) {
                            step.tick().await;
                            if socket.get_mut().write_all(part).await.is_err() {
                                return;
                            }
                        }
                    }
                    while let Some(Ok(_)) = socket.next().await {}
                });
            }
        };
        let written = || {
            let file = std::fs::metadata(dir.join(STATE_FILE)).unwrap();
            file.modified().unwrap()
        };
        let watching = async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let early = written();
            tokio::time::sleep(Duration::from_secs(seconds - 2)).await;
            [early, written()]
        };
        let written = tokio::select! {
            ended = run(&dir, config, incoming, asked) => panic!("the bot ended: {ended:?}"),
            () = taking => unreachable!(),
            written = watching => written,
        };
        std::fs::remove_dir_all(&dir).unwrap();
        (came, written)
    }

    #[tokio::test]
    async fn a_connection_that_went_dead_is_made_again() {
        let (unanswered, dead) = tokio::join!(
            connections("unanswered", Fate::Unanswered, 6),
            connections("dead", Fate::Dead, 10)
        );
        assert!(unanswered.0 >= 2, "waits on a server that never answers");
        assert!(dead.0 >= 2, "waits on a connection nothing comes from");
    }

    #[tokio::test]
    async fn a_quiet_connection_stays_and_writes_nothing() {
        let (came, [early, late]) = connections("quiet", Fate::Quiet, 6).await;
        assert_eq!(came, 1);
        assert_eq!(early, late, "the state was written though nothing changed");
    }

    #[tokio::test]
    async fn a_frame_that_arrives_slowly_is_not_cut_off() {
        let (came, _) = connections("slow", Fate::Slow, 6).await;
        assert_eq!(came, 1, "cut off in the middle of a frame");
    }

    /// Ten changes in half a second, after five quiet seconds.
    #[tokio::test]
    async fn a_bot_quiet_then_busy_saves_its_state_once_in_a_while() {
        let dir = std::env::temp_dir().join(format!("moose-bot-busy-{}", std::process::id()));
        State::init(&dir, "Weather").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = Config {
            server: "chat.example".into(),
            gateway: Some(format!("ws://{}/", listener.local_addr().unwrap())),
            forward: None,
        };
        let (incoming, _heard) = mpsc::unbounded_channel();
        let (outgoing, asked) = mpsc::unbounded_channel();
        let answering = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(_)) = socket.next().await {}
            panic!("the bot hung up");
        };
        let changing = async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let mut written = std::collections::BTreeSet::new();
            for _ in 0..10 {
                let text = "hello".to_owned();
                outgoing.send(Outgoing::Send { channel: 1, text }).unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;
                let file = std::fs::metadata(dir.join(STATE_FILE)).unwrap();
                written.insert(file.modified().unwrap());
            }
            written.len()
        };
        let written = tokio::select! {
            ended = run(&dir, config, incoming, asked) => panic!("the bot ended: {ended:?}"),
            () = answering => unreachable!(),
            written = changing => written,
        };
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(written <= 3, "the state was written {written} times");
    }

    const DOOR: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn a_private_servers_door_is_kept_from_its_link_and_never_told() {
        let dir = std::env::temp_dir().join(format!("moose-bot-door-{}", std::process::id()));
        let mut state = State::init(&dir, "Weather").unwrap();
        let link = format!("https://chat.example/{DOOR}/\n");
        let kept = state.set_door(&link).map(|()| State::load(&dir).unwrap());
        let refused = ["", "https://chat.example/", "https://chat.example/invite"]
            .map(|link| state.set_door(link).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
        let door = kept.unwrap().saved.door;
        assert_eq!(door.as_deref(), Some(DOOR));
        assert_eq!(refused, [true; 3]);

        let url = gateway_at("chat.example", door.as_deref());
        assert_eq!(url, format!("wss://chat.example/{DOOR}/v1/gateway"));
        assert_eq!(
            gateway_at("chat.example", None),
            "wss://chat.example/v1/gateway"
        );
        for error in [format!("no {url} there"), format!("no /{DOOR}/v1/gateway")] {
            assert!(!unreached("chat.example", &url, &error).contains(DOOR));
        }
    }
}
