//! A ComVOIP bot: a member of one community with keys of its own, kept in
//! a state folder on its owner's machine. An admin adds it by its card
//! (printed by [`State::card`]) and grants it channels; it reads and sends
//! only there, end to end encrypted like any member.
//!
//! [`run`] keeps the bot connected, hands each message and each command
//! sealed to it to the caller as an [`Incoming`], sends each [`Outgoing`]
//! the caller gives, and, with a forward URL, posts each one as signed
//! JSON. The `comvoip-bot` CLI wraps it, speaking JSON lines.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use comvoip_client::{Engine, Event, Intent, Keys};
use comvoip_core::address::{Address, suggest_name};
use comvoip_core::bot_commands::{self, CommandSecret};
use comvoip_core::community::{Id, MAX_BOT_NAME, sign_card, valid_bot_name};
use comvoip_core::identity::{
    DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
};
use comvoip_core::keys::{PublicKey, SigningKey, random_bytes};
use comvoip_core::names;
use comvoip_proto::Message as _;
use comvoip_proto::v1::Signed;
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// The state file in the state folder.
pub const STATE_FILE: &str = "bot.json";
/// The host part of every bot's address: bots have no home server.
pub const BOT_HOST: &str = "bot.invalid";
/// Pauses between connection attempts: 1 s, doubling to 30 s.
const RECONNECT_FIRST: Duration = Duration::from_secs(1);
const RECONNECT_MOST: Duration = Duration::from_secs(30);
/// How often the engine's state is saved while connected.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// A forward POST's timeout, and the pauses before its retries.
const FORWARD_TIMEOUT: Duration = Duration::from_secs(10);
const FORWARD_RETRIES: [u64; 3] = [1, 3, 9];

#[derive(Debug, thiserror::Error)]
pub enum BotError {
    #[error("no bot in {0}: run `comvoip-bot init --name <name>` first")]
    NoState(PathBuf),
    #[error("a bot is already set up in {0}")]
    Exists(PathBuf),
    #[error("the state file {0} doesn't parse ({1})")]
    BadState(PathBuf, String),
    #[error("a bot's name is 1 to {MAX_BOT_NAME} characters, with no control characters")]
    BadName,
    #[error("a command is `name: description`, its name 1 to 32 of a-z 0-9 _ -")]
    BadCommand,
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
}

/// A bot's keys and its engine's saved state.
pub struct State {
    dir: PathBuf,
    saved: Saved,
    /// The id of the newest message handed on in each channel, kept in a
    /// file of its own ([`HANDED_FILE`]), written each time it changes.
    handed: BTreeMap<Id, u64>,
}

/// Where a bot keeps the newest message id it handed on in each channel,
/// beside [`STATE_FILE`]: small, so it is written after every message
/// handed on, where the engine's state is written only now and then.
pub const HANDED_FILE: &str = "handed.json";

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
        let handed_path = dir.join(HANDED_FILE);
        let handed = match std::fs::read_to_string(&handed_path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| BotError::BadState(handed_path, e.to_string()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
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
                comvoip_core::community::valid_command_name(name) && description.len() <= 100
            });
        if !valid {
            return Err(BotError::BadCommand);
        }
        self.saved.commands = commands;
        self.save()
    }

    /// The bot's card, as the code an admin pastes to add it: its
    /// identity document, name, command key and commands, signed by it.
    pub fn card(&self) -> String {
        let (identity, _, command, _, document, _) = self.parts().expect("checked at load");
        B64.encode(
            sign_card(
                &identity,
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
    if !comvoip_core::community::valid_command_name(&name) {
        return Err(BotError::BadCommand);
    }
    Ok((name, description.trim().to_owned()))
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
    /// Signed in; `member` once an admin has added it.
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
        /// The sender's identity, hex.
        sender: String,
        sender_name: String,
        text: String,
        /// Whether the sender is a bot.
        bot: bool,
        /// A relayed webhook post's webhook.
        #[serde(skip_serializing_if = "Option::is_none")]
        webhook: Option<Id>,
    },
    /// A command sealed to this bot, opened.
    #[serde(rename_all = "camelCase")]
    Command {
        channel: Id,
        channel_name: String,
        id: u64,
        sender: String,
        sender_name: String,
        name: String,
        args: String,
    },
    Error {
        message: String,
    },
}

/// What the bot is asked to do.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Outgoing {
    /// Sends `text` in `channel` (a channel the bot may send in).
    Send { channel: Id, text: String },
}

