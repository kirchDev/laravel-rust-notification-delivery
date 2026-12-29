mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use laravel::db::{self, DatabaseManager};
use laravel::testing::prelude::*;
use laravel_notification_delivery::{
    Channel, ChannelPreference, CoreChannel, NotificationDeliveryError, PreferenceRow,
    PreferenceSource, list_notification_preferences, preferences,
};

async fn row() -> laravel::Result<(bool, Option<bool>)> {
    let query = db::table("notification_preferences");
    assert_eq!(query.count().await?, 1, "exactly one row");
    Ok((
        query.value::<bool>("enabled").await?.expect("a row"),
        query
            .value::<Option<bool>>("bypass_suppression")
            .await?
            .flatten(),
    ))
}

fn cell<'a>(
    rows: &'a [PreferenceRow],
    notification_type: &str,
    channel: &str,
) -> &'a PreferenceRow {
    rows.iter()
        .find(|row| row.notification_type == notification_type && row.channel == channel)
        .expect("a row for the type and channel")
}

#[laravel::test(app = common::create)]
async fn resolves_the_finest_tier_that_has_an_answer(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let (invited, mail) = (&TestNotificationType::Invited, &CoreChannel::Mail);

    assert_eq!(preferences::resolve(&user, invited, mail).await?, None);
    assert_eq!(
        preferences::source(&user, invited, mail).await?,
        PreferenceSource::Default
    );

    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    assert_eq!(
        preferences::resolve(&user, invited, mail).await?,
        Some(false)
    );
    assert_eq!(
        preferences::source(&user, invited, mail).await?,
        PreferenceSource::Group
    );

    store_preference(
        &user,
        of_type(invited),
        mail,
        Some(ChannelPreference::WhenAway),
    )
    .await?;
    assert_eq!(
        preferences::resolve(&user, invited, mail).await?,
        Some(true)
    );
    assert_eq!(
        preferences::source(&user, invited, mail).await?,
        PreferenceSource::Type
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn stops_at_the_type_tier_for_an_ungrouped_type(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    // UngroupedType has no group, so the group row that exists is not its group.
    assert_eq!(
        preferences::resolve(&user, &UngroupedType::Plain, &CoreChannel::Mail).await?,
        None
    );
    assert_eq!(
        preferences::source(&user, &UngroupedType::Plain, &CoreChannel::Mail).await?,
        PreferenceSource::Default
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn stores_only_what_deviates(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let target = of_type(&TestNotificationType::Invited);
    assert_eq!(count("notification_preferences").await?, 0);

    store_preference(
        &user,
        target,
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    assert_eq!(count("notification_preferences").await?, 1);

    // Clearing is not the same as switching off: `None` puts the recipient back on the type's own
    // default, which is what lets a changed default reach the people who never touched it.
    store_preference(&user, target, &CoreChannel::Mail, None).await?;
    assert_eq!(count("notification_preferences").await?, 0);
    assert_eq!(
        preferences::resolve(&user, &TestNotificationType::Invited, &CoreChannel::Mail).await?,
        None
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn updates_an_existing_row_rather_than_adding_a_second(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let target = of_type(&TestNotificationType::Invited);
    store_preference(
        &user,
        target,
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    store_preference(
        &user,
        target,
        &CoreChannel::Mail,
        Some(ChannelPreference::WhenAway),
    )
    .await?;

    assert_eq!(row().await?, (true, None));
    let query = db::table("notification_preferences");
    assert_eq!(
        query.value::<String>("type").await?.as_deref(),
        Some("test.member.invited")
    );
    assert_eq!(
        query.value::<String>("channel").await?.as_deref(),
        Some("mail")
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn refuses_to_store_a_preference_for_a_recipient_without_a_key(
    _app: Application,
) -> laravel::Result<()> {
    let error = store_preference(
        &Unsaved,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await
    .expect_err("nothing to store it against");
    assert!(matches!(
        error.downcast_ref::<NotificationDeliveryError>(),
        Some(NotificationDeliveryError::UnsavedNotifiable)
    ));
    assert_eq!(error.status(), 422);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn serves_repeated_lookups_from_one_query(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    let queries = Arc::new(AtomicUsize::new(0));
    let counter = queries.clone();
    laravel::resolve::<DatabaseManager>()
        .await?
        .listen(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        });

    preferences::cached(async {
        let (invited, removed) = (
            &TestNotificationType::Invited,
            &TestNotificationType::Removed,
        );
        preferences::resolve(&user, invited, &CoreChannel::Mail).await?;
        let first = queries.load(Ordering::SeqCst);
        assert_eq!(first, 1);

        preferences::resolve(&user, invited, &CoreChannel::Mail).await?;
        preferences::resolve(&user, removed, &CoreChannel::Live).await?;
        assert_eq!(
            queries.load(Ordering::SeqCst),
            first,
            "served from the cache"
        );

        preferences::flush();
        preferences::resolve(&user, invited, &CoreChannel::Mail).await?;
        assert_eq!(queries.load(Ordering::SeqCst), first + 1);
        Ok::<_, laravel::Error>(())
    })
    .await?;

    let before = queries.load(Ordering::SeqCst);
    preferences::resolve(&user, &TestNotificationType::Invited, &CoreChannel::Mail).await?;
    preferences::resolve(&user, &TestNotificationType::Invited, &CoreChannel::Mail).await?;
    assert_eq!(
        queries.load(Ordering::SeqCst),
        before + 2,
        "outside a cache, every lookup queries"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn forgets_a_recipient_after_a_write_through_the_package(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let (invited, mail) = (&TestNotificationType::Invited, &CoreChannel::Mail);
    preferences::cached(async {
        assert_eq!(preferences::resolve(&user, invited, mail).await?, None);
        store_preference(&user, of_type(invited), mail, Some(ChannelPreference::Off)).await?;
        assert_eq!(
            preferences::resolve(&user, invited, mail).await?,
            Some(false),
            "a settings page that saves and re-renders in one request shows what it stored"
        );
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[laravel::test(app = common::create)]
async fn renders_the_settings_grid(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    let rows = list_notification_preferences(&user).await?;

    assert_eq!(
        cell(&rows, "test.member.invited", "inbox"),
        &PreferenceRow {
            notification_type: "test.member.invited".to_owned(),
            group: Some("organisation".to_owned()),
            channel: "inbox".to_owned(),
            preference: ChannelPreference::On,
            locked: true,
            configurable: false,
            quietable: false,
            source: PreferenceSource::Default,
        }
    );
    let invited_mail = cell(&rows, "test.member.invited", "mail");
    assert_eq!(invited_mail.preference, ChannelPreference::Off);
    assert!(invited_mail.quietable);
    assert_eq!(invited_mail.source, PreferenceSource::Group);
    let opt_in_mail = cell(&rows, "test.opt.in", "mail");
    assert_eq!(opt_in_mail.preference, ChannelPreference::Off);
    assert_eq!(opt_in_mail.source, PreferenceSource::Group);

    assert_eq!(
        serde_json::to_value(cell(&rows, "test.member.invited", "inbox"))?,
        serde_json::json!({
            "type": "test.member.invited",
            "group": "organisation",
            "channel": "inbox",
            "preference": "on",
            "locked": true,
            "configurable": false,
            "quietable": false,
            "source": "default",
        })
    );
    Ok(())
}

fn with_security_alerts() -> Application {
    configure_with(|config| config.types.push(&SecurityType::Alert)).create()
}

#[laravel::test(app = with_security_alerts)]
async fn reports_what_each_channel_is_set_to_in_the_settings_grid(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let invited = of_type(&TestNotificationType::Invited);
    store_preference(
        &user,
        invited,
        &CoreChannel::Mail,
        Some(ChannelPreference::Always),
    )
    .await?;
    store_preference(
        &user,
        invited,
        &CoreChannel::Live,
        Some(ChannelPreference::Off),
    )
    .await?;

    let preference = async |notification_type: &str, channel: &str| {
        let rows = list_notification_preferences(&user).await?;
        let row = cell(&rows, notification_type, channel);
        Ok::<_, laravel::Error>((row.preference, row.source))
    };
    use ChannelPreference::{Always, Off, On, WhenAway};
    use PreferenceSource::{Default, Group, Type};
    assert_eq!(
        preference("test.member.invited", "mail").await?,
        (Always, Type)
    );
    assert_eq!(
        preference("test.member.invited", "live").await?,
        (Off, Type)
    );
    assert_eq!(
        preference("test.digest", "mail").await?,
        (WhenAway, Default)
    );
    assert_eq!(
        preference("test.security.alert", "mail").await?,
        (Always, Default)
    );
    assert_eq!(
        preference("test.security.alert", "live").await?,
        (On, Default)
    );

    // A group row outranks the type's own `always` default.
    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        &CoreChannel::Mail,
        Some(WhenAway),
    )
    .await?;
    assert_eq!(
        preference("test.security.alert", "mail").await?,
        (WhenAway, Group)
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn resolves_a_stored_row_as_one_answer_bypass_included(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let (invited, mail) = (&TestNotificationType::Invited, &CoreChannel::Mail);
    store_preference(
        &user,
        of_group(&TestGroup::Organisation),
        mail,
        Some(ChannelPreference::Always),
    )
    .await?;
    assert_eq!(
        preferences::preference(&user, invited, mail).await?,
        Some(ChannelPreference::Always)
    );

    store_preference(
        &user,
        of_type(invited),
        mail,
        Some(ChannelPreference::WhenAway),
    )
    .await?;
    assert_eq!(
        preferences::preference(&user, invited, mail).await?,
        Some(ChannelPreference::WhenAway)
    );
    assert_eq!(
        preferences::resolve(&user, invited, mail).await?,
        Some(true)
    );
    assert_eq!(
        preferences::preference(&user, &TestNotificationType::Removed, &CoreChannel::Live).await?,
        None
    );
    Ok(())
}

fn push_only() -> Application {
    configure_with(|config| config.types = vec![&PushOnlyType::Alert]).create()
}

#[laravel::test(app = push_only)]
async fn leaves_out_a_channel_the_recipient_cannot_receive_on(
    _app: Application,
) -> laravel::Result<()> {
    let nameless = make_user_named("test@example.com", "").await?;
    let named = make_user_named("named@example.com", "Named").await?;
    let channels = async |user: &User| {
        Ok::<_, laravel::Error>(
            list_notification_preferences(user)
                .await?
                .into_iter()
                .map(|row| row.channel)
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(channels(&nameless).await?, ["inbox"]);
    assert_eq!(channels(&named).await?, ["inbox", "push"]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn stores_a_quietable_channel_as_off_when_away_or_always(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let target = of_type(&TestNotificationType::Invited);

    store_preference(
        &user,
        target,
        &CoreChannel::Mail,
        Some(ChannelPreference::Always),
    )
    .await?;
    assert_eq!(row().await?, (true, Some(true)));

    // Stepping back from "always" to "when away" has to clear the bypass, not leave it behind on
    // the row it updates.
    store_preference(
        &user,
        target,
        &CoreChannel::Mail,
        Some(ChannelPreference::WhenAway),
    )
    .await?;
    assert_eq!(row().await?, (true, None));

    store_preference(
        &user,
        target,
        &CoreChannel::Mail,
        Some(ChannelPreference::Off),
    )
    .await?;
    assert_eq!(row().await?, (false, None));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn stores_a_channel_that_is_not_quietable_as_off_or_on(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    store_preference(
        &user,
        of_type(&TestNotificationType::Invited),
        &CoreChannel::Live,
        Some(ChannelPreference::On),
    )
    .await?;
    assert_eq!(row().await?, (true, None));
    assert_eq!(
        preferences::preference(&user, &TestNotificationType::Invited, &CoreChannel::Live).await?,
        Some(ChannelPreference::On)
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn refuses_a_preference_the_channel_cannot_express(_app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    let cases: [(&dyn Channel, ChannelPreference, &str); 3] = [
        (
            &CoreChannel::Mail,
            ChannelPreference::On,
            "The [mail] channel accepts only [off, when_away, always], not [on].",
        ),
        (
            &CoreChannel::Live,
            ChannelPreference::WhenAway,
            "The [live] channel accepts only [off, on], not [when_away].",
        ),
        (
            &CoreChannel::Live,
            ChannelPreference::Always,
            "The [live] channel accepts only [off, on], not [always].",
        ),
    ];
    for (channel, preference, message) in cases {
        let error = store_preference(
            &user,
            of_type(&TestNotificationType::Invited),
            channel,
            Some(preference),
        )
        .await
        .expect_err("not accepted");
        assert_eq!(error.to_string(), message);
    }
    assert_eq!(count("notification_preferences").await?, 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn stores_one_row_when_two_tabs_save_the_same_switch_at_once(
    _app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    let save = |preference| {
        store_preference(
            &user,
            of_type(&TestNotificationType::Invited),
            &CoreChannel::Mail,
            Some(preference),
        )
    };

    let (first, second) = tokio::join!(
        save(ChannelPreference::Off),
        save(ChannelPreference::Always)
    );
    first?;
    second?;

    assert_eq!(count("notification_preferences").await?, 1);
    Ok(())
}
