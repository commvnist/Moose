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
    let blinded: Vec<Blinded> = batches.iter().map(|&(_, _, n)| Blinded::new(n)).collect();
    let reply = client
        .request(Request::GetSendTokens(pb::GetSendTokens {
            batches: batches
                .iter()
                .zip(&blinded)
                .map(|(&(class, channel, _), b)| pb::TokenBatch {
                    class: class.to_u32(),
                    channel,
                    blinded: b.blinded.clone(),
                })
                .collect(),
        }))
        .await
        .unwrap();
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
            let info = moose_core::tokens::info(client.space, class, channel, after, answer.period);
            b.finish(&key, &info, &issued.evaluated, &issued.proof)
                .unwrap()
        })
        .collect();
    (answer, tokens)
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
    }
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
    let frame = pb::ClientFrame {
        request_id: 5,
        space,
        request: Some(request),
    };
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/sealed", server.addr))
        .body(frame.encode_to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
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
