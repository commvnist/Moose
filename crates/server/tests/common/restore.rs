//! A server put back to a backup, as `moose restore` does it.
#![allow(dead_code)]

use super::*;

/// The server's tables as they are now, kept in a schema of their own.
pub async fn back_up(server: &TestServer) {
    let mut db = server.pool.acquire().await.unwrap();
    for sql in [
        "CREATE SCHEMA bak",
        "DO $$ DECLARE t text; BEGIN
           FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'public' LOOP
             EXECUTE format('CREATE TABLE bak.%I AS TABLE public.%I', t, t);
           END LOOP; END $$",
    ] {
        sqlx::query(sql).execute(&mut *db).await.unwrap();
    }
}

/// Puts those back as `moose restore` does, which tells the server that it
/// `went_back`, so that it moves the steps of groups on. A server older than
/// that doesn't, nor does one whose owner hasn't said so yet. Then the
/// server starts again.
pub async fn put_back(server: TestServer, went_back: bool) -> TestServer {
    let mut db = server.pool.acquire().await.unwrap();
    for sql in [
        "SET session_replication_role = replica",
        "DO $$ DECLARE t text; BEGIN
           FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'bak' LOOP
             EXECUTE format('DELETE FROM public.%I', t);
             EXECUTE format('INSERT INTO public.%I SELECT * FROM bak.%I', t, t);
           END LOOP; END $$",
        "SET session_replication_role = DEFAULT",
        match went_back {
            true => "SET moose.went_back = 'yes'",
            false => "SET moose.went_back = ''",
        },
        include_str!("../../src/db/after-restore.sql"),
        "RESET moose.went_back",
    ] {
        sqlx::raw_sql(sql).execute(&mut *db).await.unwrap();
    }
    drop(db);
    server.restart_with(|_| {}).await
}

/// Has the wait after a restore be over: it was `days` ago, or, with none, an
/// app that knew no more than the backup came eleven minutes ago.
pub async fn waited_out(server: TestServer, days: i64) -> TestServer {
    let now = now() as i64;
    let at = now - (days * 24 * 60 * 60).max(700);
    sqlx::query(
        "UPDATE server_settings SET value = convert_to(jsonb_set(
             convert_from(value, 'UTF8')::jsonb, '{at}', to_jsonb($1::bigint))::text, 'UTF8')
         WHERE name = 'restored'",
    )
    .bind(at)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE governance_log SET appended_at = to_timestamp($1::bigint - 60)")
        .bind(at)
        .execute(&server.pool)
        .await
        .unwrap();
    if days == 0 {
        let heard = serde_json::json!({
            "restored": at, "first": now - 660, "most": 0, "behind": [], "over": false,
        });
        sqlx::query("INSERT INTO server_settings (name, value) VALUES ('collecting/0', $1)")
            .bind(heard.to_string().into_bytes())
            .execute(&server.pool)
            .await
            .unwrap();
    }
    server.restart_with(|_| {}).await
}
