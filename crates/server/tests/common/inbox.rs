//! Inbox items as apps seal and send them: shared by the tests.

use moose_core::inbox::{Kind, seal_item};
use moose_server::inbox::Posted;

use super::home::{Http, HttpReply, b64};
use super::*;

/// An item of `from`'s to `to`, with the id that is `id` throughout.
pub fn item(from: &Person, to: &Person, id: u8, kind: &Kind) -> Posted {
    Posted {
        id: b64([id; 16]),
        sealed: b64(seal_item(from.signer(), &to.state, now(), "Ann", kind).unwrap()),
    }
}

/// A friend request.
pub fn request(from: &Person, to: &Person, id: u8) -> Posted {
    item(from, to, id, &Kind::Friend)
}

/// Puts `item` into `to`'s inbox, as whoever's session `token` is.
pub async fn put_in(http: &Http, token: &str, to: &Person, item: &Posted) -> HttpReply {
    let inbox = format!("/v1/inbox/{}", b64(to.id().to_vec()));
    let body = serde_json::to_value(item).unwrap();
    http.post_json_as(&inbox, token, body).await
}