/// Runs the bot in `dir` until `outgoing` closes: connects, reconnecting
/// after 1 s doubling to 30 s; gives each message and command as an
/// [`Incoming`] to `incoming`; sends each [`Outgoing`]; saves the engine's
/// state before sending anything that changes it, every 10 s, and on
/// return.
pub async fn run(
    dir: &Path,
    config: Config,
    incoming: mpsc::UnboundedSender<Incoming>,
    mut outgoing: mpsc::UnboundedReceiver<Outgoing>,
) -> Result<(), BotError> {
    let mut state = State::load(dir)?;
    let server_name = config.server.clone();
    let gateway = config
        .gateway
        .clone()
        .unwrap_or_else(|| format!("wss://{}/v1/gateway", config.server));
    let mut engine = match state.engine(&server_name) {
        Ok(engine) => engine,
        Err(e) => {
            let _ = incoming.send(Incoming::Error {
                message: format!("The saved state didn't restore ({e}); starting afresh."),
            });
            state.saved.engine = None;
            state
                .engine(&server_name)
                .map_err(|e| BotError::BadState(dir.join(STATE_FILE), e))?
        }
    };
    let (_, _, secret, forward_key, _, _) = state.parts().expect("checked at load");
    let me = state.identity();
    let forward = config.forward.clone().map(|url| Forward {
        url,
        key: forward_key,
        client: reqwest::Client::new(),
    });
    let mut pause = RECONNECT_FIRST;
    loop {
        let session = Session {
            engine: &mut engine,
            secret: &secret,
            me,
            incoming: &incoming,
            forward: forward.as_ref(),
        };
        let ended = match tokio_tungstenite::connect_async(gateway.as_str()).await {
            Ok((socket, _)) => {
                session
                    .run(socket, &mut outgoing, &mut state, &mut pause)
                    .await
            }
            Err(e) => {
                let _ = incoming.send(Incoming::Error {
                    message: format!(
                        "Couldn't reach {gateway} ({e}); trying again in {}s.",
                        pause.as_secs()
                    ),
                });
                Ended::Dropped
            }
        };
        engine.disconnected();
        state.saved.engine = Some(B64.encode(engine.snapshot()));
        state.save()?;
        if ended == Ended::Closed {
            return Ok(());
        }
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            // Sends asked for while away wait in the channel; a closed one
            // ends the run.
            () = outgoing.closed_or_never() => return Ok(()),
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
    /// POSTs `body` signed with `X-ComVOIP-Signature: sha256=<hex HMAC>`,
    /// retried after 1, 3 and 9 s; a body that never lands is reported.
    fn send(&self, body: String, incoming: mpsc::UnboundedSender<Incoming>) {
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
                    .header("x-comvoip-signature", &signature)
                    .body(body.clone())
                    .send()
                    .await;
                match sent {
                    Ok(r) if r.status().is_success() => return,
                    Ok(r) => last = format!("answered {}", r.status()),
                    Err(e) => last = e.to_string(),
                }
            }
            let _ = incoming.send(Incoming::Error {
                message: format!(
                    "A message couldn't be forwarded to {url} ({last}); it was dropped."
                ),
            });
        });
    }
}

