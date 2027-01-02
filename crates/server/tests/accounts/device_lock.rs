//! A device's share for remote wipe: what it opens what it keeps with.

use super::*;

pub fn lock_put(id: u8, auths: &[u8], keep: Option<u8>) -> Value {
    json!({
        "id": b64([id; 16]),
        "share": b64([id ^ 0xff; 32]),
        "auths": auths.iter().map(|a| b64([*a; 32])).collect::<Vec<_>>(),
        "keep": keep.map(|k| b64([k; 16])),
    })
}

pub async fn lock_open(http: &Http, id: u8, auth: u8) -> HttpReply {
    let body = json!({ "id": b64([id; 16]), "auth": b64([auth; 32]) });
    http.post("/v1/device-lock/open", body).await
}

#[tokio::test]
async fn a_network_tries_to_open_shares_60_times_an_hour() {
    let server = server().await;
    let http = Http::new(&server);
    for _ in 0..60 {
        assert_eq!(lock_open(&http, 1, 7).await.status, 404);
    }
    assert_eq!(lock_open(&http, 1, 7).await.status, 429);
}

#[tokio::test]
async fn a_device_s_share_opens_only_for_its_proofs_and_goes_after_ten_wrong_ones() {
    let server = server().await;
    let (http, _, laptop) = owner_at(&server).await;
    // The password alone holds no share.
    let ticket = password_login(&http, "owner", "pw").await.token();
    let refused = put_share(&http, &ticket, lock_put(1, &[7, 8], None)).await;
    assert_eq!(refused.status, 401, "{refused:?}");
    let put = put_share(&http, &laptop, lock_put(1, &[7, 8], None)).await;
    assert_eq!(put.status, 204, "{:?}", put.body);

    // Either proof opens it; a wrong one is counted, and a right one
    // after doesn't reset the count.
    let opened = lock_open(&http, 1, 8).await;
    assert_eq!(opened.status, 200);
    assert_eq!(opened.body["share"], b64([1 ^ 0xff; 32]));
    assert_eq!(opened.body["failures"], 0);
    for left in [9, 8, 7] {
        let wrong = lock_open(&http, 1, 9).await;
        assert_eq!(wrong.status, 403);
        assert_eq!(wrong.body["tries_left"], left);
    }
    assert_eq!(lock_open(&http, 1, 7).await.body["failures"], 3);
    assert_eq!(
        lock_open(&http, 1, 9).await.body["tries_left"],
        6,
        "a right proof doesn't reset the count"
    );
    // Three ways at most.
    let four = put_share(&http, &laptop, lock_put(1, &[7, 8, 9, 10], None)).await;
    assert_eq!(four.status, 400);
    let three = put_share(&http, &laptop, lock_put(1, &[7, 8, 9], None)).await;
    assert_eq!(three.status, 204, "{:?}", three.body);
    assert_eq!(lock_open(&http, 1, 9).await.status, 200);
    // Stored again (a new lock set), it counts from 0.
    let again = put_share(&http, &laptop, lock_put(1, &[7], None)).await;
    assert_eq!(again.status, 204);
    assert_eq!(lock_open(&http, 1, 7).await.body["failures"], 0);
    assert_eq!(
        lock_open(&http, 1, 8).await.status,
        403,
        "the dropped proof no longer opens it"
    );

    // The tenth wrong proof deletes it.
    for left in (0..9).rev() {
        assert_eq!(lock_open(&http, 1, 9).await.body["tries_left"], left);
    }
    assert_eq!(lock_open(&http, 1, 7).await.status, 404);
}

/// Stores a share for the device that is signed in as `token`.
pub async fn put_share(http: &Http, token: &str, share: Value) -> HttpReply {
    http.put_as("/v1/account/device-lock", token, share).await
}

#[tokio::test]
async fn a_device_s_shares_go_with_the_device() {
    let (server, _, _admin) = founded_with_invite(b"x", 0).await;
    let http = Http::new(&server);
    let (mut owner, laptop) = register(&http, "owner", "pw", invited(b"x")).await;
    let (_, other) = register(&http, "other", "pw", invited(b"x")).await;
    let (phone, phones) = another_at(&http, &laptop, &mut owner).await;
    let (mut tablet, tablets) = another_at(&http, &laptop, &mut owner).await;
    let put = async |token: &str, body: Value| put_share(&http, token, body).await.status;
    assert_eq!(put(&phones, lock_put(1, &[1], None)).await, 204);
    assert_eq!(put(&tablets, lock_put(2, &[2], None)).await, 204);
    assert_eq!(put(&laptop, lock_put(3, &[3], None)).await, 204);

    // A change keeps the current share beside the new one, and drops any
    // other of the device's.
    assert_eq!(put(&tablets, lock_put(4, &[4], Some(2))).await, 204);
    assert_eq!(lock_open(&http, 2, 2).await.status, 200);
    assert_eq!(lock_open(&http, 4, 4).await.status, 200);
    assert_eq!(put(&tablets, lock_put(5, &[5], Some(4))).await, 204);
    assert_eq!(lock_open(&http, 2, 2).await.status, 404);
    assert_eq!(lock_open(&http, 4, 4).await.status, 200);

    // Neither another account nor another device of the same takes or changes
    // a share it doesn't hold, and another account deletes none.
    assert_eq!(put(&other, lock_put(4, &[9], None)).await, 400);
    assert_eq!(put(&laptop, lock_put(4, &[9], Some(3))).await, 400);
    let fourth = format!("/v1/account/device-lock/{}", b64([4u8; 16]));
    assert_eq!(http.delete_as(&fourth, &other).await.status, 204);
    assert_eq!(lock_open(&http, 4, 4).await.status, 200);
    // Its own device deletes it.
    assert_eq!(http.delete_as(&fourth, &tablets).await.status, 204);
    assert_eq!(lock_open(&http, 4, 4).await.status, 404);

    // Removing the phone deletes its share; the others' stay.
    take_off(&http, &tablets, &mut tablet, &[phone.device.public()], "pw").await;
    assert_eq!(lock_open(&http, 1, 1).await.status, 404);
    assert_eq!(lock_open(&http, 5, 5).await.status, 200);
    assert_eq!(lock_open(&http, 3, 3).await.status, 200);
}

#[tokio::test]
async fn a_device_s_share_counts_every_wrong_proof_sent_at_once() {
    let server = server().await;
    let (http, _, laptop) = owner_at(&server).await;
    let put = put_share(&http, &laptop, lock_put(1, &[7], None)).await;
    assert_eq!(put.status, 204, "{:?}", put.body);
    // 50 wrong proofs at once, within the per-network limit of 60: each is
    // counted, so only ten are answered before the share goes.
    let replies = futures_util::future::join_all((0..50).map(|_| lock_open(&http, 1, 9))).await;
    let wrong = replies.iter().filter(|r| r.status == 403).count();
    let gone = replies.iter().filter(|r| r.status == 404).count();
    assert_eq!((wrong, gone), (10, 40));
}
