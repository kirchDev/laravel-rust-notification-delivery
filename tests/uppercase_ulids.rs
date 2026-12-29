//! Rows from before Laravel for Rust 0.4, which stored ULIDs in uppercase, keep applying: above
//! all an opt-out, whose loss would notify somebody against their choice.
mod common;

use common::*;
use laravel::db::{self, Values, col, values};
use laravel::mail::Address;
use laravel::str::Ulid;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_notification_delivery::{
    ChannelPreference, CoreChannel, DeviceSessionSuppression, Key, KeyType, Notifiable,
    SuppressionPolicy, count_unread_notifications, list_notifications,
    mark_all_notifications_as_read, mark_notification_as_read, resolver,
};

const RECIPIENT: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
const SOMEBODY_ELSE: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAW";

struct Reader(Key);

impl Notifiable for Reader {
    fn notifiable_type(&self) -> String {
        "reader".to_owned()
    }

    fn notifiable_key(&self) -> Option<Key> {
        Some(self.0.clone())
    }

    fn mail_address(&self) -> Option<Address> {
        Some(Address::new("reader@example.com"))
    }
}

/// The recipient as a model with a `Ulid` key hands it over: in lowercase.
fn reader() -> Reader {
    let ulid: Ulid = RECIPIENT.parse().expect("a ULID");
    Reader(ulid.into())
}

fn ulids() -> Application {
    configure_with(|config| {
        config.keys.primary = KeyType::Ulid;
        config.keys.notifiable_morph = KeyType::Ulid;
        config.prune.retention_days = Some(30);
    })
    .create()
}

/// Store what `recipient` said about mail, as the version that spelled the key so did.
async fn answered(
    recipient: &str,
    key: &str,
    enabled: bool,
    minutes_ago: i64,
) -> laravel::Result<()> {
    let at = laravel::now().checked_sub(minutes_ago.minutes())?;
    db::table("notification_preferences")
        .insert(values! {
            id: laravel::str::ulid().to_string().to_uppercase(),
            notifiable_type: "reader",
            notifiable_id: recipient.to_owned(),
            r#type: key.to_owned(),
            channel: "mail",
            enabled: enabled,
            created_at: at.clone(),
            updated_at: at,
        })
        .await?;
    Ok(())
}

async fn stored(recipient: &str, days_ago: i64) -> laravel::Result<String> {
    let id = laravel::str::ulid().to_string().to_uppercase();
    let at = laravel::now().checked_sub(days_ago.days())?;
    db::table("delivered_notifications")
        .insert(values! {
            id: id.clone(),
            notifiable_type: "reader",
            notifiable_id: recipient.to_owned(),
            r#type: "test.member.invited",
            payload: db::Value::json(serde_json::json!({"title": "old"})),
            created_at: at.clone(),
            updated_at: at,
        })
        .await?;
    Ok(id)
}

async fn mails(reader: &Reader) -> laravel::Result<bool> {
    let decision =
        resolver::decide_channel(reader, &TestNotificationType::Invited, &CoreChannel::Mail)
            .await?;
    Ok(decision.is_send())
}

async fn preference_keys() -> laravel::Result<Vec<String>> {
    db::table("notification_preferences")
        .pluck::<String>("notifiable_id")
        .await
}

#[laravel::test(app = ulids)]
async fn an_opt_out_stored_in_uppercase_still_applies(_app: Application) -> laravel::Result<()> {
    assert!(mails(&reader()).await?, "mail is on by default");
    answered(RECIPIENT, "test.member.invited", false, 60).await?;

    assert!(!mails(&reader()).await?);
    // A key the application kept as text names the same recipient.
    assert!(!mails(&Reader(RECIPIENT.into())).await?);
    Ok(())
}

#[laravel::test(app = ulids)]
async fn a_group_opt_out_stored_in_uppercase_still_applies(
    _app: Application,
) -> laravel::Result<()> {
    answered(RECIPIENT, "group:organisation", false, 60).await?;
    assert!(!mails(&reader()).await?);
    Ok(())
}

#[laravel::test(app = ulids)]
async fn somebody_elses_opt_out_does_not_apply(_app: Application) -> laravel::Result<()> {
    answered(SOMEBODY_ELSE, "test.member.invited", false, 60).await?;
    assert!(mails(&reader()).await?);
    Ok(())
}

#[laravel::test(app = ulids)]
async fn a_new_answer_replaces_the_uppercase_one(_app: Application) -> laravel::Result<()> {
    answered(RECIPIENT, "test.member.invited", false, 60).await?;
    answered(RECIPIENT, "test.digest", false, 60).await?;
    answered(SOMEBODY_ELSE, "test.member.invited", false, 60).await?;

    for (preference, sends) in [
        (ChannelPreference::WhenAway, true),
        (ChannelPreference::Off, false),
        (ChannelPreference::Always, true),
    ] {
        store_preference(
            &reader(),
            of_type(&TestNotificationType::Invited),
            &CoreChannel::Mail,
            Some(preference),
        )
        .await?;
        assert_eq!(mails(&reader()).await?, sends);
        // The same answer updated, the other type's and the other recipient's left alone.
        assert_eq!(count("notification_preferences").await?, 3);
    }
    assert!(preference_keys().await?.contains(&SOMEBODY_ELSE.to_owned()));
    Ok(())
}

