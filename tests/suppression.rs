mod common;

use std::sync::{Arc, LazyLock};

use common::*;
use laravel::db;
use laravel::notification;
use laravel::queue;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_notification_delivery::{
    ChannelPreference, CoreChannel, DeliverDeferredNotification, NeverSuppress,
    NotificationDeliveryError, SuppressionDecision, SuppressionPolicy, resolver, to,
};
use serde_json::json;

async fn immediate(user: &User, kind: Kind) -> laravel::Result<Vec<&'static str>> {
    Ok(resolver::decide(user, kind.notification_type())
        .await?
        .values())
}

#[laravel::test(app = common::dropping)]
async fn drops_a_channel_the_policy_refuses(_app: Application) -> laravel::Result<()> {
    assert_eq!(
        immediate(&make_user().await?, Kind::Invited).await?,
        ["inbox", "live"]
    );
    Ok(())
}

#[laravel::test(app = common::dropping)]
async fn never_asks_the_policy_about_a_channel_that_does_not_interrupt_out_of_band(
    _app: Application,
) -> laravel::Result<()> {
    // `live` is not quietable, so gate 4 is skipped for it: a policy that drops everything still
    // leaves the toast alone.
    assert!(
        immediate(&make_user().await?, Kind::Invited)
            .await?
            .contains(&"live")
    );
    Ok(())
}

