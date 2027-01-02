//! Libraries, their items and release sets, for the tests that publish.

use moose_core::sets;
use moose_core::tokens::{Blinded, PLACES, Token, place_info, tokens_for_large, week};

use super::tokens::*;
use super::*;

/// What deletes the versions that [`publishing`] makes, and adds to them.
pub const VERSION: [u8; 32] = [7; 32];

/// Settings under which a test may build each channel's group by hand.
pub fn per_channel(config: &mut Config) {
    config.group_mode = moose_core::encryption::GroupMode::PerChannel;
}

/// Submits `change` by `author` and answers its sequence.
pub async fn change(client: &mut Client, author: Signer<'_>, change: Change) -> u64 {
    let entry = client.entry(author, change).await;
    client.submit(entry).await.unwrap().sequence
}

/// A new channel with a group of its own, and its epoch.
pub async fn channel(owner: &Person, client: &mut Client, library: bool) -> (u64, u64) {
    let create = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: if library { "downloads" } else { "chat" }.into(),
        library,
        ..Default::default()
    });
    let channel = change(client, owner.signer(), create).await;
    (channel, start_group(client, owner, channel).await)
}

/// A new library with a group of its own, and its epoch.
pub async fn library(owner: &Person, client: &mut Client) -> (u64, u64) {
    channel(owner, client, true).await
}

/// A message of 64 bytes in `channel`, as its own, in no thread.
pub fn message(channel: u64, epoch: u64) -> pb::SendMessage {
    pb::SendMessage {
        channel,
        epoch,
        envelope: vec![0xAB; 64],
        send_id: moose_server::random_bytes::<16>().to_vec(),
        ..Default::default()
    }
}

pub async fn send(client: &mut Client, m: pb::SendMessage) -> Result<u64, pb::Error> {
    match client.request(Request::SendMessage(m)).await? {
        Reply::MessageAccepted(m) => Ok(m.id),
        other => panic!("unexpected reply {other:?}"),
    }
}

/// A new item of the library: its root's id.
pub async fn item(client: &mut Client, channel: u64, epoch: u64) -> u64 {
    send(client, message(channel, epoch)).await.unwrap()
}

/// The places of this week and the last that `client`'s account has, and which
/// of its secrets they are by.
pub async fn places(client: &mut Client) -> Result<(u64, [Vec<Token>; 2]), pb::Error> {
    let this = week(now());
    let secrets = client.secrets.clone().expect("it signed in");
    let weeks = [this, this - 1].map(|week| {
        let asks = secrets.all();
        let drawn = asks.map(|s| Blinded::drawn(sets::places(s, 0, week), PLACES));
        (week, drawn.collect::<Vec<_>>())
    });
    let asked = weeks.iter().map(|(week, asks)| pb::PlacesAsked {
        week: *week,
        asks: (asks.iter())
            .map(|a| pb::BlindedPlaces {
                blinded: a.blinded.clone(),
            })
            .collect(),
    });
    let ask = pb::GetSendTokens {
        batches: vec![pb::TokenBatch {
            class: Class::Publish.to_u32(),
            channel: 0,
            blinded: Blinded::new(1).blinded,
        }],
        places: asked.collect(),
    };
    let Reply::SendTokens(answer) = client.ask(Request::GetSendTokens(ask)).await? else {
        panic!("no tokens");
    };
    let server: [u8; 32] = answer.key.as_slice().try_into().unwrap();
    let mut given = answer.places.into_iter();
    let got = weeks.map(|(week, asks)| {
        let given = given.next().unwrap();
        let Some(t) = given.tokens else {
            return vec![];
        };
        let ask = asks.into_iter().nth(given.ask as usize).unwrap();
        let info = place_info(0, week);
        ask.finish(&server, &info, &t.evaluated, &t.proof).unwrap()
    });
    Ok((this, got))
}

/// Opens a set as an app does, in the first place that is free. The set is
/// named as an app names it: by its id and its secret, one after the other.
pub async fn open_set(
    client: &mut Client,
    channel: u64,
    thread: u64,
    adds_to: u64,
) -> Result<pb::SetOpened, pb::Error> {
    open_with(client, channel, thread, (adds_to, VERSION)).await
}

/// The same, with `secret` for what would delete the version added to.
pub async fn open_with(
    client: &mut Client,
    channel: u64,
    thread: u64,
    (adds_to, secret): (u64, [u8; 32]),
) -> Result<pb::SetOpened, pb::Error> {
    let (week, places) = places(client).await?;
    let set: [u8; 16] = moose_server::random_bytes();
    let own = sets::secret(client.secrets.as_ref().unwrap().newest(), &set);
    let (answer, tokens) = fetch_tokens(client, &[(Class::Publish, channel, 1)]).await;
    let shown = |t: &Token| pb::SendToken {
        input: t.input.to_vec(),
        output: t.output.clone(),
    };
    let mut refused = None;
    for n in 0..PLACES {
        let open = pb::OpenSet {
            channel,
            thread,
            adds_to,
            set: set.to_vec(),
            secret: own.to_vec(),
            payment: Some(payment(&answer, &tokens[0])),
            week,
            places: places.iter().filter_map(|w| w.get(n)).map(shown).collect(),
            adds_secret: if adds_to == 0 {
                vec![]
            } else {
                secret.to_vec()
            },
        };
        match client.post(Request::OpenSet(open)).await {
            Ok(Reply::SetOpened(opened)) => {
                let set = [&set[..], &own].concat();
                return Ok(pb::SetOpened { set, ..opened });
            }
            Err(e) if e.code() == ErrorCode::AlreadyDone => refused = Some(e),
            Err(e) => return Err(e),
            other => panic!("unexpected reply {other:?}"),
        }
    }
    Err(refused.expect("a place was tried"))
}