#[laravel::test(app = ulids)]
async fn clearing_an_answer_removes_the_uppercase_one(_app: Application) -> laravel::Result<()> {
    answered(RECIPIENT, "test.member.invited", false, 60).await?;
    store_preference(
        &reader(),
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        None,
    )
    .await?;
    assert_eq!(count("notification_preferences").await?, 0);
    assert!(mails(&reader()).await?);
    Ok(())
}

/// Both spellings side by side: what a database shared with Laravel may hold. A database that
/// ignores case never does, because the unique index refuses the second row.
#[laravel::test(app = ulids)]
async fn the_newer_answer_wins_between_both_spellings(_app: Application) -> laravel::Result<()> {
    let lowercase = RECIPIENT.to_lowercase();
    answered(RECIPIENT, "test.member.invited", false, 10).await?;
    if answered(&lowercase, "test.member.invited", true, 60)
        .await
        .is_err()
    {
        return Ok(());
    }
    assert!(!mails(&reader()).await?, "the uppercase opt-out is newer");

    db::table("notification_preferences")
        .filter(col("notifiable_id").eq(lowercase))
        .update(Values::new().set("updated_at", laravel::now()))
        .await?;
    assert!(mails(&reader()).await?, "the lowercase answer is newer");
    Ok(())
}

#[laravel::test(app = ulids)]
async fn the_inbox_keeps_its_uppercase_rows(_app: Application) -> laravel::Result<()> {
    let id = stored(RECIPIENT, 1).await?;
    stored(RECIPIENT, 2).await?;
    stored(SOMEBODY_ELSE, 1).await?;
    let reader = reader();

    assert_eq!(count_unread_notifications(&reader).await?, 2);
    let rows = list_notifications(&reader, 20, false).await?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].public_id(), id);

    assert!(mark_notification_as_read(&reader, &id).await?);
    assert_eq!(count_unread_notifications(&reader).await?, 1);
    assert_eq!(mark_all_notifications_as_read(&reader).await?, 1);
    Ok(())
}

#[laravel::test(app = ulids)]
async fn prunes_more_uppercase_rows_than_one_chunk_holds(app: Application) -> laravel::Result<()> {
    for _ in 0..1001 {
        stored(RECIPIENT, 60).await?;
    }
    let recent = stored(RECIPIENT, 1).await?;

    // Before the fix the first full chunk deleted nothing and was read again forever.
    tokio::time::timeout(
        std::time::Duration::from_secs(60),
        app.command("notification-delivery:prune"),
    )
    .await
    .expect("the prune ends")
    .assert_successful()
    .assert_error_output_contains("Pruned 1001 stored notifications.");
    let left = db::table("delivered_notifications")
        .pluck::<String>("id")
        .await?;
    assert_eq!(left, [recent]);
    Ok(())
}

#[laravel::test(app = ulids)]
async fn a_device_stored_in_uppercase_still_counts_as_present(
    _app: Application,
) -> laravel::Result<()> {
    statement(
        "CREATE TABLE user_devices (user_id CHAR(26) NOT NULL, last_seen_at TIMESTAMP NULL, \
         revoked_at TIMESTAMP NULL)",
    )
    .await?;
    db::table("user_devices")
        .insert(values! { user_id: RECIPIENT, last_seen_at: laravel::now() })
        .await?;

    let held = DeviceSessionSuppression
        .decide(
            &reader(),
            &TestNotificationType::Invited,
            &CoreChannel::Mail,
        )
        .await?;
    assert!(held.is_defer());
    let somebody_else = Reader(SOMEBODY_ELSE.into());
    let sent = DeviceSessionSuppression
        .decide(
            &somebody_else,
            &TestNotificationType::Invited,
            &CoreChannel::Mail,
        )
        .await?;
    assert!(sent.is_send());
    Ok(())
}

/// The SQL in the upgrade guide, for an application that shares the tables with Laravel.
#[laravel::test(app = ulids)]
async fn the_upgrade_guides_statements_keep_the_newer_answer(
    _app: Application,
) -> laravel::Result<()> {
    let lowercase = RECIPIENT.to_lowercase();
    answered(RECIPIENT, "test.member.invited", false, 10).await?;
    if answered(&lowercase, "test.member.invited", true, 60)
        .await
        .is_err()
    {
        // This database ignores case, and the guide has nothing for it to run.
        return Ok(());
    }
    answered(RECIPIENT, "test.digest", false, 60).await?;
    answered(&lowercase, "test.digest", true, 10).await?;
    answered(SOMEBODY_ELSE, "test.digest", false, 60).await?;
    stored(RECIPIENT, 1).await?;

    let guide = include_str!("../docs/1.guides/6.upgrade-to-laravel-rust-0-7.md");
    let (_, sql) = guide.split_once("```sql\n").expect("the guide has SQL");
    let (sql, _) = sql.split_once("```").expect("the block ends");
    for sql in sql.split(';').filter(|sql| !sql.trim().is_empty()) {
        statement(sql).await?;
    }

    let mut recipients = preference_keys().await?;
    recipients.sort();
    let other = SOMEBODY_ELSE.to_lowercase();
    assert_eq!(recipients, [lowercase.clone(), lowercase, other]);
    let enabled = db::table("notification_preferences")
        .filter(col("enabled").eq(true))
        .pluck::<String>("type")
        .await?;
    assert_eq!(enabled, ["test.digest"]);
    let id = db::table("delivered_notifications")
        .value::<String>("id")
        .await?
        .expect("a stored row");
    assert_eq!(id, id.to_lowercase());
    Ok(())
}
