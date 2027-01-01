//! Slash commands for bots, sealed to the bot's command key (from its card)
//! so that only the bot reads which command was used and its arguments.
//! The box binds the channel and the sender, so a member can't copy another
//! member's command into another channel or pass it off as their own.

use moose_proto::Message;
use moose_proto::v1 as pb;
use zeroize::Zeroizing;

use moose_crypto::keys::PublicKey;
use moose_crypto::sealed_box;
use moose_log::community::Id;

const LABEL: &[u8] = b"moose.v1 bot command";

/// The longest arguments a command carries, in bytes.
pub const MAX_ARGS: usize = 2000;

/// A bot's command secret, whose public half its card names.
pub struct CommandSecret(x25519_dalek::StaticSecret);

impl CommandSecret {
    pub fn generate() -> Self {
        Self(x25519_dalek::StaticSecret::random_from_rng(
            moose_crypto::chance::OsRng,
        ))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(x25519_dalek::StaticSecret::from(bytes))
    }

    pub fn to_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    pub fn public(&self) -> [u8; 32] {
        x25519_dalek::PublicKey::from(&self.0).to_bytes()
    }
}

/// Seals `name` and `args` for the bot `bot` whose command key is `key`,
/// as sent by `sender` in `channel`.
pub fn seal(
    bot: &PublicKey,
    key: &[u8; 32],
    name: &str,
    args: &str,
    channel: Id,
    sender: &PublicKey,
) -> pb::Command {
    let body = pb::CommandBody {
        name: name.to_owned(),
        args: args.to_owned(),
        channel,
        sender: sender.to_vec(),
    };
    pb::Command {
        bot: bot.to_vec(),
        sealed: sealed_box::seal(LABEL, key, &body.encode_to_vec()),
    }
}

/// Opens a command sent by `sender` in `channel`, if it was sealed to
/// `secret` and names that channel and sender; None otherwise.
pub fn open(
    secret: &CommandSecret,
    command: &pb::Command,
    channel: Id,
    sender: &PublicKey,
) -> Option<(String, String)> {
    let plain = sealed_box::open(LABEL, &secret.0, &command.sealed).ok()?;
    let body = pb::CommandBody::decode(plain.as_slice()).ok()?;
    (body.channel == channel
        && body.sender == sender.as_bytes().as_slice()
        && body.args.len() <= MAX_ARGS)
        .then_some((body.name, body.args))
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_crypto::keys::SigningKey;

    #[test]
    fn a_command_opens_only_for_its_bot_in_its_channel_from_its_sender() {
        let bot = SigningKey::generate().public();
        let secret = CommandSecret::generate();
        let alice = SigningKey::generate().public();
        let mallory = SigningKey::generate().public();
        let sealed = seal(&bot, &secret.public(), "weather", "paris", 7, &alice);
        assert_eq!(
            open(&secret, &sealed, 7, &alice),
            Some(("weather".into(), "paris".into()))
        );
        assert_eq!(open(&secret, &sealed, 8, &alice), None);
        assert_eq!(open(&secret, &sealed, 7, &mallory), None);
        assert_eq!(open(&CommandSecret::generate(), &sealed, 7, &alice), None);
    }
}
