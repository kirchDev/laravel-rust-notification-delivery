use crate::channel::Channel;
use crate::config::settings;
use crate::types::NotificationType;

/// Every channel the application exposes, once per value, in UI order.
///
/// A value appears once: where two channels share one, the one listed first in
/// [`NotificationDeliveryConfig::channels`](crate::NotificationDeliveryConfig::channels) wins,
/// before the list is sorted. An application overriding a core channel therefore lists its own
/// first.
#[must_use]
pub fn channels() -> Vec<&'static dyn Channel> {
    let mut channels: Vec<&'static dyn Channel> = Vec::new();
    for channel in settings().channels {
        if !channels
            .iter()
            .any(|known| known.value() == channel.value())
        {
            channels.push(channel);
        }
    }
    channels.sort_by_key(|channel| channel.sort_order());
    channels
}

/// The registered channel stored under `value`.
#[must_use]
pub fn find_channel(value: &str) -> Option<&'static dyn Channel> {
    channels()
        .into_iter()
        .find(|channel| channel.value() == value)
}

/// Every registered notification type, in registration order.
#[must_use]
pub fn types() -> Vec<&'static dyn NotificationType> {
    settings().types
}

/// The registered notification type stored under `value`.
#[must_use]
pub fn find_type(value: &str) -> Option<&'static dyn NotificationType> {
    types()
        .into_iter()
        .find(|notification_type| notification_type.value() == value)
}
