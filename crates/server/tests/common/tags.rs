//! Waking by tags. Which tags a device leaves and a text names is the app's to
//! work out (`moose_client::wake`), so here they are made up.

use moose_core::wake::{self, Left, Needs, Tag};
use moose_server::push::{Address, Due, Kind};
use sha2::{Digest as _, Sha256};

use super::*;

/// What a device that hears of every text in a place leaves for that.
pub const TEXTS: Tag = [1; 16];
/// The one for mentions of its person.
pub const PERSON: Tag = [2; 16];
pub const EVERYONE: Tag = [3; 16];

pub fn left(tag: Tag, needs: Needs, urgent: bool) -> Left {
    Left {
        tag,
        needs,
        urgent,
        period: wake::period(now()),
    }
}

/// What a device leaves that is to hear of mentions, and of every text if
/// `all`.
pub fn heard(all: bool) -> Vec<Left> {
    let mut tags = vec![
        left(PERSON, Needs::Mention, true),
        left(EVERYONE, Needs::Everyone, true),
    ];
    tags.extend(all.then(|| left(TEXTS, Needs::Text, false)));
    tags
}

/// Has the server hold `tags` of the device of `client`, in place of `before`.
pub async fn leave(
    client: &mut Client,
    before: &[Left],
    tags: &[Left],
) -> Result<pb::TagsSet, pb::Error> {
    let drop = before.iter().filter(|one| !tags.contains(one));
    let set = pb::SetTags {
        before: wake::digest(&before.iter().copied().collect()).to_vec(),
        add: (tags.iter().filter(|one| !before.contains(one)))
            .map(|one| pb::WakeTag {
                tag: one.tag.to_vec(),
                needs: one.needs.number().into(),
                urgent: one.urgent,
                period: one.period,
            })
            .collect(),
        drop: drop.map(|one| one.tag.to_vec()).collect(),
    };
    match client.request(Request::SetTags(set)).await? {
        Reply::TagsSet(set) => Ok(set),
        other => panic!("unexpected reply {other:?}"),
    }
}

/// Names `tags` for a text of now in `channel`, which is said for everyone alone.
pub fn names(tags: &[Tag], shows: Needs, channel: u64) -> pb::WakeTags {
    pb::WakeTags {
        tags: tags.iter().map(|tag| tag.to_vec()).collect(),
        at: now(),
        shows: shows.number().into(),
        channel: if shows == Needs::Everyone { channel } else { 0 },
        payment: None,
    }
}

/// Pushes to the device that signed in with `session`, by `tag`, as when that
/// was found; whether it has somewhere to push to.
pub async fn push_by(server: &moose_server::App, session: &str, tag: Tag, kind: Kind) -> bool {
    use base64::Engine as _;
    let session = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(session);
    let session = Sha256::digest(session.unwrap()).to_vec();
    let row: Option<(String, String, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT s.name, p.endpoint, p.p256dh, p.auth
         FROM push_subscriptions p JOIN account_sessions s ON s.token_hash = p.session
         WHERE p.session = $1 AND s.expires_at > now()",
    )
    .bind(&session)
    .fetch_optional(&server.pool)
    .await
    .unwrap();
    let Some((account, endpoint, p256dh, auth)) = row else {
        return false;
    };
    let to = Address {
        endpoint,
        p256dh,
        auth,
    };
    let due = Due {
        account,
        session,
        to,
        kind,
        tag: Some(tag),
    };
    server.push.go(server, vec![due]).await;
    true
}
