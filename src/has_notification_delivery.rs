use crate::actions::{self, PreferenceRow};
use crate::models::StoredNotification;
use crate::notifiable::Notifiable;

/// The inbox and the settings grid, read from the recipient. Implemented for every
/// [`Notifiable`].
///
/// ```ignore
/// use laravel_notification_delivery::HasNotificationDelivery;
///
/// let unread = user.unread_notification_count().await?;
/// ```
pub trait HasNotificationDelivery: Notifiable + Sized {
    /// The recipient's newest stored notifications, newest first.
    fn delivered_notifications(
        &self,
        limit: u64,
    ) -> impl Future<Output = laravel::Result<Vec<StoredNotification>>> + Send {
        actions::list_notifications(self, limit, false)
    }

    /// The recipient's newest unread notifications, newest first.
    fn unread_notifications(
        &self,
        limit: u64,
    ) -> impl Future<Output = laravel::Result<Vec<StoredNotification>>> + Send {
        actions::list_notifications(self, limit, true)
    }

    /// The number on the bell.
    fn unread_notification_count(&self) -> impl Future<Output = laravel::Result<u64>> + Send {
        actions::count_unread_notifications(self)
    }

    /// The rows of the recipient's settings grid.
    fn notification_preferences(
        &self,
    ) -> impl Future<Output = laravel::Result<Vec<PreferenceRow>>> + Send {
        actions::list_notification_preferences(self)
    }
}

impl<N: Notifiable> HasNotificationDelivery for N {}
