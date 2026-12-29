mod common;

use common::*;
use laravel::db::{self, DatabaseManager, col};
use laravel::testing::prelude::*;
use laravel_notification_delivery::{
    ChannelPreference, CoreChannel, Key, KeyType, NotificationDeliveryError,
    NotificationDeliveryServiceProvider, StoredNotification, resolver, to,
};

/// The columns of `table`, as SQLite reports them.
async fn columns(table: &str) -> laravel::Result<Vec<(String, String, bool)>> {
    let rows = laravel::resolve::<DatabaseManager>()
        .await?
        .default_connection()?
        .query(laravel::db::AssertSqlSafe(format!(
            "SELECT name, type, \"notnull\" FROM pragma_table_info('{table}') ORDER BY cid"
        )))
        .select()
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get::<String>("name")?,
                row.try_get::<String>("type")?.to_lowercase(),
                row.try_get::<i64>("notnull")? == 0,
            ))
        })
        .collect()
}

fn names(columns: &[(String, String, bool)]) -> Vec<&str> {
    columns.iter().map(|(name, ..)| name.as_str()).collect()
}

#[laravel::test(app = common::create)]
async fn creates_the_same_tables_columns_and_indexes_as_the_php_package(
    _app: Application,
) -> laravel::Result<()> {
    let schema = schema().await?;
    for expected in [
        "delivered_notifications",
        "delivered_notifications_inbox_index",
        "delivered_notifications_recent_index",
        "delivered_notifications_type_index",
        "notification_preferences",
        "notification_preferences_notifiable_index",
        "notification_preferences_unique",
    ] {
        assert!(
            schema.iter().any(|name| name == expected),
            "missing {expected}: {schema:?}"
        );
    }

    assert_eq!(
        names(&columns("delivered_notifications").await?),
        [
            "id",
            "notifiable_type",
            "notifiable_id",
            "type",
            "payload",
            "read_at",
            "created_at",
            "updated_at"
        ]
    );
    let preferences = columns("notification_preferences").await?;
    assert_eq!(
        names(&preferences),
        [
            "id",
            "notifiable_type",
            "notifiable_id",
            "type",
            "channel",
            "enabled",
            "created_at",
            "updated_at",
            "bypass_suppression"
        ]
    );
    let bypass = preferences
        .iter()
        .find(|(name, ..)| name == "bypass_suppression")
        .unwrap();
    assert!(bypass.2, "bypass_suppression is nullable");
    let enabled = preferences
        .iter()
        .find(|(name, ..)| name == "enabled")
        .unwrap();
    assert!(!enabled.2, "enabled is not");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn records_its_migrations_under_the_php_packages_names(
    _app: Application,
) -> laravel::Result<()> {
    // A database shared with the PHP package counts these as run, so neither side creates the
    // tables a second time.
    let migrations = db::table("migrations")
        .order_by(col("migration").asc())
        .pluck::<String>("migration")
        .await?;
    assert_eq!(
        migrations,
        [
            "0001_01_01_000001_create_delivered_notifications_table",
            "0001_01_01_000002_create_notification_preferences_table",
            "0001_01_01_000003_add_bypass_suppression_to_notification_preferences_table",
        ]
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn keeps_one_preference_row_per_recipient_type_and_channel(
    _app: Application,
) -> laravel::Result<()> {
    let insert = || {
        db::table("notification_preferences").insert(laravel::db::values! {
            notifiable_type: "user",
            notifiable_id: 1,
            type: "test.member.invited",
            channel: "mail",
            enabled: false,
        })
    };
    insert().await?;
    let error = insert()
        .await
        .expect_err("the unique index refuses a second row");
    assert!(laravel::db::is_unique_violation(&error));
    Ok(())
}

fn renamed_morph_key() -> Application {
    configure_with(|config| config.columns.notifiable_morph_key = "recipient_id".to_owned())
        .create()
}

#[laravel::test(app = renamed_morph_key)]
async fn stores_a_notification_under_a_renamed_morph_key_column(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    to(&user).send(notification_of(Kind::Invited)).await?;

    let stored = db::table("delivered_notifications")
        .value::<i64>("recipient_id")
        .await?;
    assert_eq!(stored, Some(user.id));
    let rows = db::table("delivered_notifications")
        .get::<StoredNotification>()
        .await?;
    assert_eq!(rows[0].notifiable_key, Key::Int(user.id));
    Ok(())
}

#[laravel::test(app = renamed_morph_key)]
async fn stores_a_preference_under_a_renamed_morph_key_column(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;

    let stored = db::table("notification_preferences")
        .value::<i64>("recipient_id")
        .await?;
    assert_eq!(stored, Some(user.id));
    let decision = resolver::decide(&user, &TestNotificationType::Invited).await?;
    assert!(!decision.delivers(&CoreChannel::Mail));
    Ok(())
}

fn renamed_tables() -> Application {
    configure_with(|config| {
        config.tables.notifications = "inbox_items".to_owned();
        config.tables.preferences = "inbox_settings".to_owned();
    })
    .create()
}

#[laravel::test(app = renamed_tables)]
async fn reads_and_writes_the_tables_the_config_names(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    to(&user).send(notification_of(Kind::Invited)).await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;

    assert_eq!(count("inbox_items").await?, 1);
    assert_eq!(count("inbox_settings").await?, 1);
    let schema = schema().await?;
    assert!(schema.contains(&"inbox_items_type_index".to_owned()));
    assert!(!schema.contains(&"delivered_notifications".to_owned()));
    Ok(())
}

fn keyed_by(kind: KeyType) -> Application {
    configure_with(move |config| config.keys.primary = kind).create()
}

fn uuid_keys() -> Application {
    keyed_by(KeyType::Uuid)
}

fn ulid_keys() -> Application {
    keyed_by(KeyType::Ulid)
}

async fn round_trips_a_text_key(length: usize) -> laravel::Result<()> {
    let user = make_user().await?;
    to(&user).send(notification_of(Kind::Invited)).await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;

    let rows = laravel_notification_delivery::list_notifications(&user, 20, false).await?;
    let public_id = rows[0].public_id();
    assert_eq!(public_id.len(), length);
    assert!(matches!(rows[0].id, Key::Text(_)));
    assert!(laravel_notification_delivery::mark_notification_as_read(&user, &public_id).await?);
    assert_eq!(
        laravel_notification_delivery::count_unread_notifications(&user).await?,
        0
    );
    // A second write to the same preference updates the row its generated key created.
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::WhenAway),
    )
    .await?;
    assert_eq!(count("notification_preferences").await?, 1);
    Ok(())
}

#[laravel::test(app = uuid_keys)]
async fn keys_stored_rows_by_uuid(_app: Application) -> laravel::Result<()> {
    round_trips_a_text_key(36).await
}

#[laravel::test(app = ulid_keys)]
async fn keys_stored_rows_by_ulid(_app: Application) -> laravel::Result<()> {
    round_trips_a_text_key(26).await?;
    // Lowercase, as Laravel writes them: a database that compares by case has to find a row
    // whichever side stored it.
    let id = db::table("delivered_notifications")
        .value::<String>("id")
        .await?
        .expect("a stored row");
    assert_eq!(id, id.to_lowercase());
    Ok(())
}

async fn boot_error(
    change: impl FnOnce(&mut laravel_notification_delivery::NotificationDeliveryConfig) + 'static,
) -> String {
    let app = changing(unmigrated(), change).create();
    let error = app.boot().await.expect_err("boot refuses the config");
    assert!(error.downcast_ref::<NotificationDeliveryError>().is_some());
    error.to_string()
}

#[tokio::test]
async fn refuses_a_table_name_that_would_break_the_queries() {
    let message =
        boot_error(|config| config.tables.notifications = "drop table; --".to_owned()).await;
    assert!(
        message.contains("NotificationDeliveryConfig::tables.notifications is invalid"),
        "{message}"
    );
}

#[tokio::test]
async fn refuses_an_empty_morph_key_column() {
    let message = boot_error(|config| config.columns.notifiable_morph_key = String::new()).await;
    assert!(
        message.contains("columns.notifiable_morph_key"),
        "{message}"
    );
}

#[tokio::test]
async fn refuses_two_tables_under_one_name() {
    let message =
        boot_error(|config| config.tables.preferences = "delivered_notifications".to_owned()).await;
    assert!(
        message.contains("every table needs a name of its own"),
        "{message}"
    );
}

#[tokio::test]
async fn refuses_two_types_under_one_key() {
    let message = boot_error(|config| config.types.push(&TestNotificationType::Invited)).await;
    assert!(message.contains("`test.member.invited`"), "{message}");
}

#[tokio::test]
async fn boots_with_the_default_config() {
    let app = unmigrated().create();
    app.boot().await.expect("the defaults are valid");
    let _ = NotificationDeliveryServiceProvider;
}

fn uuid_recipients() -> Application {
    configure_with(|config| {
        config.keys.primary = KeyType::Uuid;
        config.keys.notifiable_morph = KeyType::Uuid;
        config.suppression.policy = Some(std::sync::Arc::new(DeferMail));
    })
    .create()
}

#[laravel::test(app = uuid_recipients)]
async fn delivers_to_a_recipient_keyed_by_uuid_after_a_hold(
    _app: Application,
) -> laravel::Result<()> {
    let member = make_member().await?;
    let notifications = laravel::notification::fake();

    // The test queue runs the held-back job at once; it loads the member again by its UUID.
    to(&member).send(notification_of(Kind::Invited)).await?;

    let rows = laravel_notification_delivery::list_notifications(&member, 20, false).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].notifiable_type, "member");
    assert_eq!(rows[0].notifiable_key, Key::Text(member.id.to_string()));
    notifications.assert_sent_to_where::<TestNotification>(&member, |sent| sent.mail().is_some());
    Ok(())
}
