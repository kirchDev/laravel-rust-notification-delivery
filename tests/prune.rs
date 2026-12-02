mod common;

use common::*;
use laravel::testing::prelude::*;

#[laravel::test(app = common::create)]
async fn prunes_nothing_while_no_retention_window_is_configured(
    app: Application,
) -> laravel::Result<()> {
    stored_aged(&make_user().await?, "test.old", 3650, None).await?;

    app.command("notification-delivery:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("No retention window configured — nothing pruned.");

    assert_eq!(count("delivered_notifications").await?, 1);
    Ok(())
}

fn keeping_thirty_days() -> Application {
    configure_with(|config| config.prune.retention_days = Some(30)).create()
}

#[laravel::test(app = keeping_thirty_days)]
async fn prunes_past_the_shared_retention_window(app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    stored_aged(&user, "test.old", 60, None).await?;
    stored_aged(&user, "test.recent", 5, None).await?;

    app.command("notification-delivery:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Pruned 1 stored notifications.");

    assert_eq!(stored_types().await?, ["test.recent"]);
    Ok(())
}

fn keeping_read_for_a_week() -> Application {
    configure_with(|config| config.prune.retention_days_read = Some(7)).create()
}

#[laravel::test(app = keeping_read_for_a_week)]
async fn prunes_read_notifications_on_their_own_shorter_window(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    stored_aged(&user, "test.read", 20, Some(10)).await?;
    stored_aged(&user, "test.unread", 20, None).await?;

    app.command("notification-delivery:prune")
        .await
        .assert_successful();

    assert_eq!(stored_types().await?, ["test.unread"]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn takes_both_windows_from_the_command_line(app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    stored_aged(&user, "test.read", 5, Some(4)).await?;
    stored_aged(&user, "test.old", 40, None).await?;
    stored_aged(&user, "test.recent", 1, None).await?;

    app.command("notification-delivery:prune --days=30 --read-days=3")
        .await
        .assert_successful()
        .assert_error_output_contains("Pruned 2 stored notifications.");

    assert_eq!(stored_types().await?, ["test.recent"]);
    Ok(())
}

#[laravel::test(app = keeping_thirty_days)]
async fn lets_the_command_line_override_the_config(app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    stored_aged(&user, "test.old", 60, None).await?;

    app.command("notification-delivery:prune --days=90")
        .await
        .assert_successful()
        .assert_error_output_contains("Pruned 0 stored notifications.");

    assert_eq!(count("delivered_notifications").await?, 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn refuses_a_negative_window_rather_than_clamping_it_to_now(
    app: Application,
) -> laravel::Result<()> {
    stored_aged(&make_user().await?, "test.recent", 1, None).await?;

    app.command("notification-delivery:prune --days=-5")
        .await
        .assert_failed()
        .assert_error_output_contains(
            "A retention window must not be negative, got [-5] for --days.",
        );
    app.command("notification-delivery:prune --read-days -1")
        .await
        .assert_failed()
        .assert_error_output_contains("got [-1] for --read-days.");

    assert_eq!(count("delivered_notifications").await?, 1);
    Ok(())
}

fn refusing_a_negative_config() -> Application {
    configure_with(|config| config.prune.retention_days = Some(-1)).create()
}

#[laravel::test(app = refusing_a_negative_config)]
async fn refuses_a_negative_window_from_the_config_too(app: Application) -> laravel::Result<()> {
    app.command("notification-delivery:prune")
        .await
        .assert_failed()
        .assert_error_output_contains("must not be negative");
    Ok(())
}

fn keeping_one_day() -> Application {
    configure_with(|config| config.prune.retention_days = Some(1)).create()
}

#[laravel::test(app = keeping_one_day)]
async fn prunes_in_chunks_until_nothing_is_left(app: Application) -> laravel::Result<()> {
    let user = make_user().await?;
    for offset in 1..=5 {
        stored_aged(&user, &format!("test.old.{offset}"), 10, None).await?;
    }

    app.command("notification-delivery:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Pruned 5 stored notifications.");

    assert_eq!(count("delivered_notifications").await?, 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn prunes_every_read_notification_on_a_window_of_zero_days(
    app: Application,
) -> laravel::Result<()> {
    let user = make_user().await?;
    stored_aged(&user, "test.read", 0, Some(0)).await?;
    stored_aged(&user, "test.unread", 0, None).await?;

    app.command("notification-delivery:prune --read-days=0")
        .await
        .assert_successful()
        .assert_error_output_contains("Pruned 1 stored notifications.");

    assert_eq!(stored_types().await?, ["test.unread"]);
    Ok(())
}
