mod common;

use common::*;
use laravel::db::{self, values};
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_notification_delivery::{
    Channel, CoreChannel, DeviceSessionSuppression, Notifiable, SuppressionDecision,
    SuppressionPolicy,
};

async fn devices_table() -> laravel::Result<()> {
    statement(
        "CREATE TABLE user_devices (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, \
         last_seen_at TEXT NULL, revoked_at TEXT NULL)",
    )
    .await
}

async fn register_device(user: &User, seconds_ago: i64, revoked: bool) -> laravel::Result<()> {
    let last_seen_at = laravel::now().checked_sub(seconds_ago.seconds())?;
    db::table("user_devices")
        .insert(values! {
            user_id: user.id,
            last_seen_at: last_seen_at,
            revoked_at: revoked.then(laravel::now),
        })
        .await?;
    Ok(())
}

async fn decide(
    notifiable: &dyn Notifiable,
    channel: &dyn Channel,
) -> laravel::Result<SuppressionDecision> {
    DeviceSessionSuppression
        .decide(notifiable, &TestNotificationType::Invited, channel)
        .await
}

#[laravel::test(app = common::create)]
async fn holds_a_quietable_channel_back_for_a_recipient_who_is_present(
    _app: Application,
) -> laravel::Result<()> {
    devices_table().await?;
    let user = make_user().await?;
    register_device(&user, 30, false).await?;

    let decision = decide(&user, &CoreChannel::Mail).await?;
    assert!(decision.is_defer());
    assert_eq!(decision.delay_seconds(), 120);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn sends_straight_away_for_a_recipient_nobody_has_seen(
    _app: Application,
) -> laravel::Result<()> {
    devices_table().await?;
    let user = make_user().await?;
    register_device(&user, 3600, false).await?;
    assert!(decide(&user, &CoreChannel::Mail).await?.is_send());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn ignores_a_revoked_device(_app: Application) -> laravel::Result<()> {
    devices_table().await?;
    let user = make_user().await?;
    register_device(&user, 10, true).await?;
    assert!(decide(&user, &CoreChannel::Mail).await?.is_send());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn never_holds_back_a_channel_that_does_not_interrupt_out_of_band(
    _app: Application,
) -> laravel::Result<()> {
    devices_table().await?;
    let user = make_user().await?;
    register_device(&user, 10, false).await?;
    assert!(decide(&user, &CoreChannel::Live).await?.is_send());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn sends_for_a_recipient_without_a_key(_app: Application) -> laravel::Result<()> {
    // No device table either: a recipient without a key is never looked up.
    assert!(decide(&Unsaved, &CoreChannel::Mail).await?.is_send());
    Ok(())
}

fn with_short_windows() -> Application {
    configure_with(|config| {
        config.suppression.presence_window = 10;
        config.suppression.defer = 45;
    })
    .create()
}

#[laravel::test(app = with_short_windows)]
async fn takes_both_windows_from_config(_app: Application) -> laravel::Result<()> {
    devices_table().await?;
    let user = make_user().await?;
    register_device(&user, 30, false).await?;
    assert!(decide(&user, &CoreChannel::Mail).await?.is_send());

    register_device(&user, 5, false).await?;
    assert_eq!(decide(&user, &CoreChannel::Mail).await?.delay_seconds(), 45);
    Ok(())
}

fn with_own_device_table() -> Application {
    configure_with(|config| {
        config.suppression.devices_table = "sessions_by_device".to_owned();
        config.suppression.devices_user_foreign_key = "member_id".to_owned();
    })
    .create()
}

#[laravel::test(app = with_own_device_table)]
async fn reads_the_device_table_the_config_names(_app: Application) -> laravel::Result<()> {
    statement(
        "CREATE TABLE sessions_by_device (id INTEGER PRIMARY KEY, member_id INTEGER NOT NULL, \
         last_seen_at TEXT NULL, revoked_at TEXT NULL)",
    )
    .await?;
    let user = make_user().await?;
    db::table("sessions_by_device")
        .insert(values! { member_id: user.id, last_seen_at: laravel::now() })
        .await?;
    assert!(decide(&user, &CoreChannel::Mail).await?.is_defer());
    Ok(())
}

fn presence_aware() -> Application {
    with_policy(std::sync::Arc::new(DeviceSessionSuppression))
}

#[laravel::test(app = presence_aware)]
async fn holds_mail_back_through_a_whole_send_while_the_recipient_is_present(
    _app: Application,
) -> laravel::Result<()> {
    devices_table().await?;
    let user = make_user().await?;
    register_device(&user, 30, false).await?;
    let queue = laravel::queue::fake();

    laravel_notification_delivery::to(&user)
        .send(notification_of(Kind::Invited))
        .await?;

    queue.assert_pushed_where::<laravel_notification_delivery::DeliverDeferredNotification>(
        |job| job.channel == "mail" && job.delay() == 120.seconds(),
    );
    Ok(())
}