#[laravel::test(app = common::deferring)]
async fn takes_a_deferred_channel_out_of_the_send_and_schedules_a_job_instead(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let queue = queue::fake();
    let notifications = notification::fake();

    assert_eq!(immediate(&user, Kind::Invited).await?, ["inbox", "live"]);
    to(&user).send(notification_of(Kind::Invited)).await?;

    queue.assert_pushed_where::<DeliverDeferredNotification>(|job| {
        job.channel == "mail" && job.delay() == 120.seconds()
    });
    // Nothing is left for Laravel for Rust to send now: inbox and live are the package's own.
    notifications.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn delivers_the_held_back_channel_when_the_notification_is_still_unread(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();

    app.job(held(&user, Kind::Invited, &CoreChannel::Mail))
        .await
        .assert_succeeded();

    notifications.assert_sent_to_where::<TestNotification>(&user, |sent| sent.mail().is_some());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn discards_the_held_back_channel_once_the_notification_has_been_read(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();
    // Whoever saw the toast has read it by now; whoever was away has not. That is the whole of the
    // escalation logic: "was online" is already inside "if unread".
    stored_notification(&user, "test.member.invited", true).await?;

    app.job(held(&user, Kind::Invited, &CoreChannel::Mail))
        .await
        .assert_succeeded();

    notifications.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn delivers_when_an_unread_notification_of_the_same_type_is_the_newest_one(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();
    stored_notification(&user, "test.member.invited", true).await?;
    stored_notification(&user, "test.member.invited", false).await?;

    app.job(held(&user, Kind::Invited, &CoreChannel::Mail))
        .await
        .assert_succeeded();

    notifications.assert_sent_to::<TestNotification>(&user);
    Ok(())
}

#[laravel::test(app = common::deferring)]
async fn delivers_an_unread_held_back_channel_even_while_the_policy_would_defer_it_again(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();
    // The hold already was gate 4's verdict. A recipient who stays present past the delay would
    // otherwise be deferred a second time, and a second deferral has nowhere to go but a discard.
    app.job(held(&user, Kind::Invited, &CoreChannel::Mail))
        .await
        .assert_succeeded();

    notifications.assert_sent_to::<TestNotification>(&user);
    Ok(())
}

#[laravel::test(app = common::dropping)]
async fn never_lets_the_policy_drop_a_held_back_channel_on_the_second_pass(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();
    app.job(held(&user, Kind::Invited, &CoreChannel::Mail))
        .await
        .assert_succeeded();

    notifications.assert_sent_to::<TestNotification>(&user);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn discards_a_held_back_channel_the_recipient_switched_off_in_the_meantime(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;

    app.job(held(&user, Kind::Invited, &CoreChannel::Mail))
        .await
        .assert_succeeded();

    notifications.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn discards_a_held_back_channel_whose_recipient_was_deleted(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let job = held(&user, Kind::Invited, &CoreChannel::Mail);
    let notifications = notification::fake();
    db::table("users").delete().await?;

    app.job(job).await.assert_succeeded();

    notifications.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn discards_a_held_back_channel_the_type_no_longer_knows(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();

    app.job(held(&user, Kind::Removed, &CoreChannel::Mail))
        .await
        .assert_succeeded();

    notifications.assert_nothing_sent();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn never_suppresses_by_default(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let decision = NeverSuppress
        .decide(&user, &TestNotificationType::Invited, &CoreChannel::Mail)
        .await?;
    assert!(decision.is_send());
    assert!(!decision.is_drop());
    assert!(!decision.is_defer());
    assert_eq!(decision.delay_seconds(), 0);
    Ok(())
}

#[test]
fn treats_a_delay_of_zero_as_a_send() {
    // Holding something back for no time at all only buys a queue round-trip and a second chance
    // to lose the notification.
    assert!(SuppressionDecision::defer(0).is_send());
    assert!(SuppressionDecision::defer(-5).is_send());
    assert_eq!(SuppressionDecision::defer(30).delay_seconds(), 30);
    assert!(SuppressionDecision::drop().is_drop());
}

#[laravel::test(app = common::deferring)]
async fn writes_exactly_one_inbox_row_when_a_deferred_mail_follows(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();

    // The test queue runs the held-back job at once. It sends only the held channel rather than
    // re-sending the notification, so no second row appears.
    to(&user).send(notification_of(Kind::Invited)).await?;

    assert_eq!(count("delivered_notifications").await?, 1);
    notifications.assert_sent_to_where::<TestNotification>(&user, |sent| sent.mail().is_some());
    Ok(())
}

fn not_deferrable() -> Application {
    configure_with(|config| {
        config.deferrable = Default::default();
        config.suppression.policy = Some(Arc::new(DeferMail));
    })
    .create()
}

#[laravel::test(app = not_deferrable)]
async fn refuses_to_defer_a_notification_the_job_cannot_rebuild(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let queue = queue::fake();

    let error = to(&user)
        .send(notification_of(Kind::Invited))
        .await
        .expect_err("the pair is not registered");

    assert!(
        error
            .downcast_ref::<NotificationDeliveryError>()
            .is_some_and(|error| matches!(error, NotificationDeliveryError::NotDeferrable { .. }))
    );
    // Found before anything was stored or scheduled.
    assert_eq!(count("delivered_notifications").await?, 0);
    queue.assert_nothing_pushed();
    Ok(())
}

static COUNTING: LazyLock<Arc<CountingSuppression>> = LazyLock::new(Arc::default);

fn counting() -> Application {
    with_policy(COUNTING.clone())
}

#[laravel::test(app = counting)]
async fn skips_the_policy_for_a_channel_the_recipient_wants_always(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Always),
    )
    .await?;
    assert_eq!(
        immediate(&user, Kind::Invited).await?,
        ["inbox", "live", "mail"]
    );
    assert_eq!(COUNTING.calls(), 0);
    Ok(())
}

async fn neither_drops_nor_defers_always() -> laravel::Result<()> {
    let user = make_user().await?;
    let queue = queue::fake();
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Always),
    )
    .await?;
    assert!(immediate(&user, Kind::Invited).await?.contains(&"mail"));
    to(&user).send(notification_of(Kind::Invited)).await?;
    queue.assert_not_pushed::<DeliverDeferredNotification>();
    Ok(())
}

#[laravel::test(app = common::dropping)]
async fn does_not_drop_a_channel_the_recipient_wants_always(
    _app: Application,
) -> laravel::Result<()> {
    neither_drops_nor_defers_always().await
}

#[laravel::test(app = common::deferring)]
async fn does_not_defer_a_channel_the_recipient_wants_always(
    _app: Application,
) -> laravel::Result<()> {
    neither_drops_nor_defers_always().await
}

#[laravel::test(app = common::dropping)]
async fn lets_a_group_row_ask_for_always_on_every_type_in_it(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        &CoreChannel::Mail,
        Some(ChannelPreference::Always),
    )
    .await?;
    assert!(immediate(&user, Kind::Invited).await?.contains(&"mail"));
    Ok(())
}

#[laravel::test(app = common::dropping)]
async fn lets_a_type_row_put_a_channel_back_under_the_policy_its_group_bypasses(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        &CoreChannel::Mail,
        Some(ChannelPreference::Always),
    )
    .await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::WhenAway),
    )
    .await?;
    // Resolved row-wise: the type row answers the whole question, bypass included, rather than
    // inheriting the group's bypass attribute by attribute.
    assert!(!immediate(&user, Kind::Invited).await?.contains(&"mail"));
    Ok(())
}

