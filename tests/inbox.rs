mod common;

use common::*;
use laravel::broadcast;
use laravel::db::{self, col};
use laravel::event;
use laravel::notification;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_notification_delivery::{
    ChannelPreference, CoreChannel, HasNotificationDelivery, Key, NotificationBroadcasted,
    NotificationRead, PayloadData, StoredNotification, count_unread_notifications,
    list_notifications, mark_all_notifications_as_read, mark_notification_as_read, to,
};
use serde_json::json;

async fn sole() -> laravel::Result<StoredNotification> {
    let rows = db::table("delivered_notifications")
        .get::<StoredNotification>()
        .await?;
    assert_eq!(rows.len(), 1, "exactly one stored notification");
    Ok(rows.into_iter().next().expect("one row"))
}

async fn send(user: &User, kind: Kind) -> laravel::Result<()> {
    to(user).send(notification_of(kind)).await
}

async fn read_at(id: &Key) -> laravel::Result<Option<Timestamp>> {
    Ok(db::table("delivered_notifications")
        .filter(col("id").eq(id.clone()))
        .value::<Option<Timestamp>>("read_at")
        .await?
        .flatten())
}

#[laravel::test(app = common::create)]
async fn stores_the_notification_and_broadcasts_it(_app: Application) -> laravel::Result<()> {
    let events = event::fake();
    let notifications = notification::fake();
    let user = make_user().await?;

    to(&user)
        .send(notification_with(
            Kind::Invited,
            json!({ "organisation": "Acme" }),
        ))
        .await?;

    let row = sole().await?;
    assert_eq!(row.notification_type, "test.member.invited");
    assert_eq!(row.payload["name"], "notification.test.member.invited");
    assert_eq!(row.payload["payload"], json!({ "organisation": "Acme" }));
    assert_eq!(row.payload["actions"][0]["name"], "open");
    assert!(row.read_at.is_none());
    assert_eq!(row.notifiable_type, "user");
    assert_eq!(row.notifiable_key, Key::Int(user.id));
    assert!(row.created_at.is_some());

    let public_id = row.public_id();
    events.assert_dispatched_where::<NotificationBroadcasted>(|event| {
        event.notification.public_id.as_deref() == Some(public_id.as_str())
            && event.notification.announce
            && event.channels == [format!("user.{}", user.id)]
    });
    // Inbox and live are the package's own; Laravel for Rust sends the rest.
    notifications.assert_sent_to_where::<TestNotification>(&user, |sent| sent.mail().is_some());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn does_not_announce_when_the_recipient_switched_live_off(
    _app: Application,
) -> laravel::Result<()> {
    let events = event::fake();
    let user = make_user().await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Live,
        Some(ChannelPreference::Off),
    )
    .await?;

    send(&user, Kind::Invited).await?;

    // The row and the broadcast still happen: only the interruption is switched off, or the bell
    // would show stale numbers until the next reload.
    assert_eq!(count("delivered_notifications").await?, 1);
    events.assert_dispatched_where::<NotificationBroadcasted>(|event| !event.notification.announce);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn stores_without_broadcasting_for_a_type_that_opts_out_of_the_fan_out(
    _app: Application,
) -> laravel::Result<()> {
    let events = event::fake();
    send(&make_user().await?, Kind::Digest).await?;

    assert_eq!(count("delivered_notifications").await?, 1);
    events.assert_not_dispatched::<NotificationBroadcasted>();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn broadcasts_on_the_recipients_private_channel(_app: Application) -> laravel::Result<()> {
    let broadcasts = broadcast::fake();
    let user = make_user().await?;

    send(&user, Kind::Invited).await?;

    let records = broadcasts.broadcast_named("NotificationBroadcasted");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].channels, [format!("private-user.{}", user.id)]);
    let payload = records[0].payload.as_object().expect("an object");
    let mut keys: Vec<_> = payload.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["actions", "announce", "name", "payload", "publicId"]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn broadcasts_on_a_channel_the_recipient_names_itself(
    _app: Application,
) -> laravel::Result<()> {
    let user = BroadcastRoutingUser(make_user().await?);
    let event = NotificationBroadcasted::new(&user, PayloadData::new("n"));
    assert_eq!(
        event.channels,
        [format!("inbox.{}", user.0.id), "support".to_owned()]
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn stores_nothing_for_a_recipient_that_has_no_key(_app: Application) -> laravel::Result<()> {
    let events = event::fake();
    let notifications = notification::fake();
    to(&Unsaved).send(notification_of(Kind::Invited)).await?;
    // An on-demand route or an unsaved model is deliverable by mail, not storable.
    assert_eq!(count("delivered_notifications").await?, 0);
    events.assert_not_dispatched::<NotificationBroadcasted>();
    notifications.assert_sent_to_where::<TestNotification>(&Unsaved, |sent| sent.mail().is_some());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn sends_one_row_per_recipient(_app: Application) -> laravel::Result<()> {
    let users = vec![
        make_user_named("one@example.com", "One").await?,
        make_user_named("two@example.com", "Two").await?,
    ];
    let notifications = notification::fake();
    store_preference(
        &users[1],
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;

    to(users.as_slice())
        .send(notification_of(Kind::Invited))
        .await?;

    assert_eq!(count("delivered_notifications").await?, 2);
    notifications.assert_sent_to::<TestNotification>(&users[0]);
    notifications.assert_not_sent_to::<TestNotification>(&users[1]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn queues_the_laravel_channels_after_storing_the_row(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();

    to(&user).queue(notification_of(Kind::Invited)).await?;

    assert_eq!(count("delivered_notifications").await?, 1);
    notifications.assert_sent_to_where::<TestNotification>(&user, |sent| sent.queued());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn takes_the_queue_options_and_still_stores_the_row_at_once(
    _app: Application,
) -> laravel::Result<()> {
    use laravel::time::ToSpan;
    let user = make_user().await?;
    let notifications = notification::fake();

    to(&user)
        .queue(notification_of(Kind::Invited))
        .on_connection("sync")
        .on_queue("notifications")
        .delay(30.seconds())
        .await?;

    assert_eq!(count("delivered_notifications").await?, 1);
    notifications.assert_sent_to_where::<TestNotification>(&user, |sent| sent.queued());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn sends_nothing_through_laravel_rust_outside_the_package(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();
    // Without a verdict to read, `delivers` answers false: a send that bypassed the package would
    // otherwise bypass the recipient's preferences too.
    notification::to(&user)
        .send(notification_of(Kind::Invited))
        .await?;
    notifications.assert_nothing_sent();
    Ok(())
}

// Read state.

async fn two_users() -> laravel::Result<(User, User)> {
    Ok((
        make_user().await?,
        make_user_named("other@example.com", "Other").await?,
    ))
}

#[laravel::test(app = common::create)]
async fn lists_a_recipients_own_notifications_newest_first(
    _app: Application,
) -> laravel::Result<()> {
    let (user, other) = two_users().await?;
    send(&user, Kind::Removed).await?;
    send(&user, Kind::Invited).await?;
    send(&other, Kind::Invited).await?;

    let listed = list_notifications(&user, 20, false).await?;
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].notification_type, "test.member.invited");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn lists_only_the_unread_ones_when_asked(_app: Application) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    send(&user, Kind::Removed).await?;
    send(&user, Kind::Invited).await?;
    let first = list_notifications(&user, 20, false).await?.remove(1);
    mark_notification_as_read(&user, &first.public_id()).await?;

    assert_eq!(list_notifications(&user, 20, true).await?.len(), 1);
    assert_eq!(user.unread_notifications(20).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn honours_the_limit(_app: Application) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    for _ in 0..3 {
        send(&user, Kind::Removed).await?;
    }
    assert_eq!(list_notifications(&user, 2, false).await?.len(), 2);
    assert_eq!(list_notifications(&user, 0, false).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn counts_the_unread_ones(_app: Application) -> laravel::Result<()> {
    let (user, other) = two_users().await?;
    send(&user, Kind::Removed).await?;
    send(&user, Kind::Invited).await?;
    send(&other, Kind::Invited).await?;

    assert_eq!(count_unread_notifications(&user).await?, 2);
    assert_eq!(user.unread_notification_count().await?, 2);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn marks_one_notification_read(_app: Application) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    send(&user, Kind::Removed).await?;
    let row = sole().await?;

    assert!(mark_notification_as_read(&user, &row.public_id()).await?);
    assert!(sole().await?.is_read());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn does_not_move_the_timestamp_on_a_second_read(app: Application) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    send(&user, Kind::Removed).await?;
    let row = sole().await?;
    app.freeze_second();
    assert!(mark_notification_as_read(&user, &row.public_id()).await?);
    let first = read_at(&row.id).await?;

    app.travel(laravel::time::ToSpan::minutes(5));
    assert!(!mark_notification_as_read(&user, &row.public_id()).await?);
    assert_eq!(read_at(&row.id).await?, first);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn cannot_reach_another_recipients_row(_app: Application) -> laravel::Result<()> {
    let (user, other) = two_users().await?;
    send(&other, Kind::Removed).await?;
    let row = sole().await?;

    assert!(!mark_notification_as_read(&user, &row.public_id()).await?);
    assert!(!sole().await?.is_read());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn marks_everything_read_at_once(_app: Application) -> laravel::Result<()> {
    let (user, other) = two_users().await?;
    send(&user, Kind::Removed).await?;
    send(&user, Kind::Invited).await?;
    send(&other, Kind::Invited).await?;

    assert_eq!(mark_all_notifications_as_read(&user).await?, 2);
    assert_eq!(count_unread_notifications(&user).await?, 0);
    assert_eq!(count_unread_notifications(&other).await?, 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn answers_for_a_recipient_without_a_key_without_touching_the_database(
    _app: Application,
) -> laravel::Result<()> {
    db::table("delivered_notifications").delete().await?;
    assert!(list_notifications(&Unsaved, 20, false).await?.is_empty());
    assert_eq!(count_unread_notifications(&Unsaved).await?, 0);
    assert_eq!(mark_all_notifications_as_read(&Unsaved).await?, 0);
    assert!(!mark_notification_as_read(&Unsaved, "1").await?);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn announces_a_single_read_with_the_rows_public_id_and_the_new_unread_count(
    _app: Application,
) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    send(&user, Kind::Removed).await?;
    send(&user, Kind::Invited).await?;
    let events = event::fake();
    let row = list_notifications(&user, 20, false).await?.remove(0);

    mark_notification_as_read(&user, &row.public_id()).await?;

    events.assert_dispatched_times::<NotificationRead>(1);
    events.assert_dispatched_where::<NotificationRead>(|event| {
        event.notifiable_key == Some(Key::Int(user.id))
            && event.public_id.as_deref() == Some(row.public_id().as_str())
            && event.unread_count == 1
    });
    Ok(())
}

#[laravel::test(app = common::create)]
async fn announces_mark_all_with_no_public_id_and_an_unread_count_of_zero(
    _app: Application,
) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    send(&user, Kind::Removed).await?;
    send(&user, Kind::Invited).await?;
    let events = event::fake();

    mark_all_notifications_as_read(&user).await?;

    events.assert_dispatched_times::<NotificationRead>(1);
    events.assert_dispatched_where::<NotificationRead>(|event| {
        event.notifiable_key == Some(Key::Int(user.id))
            && event.public_id.is_none()
            && event.unread_count == 0
    });
    Ok(())
}

#[laravel::test(app = common::create)]
async fn announces_nothing_when_no_row_moved(_app: Application) -> laravel::Result<()> {
    let (user, other) = two_users().await?;
    send(&user, Kind::Removed).await?;
    send(&other, Kind::Removed).await?;
    let own = list_notifications(&user, 1, false).await?.remove(0);
    let foreign = list_notifications(&other, 1, false).await?.remove(0);
    mark_notification_as_read(&user, &own.public_id()).await?;
    let events = event::fake();

    mark_notification_as_read(&user, &own.public_id()).await?; // already read
    mark_notification_as_read(&user, &foreign.public_id()).await?; // not theirs
    mark_notification_as_read(&user, "999999").await?; // unknown
    mark_notification_as_read(&user, "not-a-key").await?; // can't name a row
    mark_all_notifications_as_read(&user).await?; // nothing unread
    mark_all_notifications_as_read(&Unsaved).await?;

    events.assert_not_dispatched::<NotificationRead>();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn announces_a_read_even_for_a_type_that_does_not_broadcast_its_delivery(
    _app: Application,
) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    stored_notification(&user, "test.bulk", false).await?;
    let events = event::fake();

    mark_all_notifications_as_read(&user).await?;

    events.assert_dispatched::<NotificationRead>();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn broadcasts_a_read_on_the_recipients_private_channel_under_its_own_name(
    _app: Application,
) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    let broadcasts = broadcast::fake();

    NotificationRead::new(&user, Some("42".to_owned()), 3)
        .dispatch()
        .await?;

    let records = broadcasts.broadcast_named("NotificationRead");
    assert_eq!(records[0].channels, [format!("private-user.{}", user.id)]);
    assert_eq!(
        records[0].payload,
        json!({ "publicId": "42", "unreadCount": 3 })
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn reads_the_stored_payload_back_as_the_object_that_wrote_it(
    _app: Application,
) -> laravel::Result<()> {
    let (user, _) = two_users().await?;
    to(&user)
        .send(notification_with(
            Kind::Invited,
            json!({ "organisation": "Acme" }),
        ))
        .await?;

    let payload = sole().await?.payload_data();
    assert_eq!(payload.name, "notification.test.member.invited");
    assert_eq!(json!(payload.payload), json!({ "organisation": "Acme" }));
    assert_eq!(payload.actions[0].label, "action.open");
    assert_eq!(payload.public_id, None);
    assert!(!payload.announce);
    assert_eq!(user.delivered_notifications(20).await?.len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn sends_and_queues_in_the_language_the_sender_chose(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();
    let in_language = |language: &'static str| {
        move |sent: &notification::SentNotification<TestNotification>| {
            sent.mail().and_then(|mail| mail.text()) == Some(language)
        }
    };

    to(&user).send(notification_of(Kind::Invited)).await?;
    notifications.assert_sent_to_where(&user, in_language("en"));
    to(&user)
        .locale("de")
        .send(notification_of(Kind::Invited))
        .await?;
    notifications.assert_sent_to_where(&user, in_language("de"));
    to(&user)
        .locale("fr")
        .queue(notification_of(Kind::Invited))
        .await?;
    notifications.assert_sent_to_where(&user, in_language("fr"));
    Ok(())
}
