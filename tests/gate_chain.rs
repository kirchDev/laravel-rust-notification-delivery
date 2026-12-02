mod common;

use std::sync::{Arc, LazyLock};

use common::*;
use laravel::db::{self, values};
use laravel::notification;
use laravel::testing::prelude::*;
use laravel_notification_delivery::{
    Channel, ChannelPreference, CoreChannel, Notifiable, preferences, resolver, to,
};

async fn immediate(user: &dyn Notifiable, kind: Kind) -> laravel::Result<Vec<&'static str>> {
    Ok(resolver::decide(user, kind.notification_type())
        .await?
        .values())
}

#[laravel::test(app = common::create)]
async fn sends_every_default_channel_when_the_recipient_has_said_nothing(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    assert_eq!(
        immediate(&user, Kind::Invited).await?,
        ["inbox", "live", "mail"]
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn keeps_a_locked_channel_whatever_the_recipient_asks_for(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    // Gate 2 stops the chain before the preference is even read, which is why the row is written
    // behind the package's back: the action refuses a channel that is not user-configurable.
    db::table("notification_preferences")
        .insert(values! {
            notifiable_type: "user",
            notifiable_id: user.id,
            type: "test.member.invited",
            channel: "inbox",
            enabled: false,
        })
        .await?;
    preferences::forget(&user);
    assert!(immediate(&user, Kind::Invited).await?.contains(&"inbox"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn refuses_to_store_a_preference_for_a_channel_that_is_not_user_configurable(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let error = store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Inbox,
        Some(ChannelPreference::Off),
    )
    .await
    .expect_err("the inbox is not configurable");
    assert_eq!(
        error.to_string(),
        "The [inbox] channel is not user-configurable."
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn drops_a_channel_the_recipient_switched_off(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    assert_eq!(immediate(&user, Kind::Invited).await?, ["inbox", "live"]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn keeps_a_channel_the_recipient_switched_on_that_is_off_by_default(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    assert_eq!(immediate(&user, Kind::OptIn).await?, ["inbox"]);
    store_preference(
        &user,
        of_type(&TestNotificationType::OptIn),
        &CoreChannel::Mail,
        Some(ChannelPreference::WhenAway),
    )
    .await?;
    assert_eq!(immediate(&user, Kind::OptIn).await?, ["inbox", "mail"]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn drops_a_channel_this_recipient_cannot_receive_on(
    _app: Application,
) -> laravel::Result<()> {
    // ExtraChannel::Push is available only to a recipient with a name, standing in for "has a
    // device registered". Gate 1 turns it down before any preference is consulted.
    let nameless = make_user_named("test@example.com", "").await?;
    assert_eq!(immediate(&nameless, Kind::PushAlert).await?, ["inbox"]);

    let named = make_user_named("other@example.com", "Named").await?;
    assert_eq!(immediate(&named, Kind::PushAlert).await?, ["inbox", "push"]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn drops_mail_for_a_recipient_with_no_mail_route(_app: Application) -> laravel::Result<()> {
    let user = make_user_named("", "Test").await?;
    assert_eq!(immediate(&user, Kind::Invited).await?, ["inbox", "live"]);
    Ok(())
}

#[test]
fn drops_mail_for_a_recipient_that_has_no_address_at_all() {
    assert!(!CoreChannel::Mail.is_available_for(&Anonymous));
}

#[laravel::test(app = common::create)]
async fn lets_a_group_preference_stand_in_for_every_type_in_it(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    assert_eq!(immediate(&user, Kind::Invited).await?, ["inbox", "live"]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn lets_a_type_preference_win_over_the_group_it_belongs_to(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::WhenAway),
    )
    .await?;
    assert!(immediate(&user, Kind::Invited).await?.contains(&"mail"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn decides_per_recipient_not_per_notification(_app: Application) -> laravel::Result<()> {
    let one = make_user_named("one@example.com", "One").await?;
    let two = make_user_named("two@example.com", "Two").await?;
    store_preference(
        &two,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    let invited = &TestNotificationType::Invited;
    assert!(
        resolver::decide(&one, invited)
            .await?
            .delivers(&CoreChannel::Mail)
    );
    assert!(
        !resolver::decide(&two, invited)
            .await?
            .delivers(&CoreChannel::Mail)
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn reports_what_it_dropped(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    let decision = resolver::decide(&user, &TestNotificationType::Invited).await?;
    let dropped: Vec<_> = decision
        .dropped()
        .iter()
        .map(|channel| channel.value())
        .collect();
    assert_eq!(dropped, ["mail"]);
    assert!(decision.deferred().is_empty());
    assert!(decision.announces());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn treats_a_recipient_without_a_key_as_having_no_stored_preferences(
    _app: Application,
) -> laravel::Result<()> {
    // No key means nothing was ever stored, and no query is wasted on finding that out: the
    // preferences table is not even there to ask.
    db::table("notification_preferences").delete().await?;
    assert_eq!(
        immediate(&Unsaved, Kind::Invited).await?,
        ["inbox", "live", "mail"]
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn turns_an_unknown_channel_down_in_the_single_channel_recheck(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    // ExtraChannel::Push is not in the definition of TestNotificationType::Removed at all.
    let decision =
        resolver::decide_channel(&user, &TestNotificationType::Removed, &ExtraChannel::Push)
            .await?;
    assert!(decision.is_drop());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn sends_only_the_inbox_for_a_type_that_names_nothing_else(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    assert_eq!(immediate(&user, Kind::Removed).await?, ["inbox"]);
    Ok(())
}

static COUNTING: LazyLock<Arc<CountingSuppression>> = LazyLock::new(Arc::default);

fn counting() -> Application {
    with_policy(COUNTING.clone())
}

#[laravel::test(app = counting)]
async fn runs_the_chain_once_per_recipient_and_send(_app: Application) -> laravel::Result<()> {
    let policy = COUNTING.clone();
    let user = make_user().await?;
    let notifications = notification::fake();

    to(&user).send(notification_of(Kind::Invited)).await?;

    // The inbox asks whether `live` survived, and the channel selection which channels did: both
    // read the one verdict, so a clock-reading policy never gets to disagree with itself.
    assert_eq!(policy.calls(), 1);
    notifications.assert_sent_to::<TestNotification>(&user);
    Ok(())
}
