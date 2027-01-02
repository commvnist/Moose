//! What a member's app does to send without a name: fetching tokens and paying
//! with them.

use moose_core::tokens::{Blinded, Token};

pub use moose_core::tokens::Class;

use super::*;

/// Tokens fetched for each `(class, channel, count)`, unblinded against
/// the key the answer names; an empty list where none were issued.
pub async fn fetch_tokens(
    client: &mut Client,
    batches: &[(Class, u64, usize)],
) -> (pb::SendTokens, Vec<Vec<Token>>) {
    asked_tokens(client, batches).await.unwrap()
}

/// The same, or why the server answers none.
pub async fn asked_tokens(
    client: &mut Client,
    batches: &[(Class, u64, usize)],
) -> Result<(pb::SendTokens, Vec<Vec<Token>>), pb::Error> {
    let blinded: Vec<Blinded> = batches.iter().map(|&(_, _, n)| Blinded::new(n)).collect();
    let reply = client
        .ask(Request::GetSendTokens(pb::GetSendTokens {
            batches: batches
                .iter()
                .zip(&blinded)
                .map(|(&(class, channel, _), b)| pb::TokenBatch {
                    class: class.to_u32(),
                    channel,
                    blinded: b.blinded.clone(),
                })
                .collect(),
            places: vec![],
        }))
        .await?;
    let Reply::SendTokens(answer) = reply else {
        panic!("unexpected reply {reply:?}");
    };
    let key: [u8; 32] = answer.key.as_slice().try_into().unwrap();
    let tokens = batches
        .iter()
        .zip(blinded)
        .zip(&answer.batches)
        .map(|((&(class, channel, _), b), issued)| {
            if issued.evaluated.is_empty() {
                return vec![];
            }
            let after = (answer.rights, answer.ended);
            let info = if class.by_line() {
                moose_core::tokens::info_by_line(class, answer.ended, answer.period)
            } else {
                moose_core::tokens::info(client.space, class, channel, after, answer.period)
            };
            b.finish(&key, &info, &issued.evaluated, &issued.proof)
                .unwrap()
        })
        .collect();
    Ok((answer, tokens))
}

pub fn payment(answer: &pb::SendTokens, tokens: &[Token]) -> pb::TokenPayment {
    pb::TokenPayment {
        rights: answer.rights,
        ended: answer.ended,
        period: answer.period,
        tokens: tokens
            .iter()
            .map(|t| pb::SendToken {
                input: t.input.to_vec(),
                output: t.output.clone(),
            })
            .collect(),
        channel: 0,
        older: false,
    }
}

/// A payment of one token for `of`; NOT_PERMITTED where the server gives
/// `client` none.
pub async fn paid_by(
    client: &mut Client,
    (class, channel): (Class, u64),
) -> Result<pb::TokenPayment, pb::Error> {
    let (answer, tokens) = asked_tokens(client, &[(class, channel, 1)]).await?;
    if tokens[0].is_empty() {
        return Err(pb::Error {
            code: ErrorCode::NotPermitted.into(),
            message: "no token for it".into(),
            ..Default::default()
        });
    }
    Ok(payment(&answer, &tokens[0]))
}

/// The best pass for `channel` of the community that `client` is given now;
/// NOT_PERMITTED where it is given none.
pub async fn pass_for(client: &mut Client, channel: u64) -> Result<pb::TokenPayment, pb::Error> {
    for class in [Class::ReadOlder, Class::Read] {
        let (answer, tokens) = asked_tokens(client, &[(class, channel, 1)]).await?;
        if let Some(pass) = pass_from(&answer, &tokens[0], class, channel) {
            return Ok(pass);
        }
    }
    Err(pb::Error {
        code: ErrorCode::NotPermitted.into(),
        message: "no pass for it".into(),
        ..Default::default()
    })
}

/// A pass of `class` for `channel` of the community, where `client` is given
/// one.
pub async fn pass_of_class(
    client: &mut Client,
    class: Class,
    channel: u64,
) -> Option<pb::TokenPayment> {
    let (answer, tokens) = fetch_tokens(client, &[(class, channel, 1)]).await;
    pass_from(&answer, &tokens[0], class, channel)
}

fn pass_from(
    answer: &pb::SendTokens,
    tokens: &[Token],
    class: Class,
    channel: u64,
) -> Option<pb::TokenPayment> {
    Some(pb::TokenPayment {
        channel,
        older: class == Class::ReadOlder,
        ..payment(answer, tokens.get(..1)?)
    })
}

/// Posts `request` to `/v1/sealed` with no session.
pub async fn sealed(server: &TestServer, request: Request) -> Result<Reply, pb::Error> {
    sealed_in(server, 0, request).await
}

pub async fn sealed_in(
    server: &TestServer,
    space: u64,
    request: Request,
) -> Result<Reply, pb::Error> {
    post_to(server.addr, space, request).await
}

pub async fn post_to(addr: SocketAddr, space: u64, request: Request) -> Result<Reply, pb::Error> {
    let frame = pb::ClientFrame {
        request_id: 0,
        space,
        request: Some(request),
    };
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/v1/sealed"))
        .body(frame.encode_to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let frame = pb::ServerFrame::decode(response.bytes().await.unwrap()).unwrap();
    let Some(Frame::Response(r)) = frame.frame else {
        panic!("unexpected frame {frame:?}");
    };
    match r.result.unwrap() {
        Reply::Error(e) => Err(e),
        other => Ok(other),
    }
}

pub fn sealed_text(
    channel: u64,
    epoch: u64,
    envelope: Vec<u8>,
    send_id: Vec<u8>,
    payment: pb::TokenPayment,
) -> Request {
    Request::SendMessage(pb::SendMessage {
        channel,
        epoch,
        envelope,
        send_id,
        payment: Some(payment),
        ..Default::default()
    })
}