/// A set for a new version of a new item.
pub async fn new_set(client: &mut Client, channel: u64, epoch: u64) -> Vec<u8> {
    let root = item(client, channel, epoch).await;
    open_set(client, channel, root, 0).await.unwrap().set
}

/// Starts an upload into `c.set`, named as [`open_set`] does, paying where what
/// the set holds isn't enough.
pub async fn upload(
    client: &mut Client,
    c: pb::CreateUpload,
) -> Result<pb::UploadReady, pb::Error> {
    let c = pb::CreateUpload {
        set: c.set[..16].to_vec(),
        set_secret: c.set[16..].to_vec(),
        ..c
    };
    let mut paid = None;
    loop {
        let ask = |pass| {
            Request::CreateUpload(pb::CreateUpload {
                pass: Some(pass),
                payment: paid.clone(),
                ..c.clone()
            })
        };
        match client.by_pass(c.channel, ask).await {
            Ok(Reply::UploadReady(ready)) => return Ok(ready),
            Err(e) if e.code() == ErrorCode::NotPermitted && paid.is_none() => {
                let class = Class::UploadLarge;
                let count = tokens_for_large(c.size);
                let (answer, tokens) = fetch_tokens(client, &[(class, c.channel, count)]).await;
                if tokens[0].is_empty() {
                    return Err(e);
                }
                paid = Some(payment(&answer, &tokens[0]));
            }
            Err(e) => return Err(e),
            other => panic!("unexpected reply {other:?}"),
        }
    }
}

pub async fn drop_set(client: &mut Client, channel: u64, set: &[u8]) -> Result<(), pb::Error> {
    give_up(client, channel, set, &[]).await
}

/// Gives up `blobs` of `set`, or all of it where none is named.
pub async fn give_up(
    client: &mut Client,
    channel: u64,
    set: &[u8],
    blobs: &[Vec<u8>],
) -> Result<(), pb::Error> {
    let ask = |pass| {
        Request::DropSet(pb::DropSet {
            set: set[..16].to_vec(),
            channel,
            secret: set[16..].to_vec(),
            pass: Some(pass),
            blobs: blobs.to_vec(),
        })
    };
    client.by_pass(channel, ask).await.map(|_| ())
}

/// The sets open in `channel`, as the server tells who shows the secrets `own`.
pub async fn all_sets(
    client: &mut Client,
    channel: u64,
    own: &[pb::OwnSet],
) -> Result<Vec<pb::UnfinishedSet>, pb::Error> {
    let ask = |pass| {
        Request::GetSets(pb::GetSets {
            channel,
            pass: Some(pass),
            own: own.to_vec(),
        })
    };
    match client.by_pass(channel, ask).await? {
        Reply::Sets(sets) => Ok(sets.sets),
        other => panic!("unexpected reply {other:?}"),
    }
}

/// The sets in `channel` that are `client`'s own, found as an app finds them
/// and named as [`open_set`] does.
pub async fn sets_in(client: &mut Client, channel: u64) -> Vec<pb::UnfinishedSet> {
    let open = all_sets(client, channel, &[]).await.unwrap();
    let secrets = client.secrets.clone().unwrap();
    let own = open.iter().filter_map(|s| {
        let id: [u8; 16] = s.set.as_slice().try_into().unwrap();
        let mut all = secrets.all().map(|account| sets::secret(account, &id));
        let secret = all.find(|secret| sets::holder(secret)[..] == s.holder)?;
        Some(pb::OwnSet {
            set: s.set.clone(),
            secret: secret.to_vec(),
        })
    });
    let own: Vec<pb::OwnSet> = own.collect();
    let found = all_sets(client, channel, &own).await.unwrap().into_iter();
    let mine = found.filter_map(|s| {
        let o = own.iter().find(|o| o.set == s.set)?;
        let set = [&s.set[..], &o.secret].concat();
        Some(pb::UnfinishedSet { set, ..s })
    });
    mine.collect()
}

/// The message that publishes `set` in the item `thread`; [`VERSION`] deletes it.
pub fn publishing(channel: u64, epoch: u64, thread: u64, set: &[u8]) -> pb::SendMessage {
    pb::SendMessage {
        thread,
        set: set[..16].to_vec(),
        set_secret: set[16..].to_vec(),
        delete_tag: moose_core::deletion::tag(&VERSION).to_vec(),
        ..message(channel, epoch)
    }
}

/// The message that publishes `set` in the item `thread`, sent as the app does:
/// by nobody in particular.
pub async fn publish_sealed(client: &mut Client, m: pb::SendMessage) -> Result<u64, pb::Error> {
    let (answer, tokens) = fetch_tokens(client, &[(Class::SendFiles, m.channel, 1)]).await;
    let m = pb::SendMessage {
        payment: Some(payment(&answer, &tokens[0])),
        ..m
    };
    match client.post(Request::SendMessage(m)).await? {
        Reply::MessageAccepted(m) => Ok(m.id),
        other => panic!("unexpected reply {other:?}"),
    }
}

/// A member joined by invite `code`, logged in.
pub async fn member(
    server: &TestServer,
    owner: &Person,
    owner_client: &mut Client,
    code: &[u8],
) -> (Person, Client) {
    change(owner_client, owner.signer(), invite(code)).await;
    let person = Person::new();
    let (mut client, _) = Client::login(server, &person).await;
    let entry = client.entry(person.signer(), join(&person, code)).await;
    client.submit(entry).await.unwrap();
    (person, client)
}
