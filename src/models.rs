use laravel::db::{self, AnyRow, Builder, FromRow, Value, Values, col};
use laravel::time::Timestamp;
use serde_json::Value as Json;

use crate::config::{NotificationDeliveryConfig, settings};
use crate::key::Key;
use crate::notifiable::Notifiable;
use crate::payload::PayloadData;

/// A stored notification: one row of the inbox.
///
/// Read through [`list_notifications`](crate::list_notifications) and the
/// [`HasNotificationDelivery`](crate::HasNotificationDelivery) methods. The struct is plain data
/// rather than a `#[model]`, because the table and the morph key column are only known from the
/// config at runtime.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredNotification {
    pub id: Key,
    pub notifiable_type: String,
    pub notifiable_key: Key,
    /// The notification type's stable key, such as `organisation.member.invited`.
    pub notification_type: String,
    /// What [`PayloadData::to_stored_value`] wrote.
    pub payload: Json,
    pub read_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl StoredNotification {
    /// The id a frontend refers to this row by: the row's own key, as a string.
    #[must_use]
    pub fn public_id(&self) -> String {
        self.id.to_string()
    }

    /// The stored payload, read back leniently: a row outlives the code that wrote it.
    #[must_use]
    pub fn payload_data(&self) -> PayloadData {
        PayloadData::from_value(&self.payload)
    }

    #[must_use]
    pub const fn is_read(&self) -> bool {
        self.read_at.is_some()
    }
}

impl FromRow for StoredNotification {
    fn from_row(row: &AnyRow) -> laravel::Result<Self> {
        let config = settings();
        Ok(Self {
            id: row.try_get("id")?,
            notifiable_type: row.try_get("notifiable_type")?,
            notifiable_key: row.try_get(config.columns.notifiable_morph_key.as_str())?,
            notification_type: row.try_get("type")?,
            payload: row.try_get("payload")?,
            read_at: row.try_get("read_at")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
}

/// The notifications table, scoped to one recipient, or `None` for a recipient without a key: it
/// has no rows to find.
pub(crate) fn notifications_of(
    notifiable: &dyn Notifiable,
    config: &NotificationDeliveryConfig,
) -> Option<Builder> {
    let key = notifiable.notifiable_key()?;
    Some(
        db::table(config.tables.notifications.as_str())
            .filter(col("notifiable_type").eq(notifiable.notifiable_type()))
            .filter(
                col(config.columns.notifiable_morph_key.as_str())
                    .eq(key.bind(config.keys.notifiable_morph)),
            ),
    )
}

/// The preferences table, scoped to one recipient, or `None` for a recipient without a key.
pub(crate) fn preferences_of(
    notifiable: &dyn Notifiable,
    config: &NotificationDeliveryConfig,
) -> Option<Builder> {
    let key = notifiable.notifiable_key()?;
    Some(
        db::table(config.tables.preferences.as_str())
            .filter(col("notifiable_type").eq(notifiable.notifiable_type()))
            .filter(
                col(config.columns.notifiable_morph_key.as_str())
                    .eq(key.bind(config.keys.notifiable_morph)),
            ),
    )
}

/// The morph columns of a new row for this recipient.
pub(crate) fn morph_values(
    notifiable_type: String,
    key: &Key,
    config: &NotificationDeliveryConfig,
) -> Values {
    Values::new().set("notifiable_type", notifiable_type).set(
        config.columns.notifiable_morph_key.as_str(),
        key.bind(config.keys.notifiable_morph),
    )
}

/// Insert `row` into `table` with fresh timestamps and return the new row's key: the generated
/// UUID or ULID, or the key the database assigned.
pub(crate) async fn insert(
    table: &str,
    row: Values,
    config: &NotificationDeliveryConfig,
) -> laravel::Result<Key> {
    let now = laravel::now();
    let row = row.set("created_at", now.clone()).set("updated_at", now);
    match Key::generate(config.keys.primary) {
        Some(key) => {
            db::table(table)
                .insert(row.set("id", key.bind(config.keys.primary)))
                .await?;
            Ok(key)
        }
        None => Ok(Key::Int(db::table(table).insert_get_id(row, "id").await?)),
    }
}

/// The payload as a JSON column value.
pub(crate) fn json(payload: &PayloadData) -> Value<'static> {
    Value::json(payload.to_stored_value())
}