struct Session<'a> {
    engine: &'a mut Engine,
    secret: &'a CommandSecret,
    me: PublicKey,
    incoming: &'a mpsc::UnboundedSender<Incoming>,
    forward: Option<&'a Forward>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Session<'_> {
    async fn run(
        mut self,
        mut socket: tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        outgoing: &mut mpsc::UnboundedReceiver<Outgoing>,
        state: &mut State,
        pause: &mut Duration,
    ) -> Ended {
        let mut save = tokio::time::interval(SAVE_EVERY);
        // What was handed on before this connection: a history message goes
        // only if newer, so what was said while the bot was stopped goes
        // once, however live messages and history pages interleave.
        // (The engine itself shows no message twice in one run, live and
        // again from history.)
        let mut floor = state.handed.clone();
        loop {
            let (frames, events) = self.engine.take();
            // Not needed beside a state saved whole; left there they pile up.
            self.engine.take_queued();
            // Saved before the server sees what the frames change, so a
            // bot stopped at any moment restarts with the groups it holds.
            if !frames.is_empty() {
                state.saved.engine = Some(B64.encode(self.engine.snapshot()));
                if let Err(e) = state.save() {
                    self.tell(format!("The state couldn't be saved ({e})."));
                    return Ended::Dropped;
                }
            }
            for frame in frames {
                if socket.send(WsMessage::Binary(frame.into())).await.is_err() {
                    return Ended::Dropped;
                }
            }
            let before = state.handed.clone();
            // History of a channel the bot never read before is what was
            // said before it could read there: it only marks where to start,
            // opened or not (an empty one starts at 0).
            for event in &events {
                if let Event::HistoryRead { channel, newest } = *event
                    && !floor.contains_key(&channel)
                {
                    let newest = newest.unwrap_or(0);
                    floor.insert(channel, newest);
                    let entry = state.handed.entry(channel).or_default();
                    *entry = (*entry).max(newest);
                }
            }
            for event in events {
                if matches!(event, Event::SignedIn { .. }) {
                    *pause = RECONNECT_FIRST;
                }
                self.heard(event, &floor, &mut state.handed);
            }
            // Written once handed on: a bot killed in between hands a
            // message on twice rather than never.
            if state.handed != before
                && let Err(e) = state.save_handed()
            {
                self.tell(format!("The state couldn't be saved ({e})."));
            }
            let wakeup = self.engine.next_wakeup().map(|at| {
                tokio::time::Instant::now() + Duration::from_millis(at.saturating_sub(now_ms()))
            });
            tokio::select! {
                frame = socket.next() => match frame {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        if let Err(e) = self.engine.receive(&bytes, now_ms()) {
                            self.tell(format!("The server sent something unreadable ({e}); reconnecting."));
                            return Ended::Dropped;
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => return Ended::Dropped,
                },
                asked = outgoing.recv() => match asked {
                    Some(Outgoing::Send { channel, text }) => self.engine.send_text(channel, &text, now_ms()),
                    None => {
                        let _ = socket.close(None).await;
                        return Ended::Closed;
                    }
                },
                () = sleep_until(wakeup) => self.engine.tick(now_ms()),
                _ = save.tick() => {
                    state.saved.engine = Some(B64.encode(self.engine.snapshot()));
                    if let Err(e) = state.save() {
                        self.tell(format!("The state couldn't be saved ({e})."));
                    }
                }
            }
        }
    }

    fn tell(&self, message: String) {
        let _ = self.incoming.send(Incoming::Error { message });
    }

    fn heard(&mut self, event: Event, floor: &BTreeMap<Id, u64>, handed: &mut BTreeMap<Id, u64>) {
        let incoming = match event {
            Event::SignedIn { member } => Incoming::Ready { member },
            Event::Failed { message, .. } => Incoming::Error { message },
            Event::Message(m) if m.sender != self.me => {
                if m.history && floor.get(&m.channel).is_none_or(|f| m.id <= *f) {
                    return;
                }
                let entry = handed.entry(m.channel).or_default();
                *entry = (*entry).max(m.id);
                let community = self.engine.community();
                // Names as members see them: sealed ones opened, and a
                // member key's holder by the identity its profile names.
                let names_key = self.engine.names_key();
                let channel_name = community
                    .and_then(|c| c.channels.get(&m.channel))
                    .map(|c| {
                        names::show(
                            names_key.as_ref(),
                            names::Field::ChannelName,
                            &c.name,
                            &c.sealed_name,
                        )
                    })
                    .unwrap_or_default();
                let sender_name = match self.engine.member_profile(&m.sender) {
                    Some(document) => document.display_name.clone(),
                    None => community
                        .and_then(|c| c.members.get(&m.sender))
                        .map(|s| s.identity.document().display_name.clone())
                        .unwrap_or_default(),
                };
                let bot = community.is_some_and(|c| c.is_bot(&m.sender));
                match &m.command {
                    Some(command) if command.bot == self.me.as_bytes().as_slice() => {
                        let Some((name, args)) =
                            bot_commands::open(self.secret, command, m.channel, &m.sender)
                        else {
                            self.tell(format!(
                                "A command for this bot in #{channel_name} from {sender_name} didn't open, or names another channel or sender; it was dropped."
                            ));
                            return;
                        };
                        Incoming::Command {
                            channel: m.channel,
                            channel_name,
                            id: m.id,
                            sender: hex(m.sender.as_bytes()),
                            sender_name,
                            name,
                            args,
                        }
                    }
                    // Another bot's.
                    Some(_) => return,
                    None => Incoming::Message {
                        channel: m.channel,
                        channel_name,
                        id: m.id,
                        sender: hex(m.sender.as_bytes()),
                        sender_name,
                        text: m.text,
                        bot,
                        webhook: m.webhook,
                    },
                }
            }
            _ => return,
        };
        if let Some(forward) = self.forward
            && matches!(
                incoming,
                Incoming::Message { .. } | Incoming::Command { .. }
            )
        {
            forward.send(
                serde_json::to_string(&incoming).expect("serialises"),
                self.incoming.clone(),
            );
        }
        let _ = self.incoming.send(incoming);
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

    #[test]
    fn a_bot_is_named_within_what_a_community_takes() {
        let dir = std::env::temp_dir().join(format!("comvoip-bot-name-{}", std::process::id()));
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
}
