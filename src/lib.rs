//! The layer [Laravel for Rust](https://docs.rs/laravel-rust)'s notifications leave out: stored
//! notifications with read state, per-recipient channel preferences, and a gate chain that
//! decides delivery before a channel is picked.
//!
//! The schema matches
//! [`kirchdev/laravel-notification-delivery`](https://github.com/kirchDev/laravel-notification-delivery),
//! so a PHP and a Rust application can share one database.

mod actions;
mod channel;
mod config;
mod console;
mod decision;
mod deferred;
mod error;
mod events;
mod has_notification_delivery;
mod inbox;
mod key;
mod migration;
mod models;
mod notifiable;
mod payload;
pub mod preferences;
mod provider;
pub mod registry;
pub mod resolver;
mod send;
mod suppression;
mod types;

pub use actions::{
    PreferenceRow, PreferenceTarget, count_unread_notifications, list_notification_preferences,
    list_notifications, mark_all_notifications_as_read, mark_notification_as_read,
    update_notification_preference,
};
pub use channel::{Channel, ChannelPreference, CoreChannel, same_channel};
pub use config::{Columns, KeyType, Keys, NotificationDeliveryConfig, Prune, Suppression, Tables};
pub use console::PruneDeliveredNotifications;
pub use decision::{Deferred, DeliveryDecision, SuppressionDecision};
pub use deferred::{Deferrable, DeliverDeferredNotification};
pub use error::NotificationDeliveryError;
pub use events::{NotificationBroadcasted, NotificationRead};
pub use has_notification_delivery::HasNotificationDelivery;
pub use key::Key;
pub use models::StoredNotification;
pub use notifiable::{Notifiable, model_key, model_type};
pub use payload::{ActionData, PayloadData};
pub use preferences::{PreferenceSource, cache_per_request, cached};
pub use provider::NotificationDeliveryServiceProvider;
pub use send::{PendingDelivery, PendingQueuedDelivery, TypedNotification, decision, delivers, to};
pub use suppression::{BoxFuture, DeviceSessionSuppression, NeverSuppress, SuppressionPolicy};
pub use types::{
    GROUP_PREFIX, NotificationDefinition, NotificationGroup, NotificationType, group_key,
};
