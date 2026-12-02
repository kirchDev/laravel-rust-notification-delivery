use std::fmt;
use std::future::Future;
use std::pin::Pin;

use laravel::db::{self, col};
use laravel::time::ToSpan;

use crate::channel::Channel;
use crate::config::settings;
use crate::decision::SuppressionDecision;
use crate::notifiable::Notifiable;
use crate::types::NotificationType;

/// A boxed future a [`SuppressionPolicy`] returns, so the policy stays usable as a trait object.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Gate 4: is this a bad moment for this channel?
///
/// The one gate the package does not own. Deciding what "quiet" means would force it to know
/// about device sessions, presence, working hours and time zones, so it ships [`NeverSuppress`]
/// and the application sets its own in
/// [`Suppression::policy`](crate::Suppression::policy).
///
/// Only channels whose [`is_quietable`](Channel::is_quietable) is true reach this gate, and only
/// when the resolved preference is not [`Always`](crate::ChannelPreference::Always).
///
/// ```ignore
/// #[derive(Debug)]
/// struct WorkingHours;
///
/// impl SuppressionPolicy for WorkingHours {
///     fn decide<'a>(
///         &'a self,
///         _: &'a dyn Notifiable,
///         _: &'a dyn NotificationType,
///         _: &'a dyn Channel,
///     ) -> BoxFuture<'a, laravel::Result<SuppressionDecision>> {
///         Box::pin(async move {
///             let hour = laravel::now().hour();
///             Ok(if (9..18).contains(&hour) { SuppressionDecision::send() } else { SuppressionDecision::drop() })
///         })
///     }
/// }
/// ```
pub trait SuppressionPolicy: fmt::Debug + Send + Sync {
    /// Decide whether `channel` delivers now, is dropped, or is held back.
    fn decide<'a>(
        &'a self,
        notifiable: &'a dyn Notifiable,
        notification_type: &'a dyn NotificationType,
        channel: &'a dyn Channel,
    ) -> BoxFuture<'a, laravel::Result<SuppressionDecision>>;
}

/// The default gate 4: every channel delivers now.
///
/// The safe choice for a package that knows nothing about the application: suppressing by
/// default would lose notifications in every application that never configured a policy.
#[derive(Clone, Copy, Debug, Default)]
pub struct NeverSuppress;

impl SuppressionPolicy for NeverSuppress {
    fn decide<'a>(
        &'a self,
        _: &'a dyn Notifiable,
        _: &'a dyn NotificationType,
        _: &'a dyn Channel,
    ) -> BoxFuture<'a, laravel::Result<SuppressionDecision>> {
        Box::pin(async { Ok(SuppressionDecision::send()) })
    }
}

/// A presence-aware gate 4 that reads a device table such as the one laravel-device-sessions
/// keeps.
///
/// Somebody with a device seen seconds ago is looking at the application right now, so a quietable
/// channel is held back long enough for them to see the toast and read it. The job that runs when
/// the delay expires discards the delivery if the notification has been read by then, and sends it
/// otherwise.
///
/// It reads the device table's `last_seen_at` and never `users.last_seen_at`: that column belongs
/// to the application, is written by a listener some projects have and others do not, and a
/// policy that depended on it would silently never suppress in the ones that do not.
///
/// The table and the user column it reads come from
/// [`Suppression`](crate::Suppression); a device counts when its `revoked_at` is null and its
/// `last_seen_at` falls within the presence window.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeviceSessionSuppression;

impl DeviceSessionSuppression {
    async fn is_present(notifiable: &dyn Notifiable) -> laravel::Result<bool> {
        let Some(key) = notifiable.notifiable_key() else {
            return Ok(false);
        };
        let config = settings();
        let window = i64::try_from(config.suppression.presence_window).unwrap_or(i64::MAX);
        let Ok(since) = laravel::now().checked_sub(window.seconds()) else {
            return Ok(true);
        };
        db::table(config.suppression.devices_table.as_str())
            .filter(col(config.suppression.devices_user_foreign_key.as_str()).eq(key))
            .filter(col("revoked_at").is_null())
            .filter(col("last_seen_at").ge(since))
            .exists()
            .await
    }
}

impl SuppressionPolicy for DeviceSessionSuppression {
    fn decide<'a>(
        &'a self,
        notifiable: &'a dyn Notifiable,
        _: &'a dyn NotificationType,
        channel: &'a dyn Channel,
    ) -> BoxFuture<'a, laravel::Result<SuppressionDecision>> {
        Box::pin(async move {
            if !channel.is_quietable() || !Self::is_present(notifiable).await? {
                return Ok(SuppressionDecision::send());
            }
            let defer = i64::try_from(settings().suppression.defer).unwrap_or(i64::MAX);
            Ok(SuppressionDecision::defer(defer))
        })
    }
}
