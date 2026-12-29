mod common;

use common::*;
use laravel::testing::prelude::*;
use laravel_notification_delivery::{
    Channel, CoreChannel, Deferred, DeliveryDecision, NotificationRead, registry, resolver,
    same_channel,
};

fn values(channels: &[&'static dyn Channel]) -> Vec<&'static str> {
    channels.iter().map(|channel| channel.value()).collect()
}

#[laravel::test(app = common::create)]
async fn lists_the_core_channels_in_ui_order(_app: Application) -> laravel::Result<()> {
    assert_eq!(values(&registry::channels()), ["inbox", "live", "mail"]);
    Ok(())
}

fn with_push() -> Application {
    configure_with(|config| {
        config.channels = vec![
            &ExtraChannel::Push,
            &CoreChannel::Inbox,
            &CoreChannel::Live,
            &CoreChannel::Mail,
        ];
    })
    .create()
}

#[laravel::test(app = with_push)]
async fn takes_an_applications_own_channel_alongside_the_core_ones(
    _app: Application,
) -> laravel::Result<()> {
    assert_eq!(
        values(&registry::channels()),
        ["inbox", "live", "mail", "push"]
    );
    assert!(same_channel(
        registry::find_channel("push").expect("registered"),
        &ExtraChannel::Push
    ));
    assert!(registry::find_channel("carrier-pigeon").is_none());
    Ok(())
}

fn overriding_mail() -> Application {
    configure_with(|config| {
        config.channels.insert(0, &OverridingMailChannel::Mail);
    })
    .create()
}

#[laravel::test(app = overriding_mail)]
async fn lets_the_first_registered_channel_win_a_colliding_value_whatever_its_sort_order(
    _app: Application,
) -> laravel::Result<()> {
    let mail = registry::find_channel("mail").expect("registered");
    assert!(same_channel(mail, &OverridingMailChannel::Mail));
    let channels = registry::channels();
    assert_eq!(values(&channels), ["inbox", "live", "mail"]);
    assert!(same_channel(channels[2], &OverridingMailChannel::Mail));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn lists_the_registered_types(_app: Application) -> laravel::Result<()> {
    let types: Vec<_> = registry::types().iter().map(|ty| ty.value()).collect();
    assert_eq!(
        types,
        [
            "test.member.invited",
            "test.member.removed",
            "test.digest",
            "test.opt.in"
        ]
    );
    assert_eq!(
        registry::find_type("test.member.invited").map(|ty| ty.value()),
        Some("test.member.invited")
    );
    assert!(registry::find_type("nope").is_none());
    Ok(())
}

#[test]
fn reports_a_deferred_channel_and_its_delay() {
    let decision = DeliveryDecision::new(
        Vec::new(),
        vec![Deferred {
            channel: &CoreChannel::Mail,
            delay_seconds: 60,
        }],
        Vec::new(),
    );
    assert_eq!(decision.deferred().len(), 1);
    assert_eq!(decision.deferred()[0].channel.value(), "mail");
    assert_eq!(decision.deferred()[0].delay_seconds, 60);
    assert!(decision.immediate().is_empty());
    assert!(decision.values().is_empty());
    assert!(!decision.announces());
}

#[laravel::test(app = common::create)]
async fn sends_a_locked_channel_straight_through_the_single_channel_recheck(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let decision =
        resolver::decide_channel(&user, &TestNotificationType::Invited, &CoreChannel::Inbox)
            .await?;
    assert!(decision.is_send());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn sends_a_channel_that_does_not_interrupt_out_of_band_through_the_recheck(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let decision =
        resolver::decide_channel(&user, &TestNotificationType::Invited, &CoreChannel::Live).await?;
    assert!(decision.is_send());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn routes_a_read_to_the_channels_a_recipient_names_for_itself(
    _app: Application,
) -> laravel::Result<()> {
    let user = BroadcastRoutingUser(make_user().await?);
    assert_eq!(
        NotificationRead::new(&user, None, 0).channels,
        [format!("inbox.{}", user.0.id), "support".to_owned()]
    );
    // A recipient without a key still gets a channel name, with the key left empty.
    assert_eq!(NotificationRead::new(&Unsaved, None, 0).channels, ["user."]);
    Ok(())
}
