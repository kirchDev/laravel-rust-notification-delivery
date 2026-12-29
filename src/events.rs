use laravel::broadcast::{Broadcast, Channel};
use laravel::event::Event;
use serde_json::{Value, json};

use crate::key::Key;
use crate::notifiable::Notifiable;
use crate::payload::PayloadData;

/// Fired by the inbox when it stores a notification, unless the type's definition switched the
/// broadcast off. Broadcast as `NotificationBroadcasted` on the recipient's private channels, with
/// the whole payload, `publicId` and `announce` included.
///
/// The data sync (counter and list) and the interruption (the toast) travel in this one event;
/// `announce` tells the frontend whether to show the toast or only update the bell.
#[derive(Clone, Debug, Event)]
#[event(broadcast)]
pub struct NotificationBroadcasted {
    pub notifiable_type: String,
    pub notifiable_key: Option<Key>,
    /// The private channels it broadcasts on, without the `private-` prefix.
    pub channels: Vec<String>,
    pub notification: PayloadData,
}

impl NotificationBroadcasted {
    #[must_use]
    pub fn new(notifiable: &dyn Notifiable, notification: PayloadData) -> Self {
        Self {
            notifiable_type: notifiable.notifiable_type(),
            notifiable_key: notifiable.notifiable_key(),
            channels: notifiable.receives_broadcast_notifications_on(),
            notification,
        }
    }
}

fn private(names: &[String]) -> laravel::Result<Vec<Channel>> {
    names
        .iter()
        .map(|name| Channel::private(name.clone()))
        .collect()
}

impl Broadcast for NotificationBroadcasted {
    fn broadcast_on(&self) -> laravel::Result<Vec<Channel>> {
        private(&self.channels)
    }

    /// An explicit name, so the frontend listens for `NotificationBroadcasted` rather than for
    /// wherever the struct happens to live.
    fn broadcast_as(&self) -> &str {
        "NotificationBroadcasted"
    }

    fn broadcast_with(&self) -> laravel::Result<Value> {
        Ok(self.notification.to_value())
    }
}

/// Fired when a recipient reads one notification or all of them, so every other open tab can
/// update its bell. Broadcast as `NotificationRead` with `{ publicId, unreadCount }`.
#[derive(Clone, Debug, Event)]
#[event(broadcast)]
pub struct NotificationRead {
    pub notifiable_type: String,
    pub notifiable_key: Option<Key>,
    /// The private channels it broadcasts on, without the `private-` prefix.
    pub channels: Vec<String>,
    /// The row that was read; `None` when everything was marked at once.
    pub public_id: Option<String>,
    /// The recipient's unread count after the read, so a listener need not ask.
    pub unread_count: u64,
}

impl NotificationRead {
    #[must_use]
    pub fn new(notifiable: &dyn Notifiable, public_id: Option<String>, unread_count: u64) -> Self {
        Self {
            notifiable_type: notifiable.notifiable_type(),
            notifiable_key: notifiable.notifiable_key(),
            channels: notifiable.receives_broadcast_notifications_on(),
            public_id,
            unread_count,
        }
    }
}

impl Broadcast for NotificationRead {
    fn broadcast_on(&self) -> laravel::Result<Vec<Channel>> {
        private(&self.channels)
    }

    fn broadcast_as(&self) -> &str {
        "NotificationRead"
    }

    fn broadcast_with(&self) -> laravel::Result<Value> {
        Ok(json!({ "publicId": self.public_id, "unreadCount": self.unread_count }))
    }
}