#[laravel::test(app = common::dropping)]
async fn sends_an_always_default_past_the_policy(_app: Application) -> laravel::Result<()> {
    assert_eq!(
        immediate(&make_user().await?, Kind::SecurityAlert).await?,
        ["inbox", "live", "mail"]
    );
    Ok(())
}

#[laravel::test(app = common::dropping)]
async fn lets_a_stored_row_override_an_always_default(_app: Application) -> laravel::Result<()> {
    let cases: [(fn() -> _, ChannelPreference); 3] = [
        (
            || of_type(&SecurityType::Alert),
            ChannelPreference::WhenAway,
        ),
        (
            || of_group(&TestGroup::Organisation),
            ChannelPreference::WhenAway,
        ),
        (
            || of_group(&TestGroup::Organisation),
            ChannelPreference::Off,
        ),
    ];
    for (index, (target, preference)) in cases.into_iter().enumerate() {
        let user = make_user_named(&format!("{index}@example.com"), "Test").await?;
        store_preference(&user, target(), &CoreChannel::Mail, Some(preference)).await?;
        assert!(
            !immediate(&user, Kind::SecurityAlert)
                .await?
                .contains(&"mail"),
            "case {index}"
        );
    }
    Ok(())
}

#[laravel::test(app = common::deferring)]
async fn delivers_a_held_back_channel_in_the_language_the_sender_chose(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let notifications = notification::fake();

    // The test queue runs the held-back job at once.
    to(&user)
        .locale("de")
        .send(notification_of(Kind::Invited))
        .await?;

    notifications.assert_sent_to_where::<TestNotification>(&user, |sent| {
        sent.mail().and_then(|mail| mail.text()) == Some("de")
    });
    Ok(())
}

#[laravel::test(app = common::deferring)]
async fn encrypts_the_notification_a_held_back_job_carries(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let queue = queue::fake();
    let notification = notification_with(Kind::Invited, json!({ "code": "731-secret" }));

    to(&user).send(notification.clone()).await?;

    let jobs = queue.pushed::<DeliverDeferredNotification>();
    assert_eq!(jobs.len(), 1);
    assert!(!format!("{:?}", jobs[0].job()).contains("731-secret"));
    assert_eq!(
        laravel::crypt::decrypt::<TestNotification>(&jobs[0].data)?,
        notification
    );
    Ok(())
}

#[laravel::test(app = common::deferring)]
async fn holds_a_channel_on_the_connection_and_queue_the_sender_chose(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let queue = queue::fake();

    to(&user)
        .queue(notification_of(Kind::Invited))
        .on_connection("database")
        .on_queue("bulk")
        .await?;

    queue.assert_pushed_where::<DeliverDeferredNotification>(|job| {
        job.connection() == "database"
            && job.queue() == "bulk"
            && job.connection.as_deref() == Some("database")
            && job.queue.as_deref() == Some("bulk")
    });
    Ok(())
}

fn deferring_on_the_database() -> Application {
    configure_with(|config| config.suppression.policy = Some(Arc::new(DeferMail)))
        .with_config(|config, _| config.queue.default = "database".to_owned())
        .create()
}

#[laravel::test(app = deferring_on_the_database)]
async fn holds_a_channel_on_the_default_connection_when_the_chosen_one_cannot_wait(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let queue = queue::fake();

    to(&user)
        .queue(notification_of(Kind::Invited))
        .on_connection("sync")
        .await?;

    // The delivery itself still goes where the sender wanted it, once the hold is over.
    queue.assert_pushed_where::<DeliverDeferredNotification>(|job| {
        job.connection() == "database" && job.connection.as_deref() == Some("sync")
    });
    Ok(())
}

#[laravel::test(app = common::create)]
async fn queues_the_held_back_channel_as_the_frameworks_own_delivery(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let mut job = held(&user, Kind::Invited, &CoreChannel::Mail);
    job.connection = Some("database".to_owned());
    job.queue = Some("bulk".to_owned());
    let mail = laravel::mail::fake();

    app.job(job).await.assert_succeeded();

    let queued = mail.queued::<laravel::mail::Message>();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].connection(), "database");
    assert_eq!(queued[0].queue(), "bulk");
    Ok(())
}
