//! Libraries, their items and release sets, for the tests that publish.

use super::*;

/// Settings under which a test may build each channel's group by hand.
pub fn per_channel(config: &mut Config) {
    config.group_mode = moose_core::encryption::GroupMode::PerChannel;
}

/// Submits `change` by `author` and answers its sequence.
pub async fn change(client: &mut Client, author: &SigningKey, change: Change) -> u64 {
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
    let channel = change(client, &owner.identity, create).await;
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

pub async fn open_set(
    client: &mut Client,
    channel: u64,
    thread: u64,
    adds_to: u64,
) -> Result<pb::SetOpened, pb::Error> {
    let open = pb::OpenSet {
        channel,
        thread,
        adds_to,
    };
    match client.request(Request::OpenSet(open)).await? {
        Reply::SetOpened(opened) => Ok(opened),
        other => panic!("unexpected reply {other:?}"),
    }
}

/// A set for a new version of a new item.
pub async fn new_set(client: &mut Client, channel: u64, epoch: u64) -> Vec<u8> {
    let root = item(client, channel, epoch).await;
    open_set(client, channel, root, 0).await.unwrap().set
}

pub async fn drop_set(client: &mut Client, set: &[u8]) -> Result<(), pb::Error> {
    let drop = pb::DropSet { set: set.to_vec() };
    client.request(Request::DropSet(drop)).await.map(|_| ())
}

pub async fn sets_in(client: &mut Client, channel: u64) -> Vec<pb::UnfinishedSet> {
    match client
        .request(Request::GetSets(pb::GetSets { channel }))
        .await
        .unwrap()
    {
        Reply::Sets(sets) => sets.sets,
        other => panic!("unexpected reply {other:?}"),
    }
}

/// The message that publishes `set` in the item `thread`.
pub fn publishing(channel: u64, epoch: u64, thread: u64, set: &[u8]) -> pb::SendMessage {
    pb::SendMessage {
        thread,
        set: set.to_vec(),
        ..message(channel, epoch)
    }
}

/// A member joined by invite `code`, logged in.
pub async fn member(
    server: &TestServer,
    owner: &Person,
    owner_client: &mut Client,
    code: &[u8],
) -> (Person, Client) {
    change(owner_client, &owner.identity, invite(code)).await;
    let person = Person::new();
    let (mut client, _) = Client::login(server, &person).await;
    let entry = client.entry(&person.identity, join(&person, code)).await;
    client.submit(entry).await.unwrap();
    (person, client)
}
