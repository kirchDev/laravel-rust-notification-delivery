use std::fmt;
use std::sync::Arc;

use laravel::config::Section;

use crate::channel::{Channel, CoreChannel};
use crate::deferred::Deferrable;
use crate::suppression::SuppressionPolicy;
use crate::types::NotificationType;

/// The package's config section. Everything here is set in code, in the application's config
/// callback:
///
/// ```ignore
/// Application::configure().with_config(|config, _| {
///     let delivery = config.section_mut::<laravel_notification_delivery::NotificationDeliveryConfig>();
///     delivery.types.extend(OrganisationNotification::ALL);
///     delivery.prune.retention_days_read = Some(90);
/// });
/// ```
///
/// Table names, the morph key column and the key types shape the migrations, so set them before
/// migrating: the schema bakes them in, and a later change needs a migration of the application's
/// own.
#[derive(Clone, Debug, Section)]
pub struct NotificationDeliveryConfig {
    pub tables: Tables,
    pub columns: Columns,
    pub keys: Keys,
    /// Every channel the application exposes, in registration order. A settings page has to
    /// render a column for a channel nothing has been sent on yet, and that list can't be
    /// derived from stored rows, only declared. Where two channels share a value, the one listed
    /// first wins, so an application overriding a core channel lists its own first.
    #[section(default = CoreChannel::ALL.to_vec())]
    pub channels: Vec<&'static dyn Channel>,
    /// Every notification type the application declares. Sending needs nothing from this list;
    /// it is what lets a settings page enumerate every type a recipient can configure.
    /// Registration is explicit rather than discovered, so a type shipped by another crate is
    /// listed the same way as the application's own.
    pub types: Vec<&'static dyn NotificationType>,
    pub suppression: Suppression,
    pub prune: Prune,
    /// The notifications whose channels a suppression policy may hold back, so the deferred
    /// delivery job can rebuild them when the delay expires.
    pub deferrable: Deferrable,
}

/// The package's table names.
///
/// `notifications` is deliberately not called `notifications`: that name belongs to Laravel's
/// own database channel in a PHP application sharing the database, and leaving it free keeps
/// both usable side by side.
#[derive(Clone, Debug)]
pub struct Tables {
    pub notifications: String,
    pub preferences: String,
}

impl Default for Tables {
    fn default() -> Self {
        Self {
            notifications: "delivered_notifications".to_owned(),
            preferences: "notification_preferences".to_owned(),
        }
    }
}

/// The recipient is polymorphic, and this names its key column. The morph type column is fixed
/// at `notifiable_type`: a morph type is a string on every key type, so there is nothing to
/// configure.
#[derive(Clone, Debug)]
pub struct Columns {
    pub notifiable_morph_key: String,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            notifiable_morph_key: "notifiable_id".to_owned(),
        }
    }
}

/// The column type of each kind of key.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keys {
    /// The `id` of both tables.
    pub primary: KeyType,
    /// The key of the models you notify. It must match their key type, or the morph key won't
    /// line up with the ids stored in it.
    pub notifiable_morph: KeyType,
}

/// How a key is stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyType {
    /// An unsigned big integer, auto-incrementing as a primary key.
    #[default]
    Id,
    /// A UUID; new primary keys are time-ordered (version 7).
    Uuid,
    /// A ULID.
    Ulid,
}

impl fmt::Display for KeyType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Id => "id",
            Self::Uuid => "uuid",
            Self::Ulid => "ulid",
        })
    }
}

/// Gate 4's settings.
#[derive(Clone, Debug)]
pub struct Suppression {
    /// The policy that answers gate 4, or `None` for [`NeverSuppress`](crate::NeverSuppress).
    /// Set it to [`DeviceSessionSuppression`](crate::DeviceSessionSuppression) to hold quietable
    /// channels back while the recipient is present, or to a policy of your own.
    pub policy: Option<Arc<dyn SuppressionPolicy>>,
    /// How recently, in seconds, a device must have been seen for its user to count as present.
    pub presence_window: u64,
    /// How long, in seconds, a quietable channel is held back for a present user before the job
    /// checks whether they read the notification.
    pub defer: u64,
    /// The device table [`DeviceSessionSuppression`](crate::DeviceSessionSuppression) reads.
    pub devices_table: String,
    /// The column of that table holding the user's key.
    pub devices_user_foreign_key: String,
}

impl Default for Suppression {
    fn default() -> Self {
        Self {
            policy: None,
            presence_window: 300,
            defer: 120,
            devices_table: "user_devices".to_owned(),
            devices_user_foreign_key: "user_id".to_owned(),
        }
    }
}

/// The retention windows `notification-delivery:prune` applies, in days.
///
/// Both default to `None`: never delete. A record of who was invited when can be the reason
/// somebody still has access years later, and that call belongs to the application. The command
/// ships unscheduled.
#[derive(Clone, Copy, Debug, Default)]
pub struct Prune {
    /// Every stored notification older than this is deleted.
    pub retention_days: Option<i64>,
    /// Read notifications go stale faster than unread ones, so they get a window of their own.
    pub retention_days_read: Option<i64>,
}

impl NotificationDeliveryConfig {
    /// Every configured table and column name, each with the setting it comes from.
    pub(crate) fn identifiers(&self) -> [(&'static str, &str); 5] {
        [
            ("tables.notifications", &self.tables.notifications),
            ("tables.preferences", &self.tables.preferences),
            (
                "columns.notifiable_morph_key",
                &self.columns.notifiable_morph_key,
            ),
            ("suppression.devices_table", &self.suppression.devices_table),
            (
                "suppression.devices_user_foreign_key",
                &self.suppression.devices_user_foreign_key,
            ),
        ]
    }
}

/// The package config the application set up.
pub(crate) fn settings() -> NotificationDeliveryConfig {
    laravel::config()
        .section::<NotificationDeliveryConfig>()
        .clone()
}
