//! Stored files, and how a member's app, or one that was a member's, asks for
//! them.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moose_core::tokens::{Blinded, shared_input};

use super::tokens::{Class, fetch_tokens, payment};
use super::*;

/// A stored file of `space`, by its blob: as a message of before brought it,
/// whose secret whoever read that has for good.
pub async fn stored(server: &TestServer, space: u64, bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let blob: [u8; 16] = moose_server::random_bytes();
    let message = i64::from(u32::from_be_bytes(moose_server::random_bytes())) + 1_000_000;
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES ($1, $2, 1, '', 1, '\\x01', $3, false)",
    )
    .bind(message)
    .bind(space as i64)
    .bind(now() as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash,
                            complete, message, attached_at, created_at)
         VALUES ($1, $2, 1, '', $3, '\\x', 0, $4, true, $5, $6, $6)",
    )
    .bind(blob.as_slice())
    .bind(space as i64)
    .bind(bytes.len() as i64)
    .bind(sha2::Sha256::digest(b"secret").to_vec())
    .bind(message)
    .bind(now() as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    let blob: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(server.app.config.media_dir.join(&blob), bytes).unwrap();
    blob
}

/// Asks for a stored file from byte `from` on, with `pass`: the status and
/// what came.
pub async fn read(
    server: &TestServer,
    blob: &str,
    pass: Option<&str>,
    from: u64,
) -> (u16, Vec<u8>) {
    let mut asked = reqwest::Client::new()
        .get(format!("http://{}/v1/media/{blob}", server.addr))
        .bearer_auth(URL_SAFE_NO_PAD.encode(b"secret"));
    if let Some(pass) = pass {
        asked = asked.header("moose-pass", pass);
    }
    if from > 0 {
        asked = asked.header("range", format!("bytes={from}-"));
    }
    let answer = asked.send().await.unwrap();
    let status = answer.status().as_u16();
    (status, answer.bytes().await.unwrap().to_vec())
}

/// The pass a member's app makes of a READ token it fetched in the community.
pub async fn own_pass(client: &mut Client) -> Option<String> {
    let (answer, tokens) = fetch_tokens(client, &[(Class::Read, 0, 1)]).await;
    let pass = payment(&answer, tokens[0].get(..1)?);
    Some(URL_SAFE_NO_PAD.encode(pass.encode_to_vec()))
}

/// The pass of the conversation that `client` has open, or one made of
/// `input` in place of what its members ask for.
pub async fn pass_of(client: &mut Client, input: Option<[u8; 32]>) -> Result<String, pb::Error> {
    let space = client.space;
    let blinded = Blinded::of(vec![input.unwrap_or_else(|| shared_input(space))]);
    let batch = pb::TokenBatch {
        class: Class::Read.to_u32(),
        channel: 0,
        blinded: blinded.blinded.clone(),
    };
    let ask = Request::GetSendTokens(pb::GetSendTokens {
        batches: vec![batch],
    });
    let Reply::SendTokens(answer) = client.request(ask).await? else {
        panic!("no tokens")
    };
    let key: [u8; 32] = answer.key.as_slice().try_into().unwrap();
    let after = (answer.rights, answer.ended);
    let info = moose_core::tokens::info(space, Class::Read, 0, after, answer.period);
    let issued = &answer.batches[0];
    let tokens = blinded
        .finish(&key, &info, &issued.evaluated, &issued.proof)
        .expect("a token");
    Ok(URL_SAFE_NO_PAD.encode(payment(&answer, &tokens).encode_to_vec()))
}
