use laravel::db::{self, Values, col};
use serde::Serialize;

use crate::channel::{Channel, ChannelPreference};
use crate::config::{KeyType, settings};
use crate::error::NotificationDeliveryError;
use crate::events::NotificationRead;
use crate::key::Key;
use crate::models::{StoredNotification, morph_values, notifications_of, timestamped};
use crate::notifiable::{Notifiable, morph_of};
use crate::preferences::{self, PreferenceSource};
use crate::registry;
use crate::types::{NotificationGroup, NotificationType, group_key};

/// How many unread notifications the recipient has: the number on the bell. Zero for a recipient
/// without a key.
///
/// # Errors
///
/// Fails when the query fails.
pub async fn count_unread_notifications(notifiable: &dyn Notifiable) -> laravel::Result<u64> {
    let config = settings();
    match notifications_of(notifiable, &config) {
        None => Ok(0),
        Some(query) => query.filter(col("read_at").is_null()).count().await,
    }
}

/// The recipient's newest notifications, newest first, at most `limit` of them (at least one).
/// Empty for a recipient without a key.
///
/// Ordered by `created_at` and then by `id`, so two notifications stored within the same second
/// still come back in a stable order.
///
/// # Errors
///
/// Fails when the query fails.
pub async fn list_notifications(
    notifiable: &dyn Notifiable,
    limit: u64,
    unread_only: bool,
) -> laravel::Result<Vec<StoredNotification>> {
    let config = settings();
    let Some(mut query) = notifications_of(notifiable, &config) else {
        return Ok(Vec::new());
    };
    if unread_only {
        query = query.filter(col("read_at").is_null());
    }
    query
        .order_by(col("created_at").desc())
        .order_by(col("id").desc())
        .limit(limit.max(1))
        .get()
        .await
}

/// The stored key `public_id` names, bound for the primary key column, or `None` when it can't
/// name a row at all, such as text for an integer key.
fn primary_key(public_id: &str, kind: KeyType) -> Option<Key> {
    match kind {
        KeyType::Id => public_id.parse().ok().map(Key::Int),
        KeyType::Uuid | KeyType::Ulid => Some(Key::Text(public_id.to_owned())),
    }
}

/// Mark one of the recipient's notifications as read and fire
/// [`NotificationRead`](crate::NotificationRead).
///
/// Scoped to the recipient, so a public id from somebody else's inbox reads as unknown. Returns
/// false for an unknown id and for one already read: nothing changed, so nothing is announced.
///
/// # Errors
///
/// Fails when a query fails or the event can't be dispatched.
pub async fn mark_notification_as_read(
    notifiable: &dyn Notifiable,
    public_id: &str,
) -> laravel::Result<bool> {
    let config = settings();
    let Some(query) = notifications_of(notifiable, &config) else {
        return Ok(false);
    };
    let Some(id) = primary_key(public_id, config.keys.primary) else {
        return Ok(false);
    };
    // The update itself checks that the row is still unread, so two tabs reading at once announce
    // the read once.
    let moved = query
        .filter(id.names("id", config.keys.primary))
        .filter(col("read_at").is_null())
        .update(Values::new().set("read_at", laravel::now()))
        .await?;
    if moved == 0 {
        return Ok(false);
    }
    let unread = count_unread_notifications(notifiable).await?;
    NotificationRead::new(notifiable, Some(id.to_string()), unread)
        .dispatch()
        .await?;
    Ok(true)
}

/// Mark every unread notification of the recipient as read in one update, and fire
/// [`NotificationRead`](crate::NotificationRead) without a public id when anything changed.
/// Returns how many rows changed.
///
/// # Errors
///
/// Fails when a query fails or the event can't be dispatched.
pub async fn mark_all_notifications_as_read(notifiable: &dyn Notifiable) -> laravel::Result<u64> {
    let config = settings();
    let Some(query) = notifications_of(notifiable, &config) else {
        return Ok(0);
    };
    let moved = query
        .filter(col("read_at").is_null())
        .update(Values::new().set("read_at", laravel::now()))
        .await?;
    if moved > 0 {
        let unread = count_unread_notifications(notifiable).await?;
        NotificationRead::new(notifiable, None, unread)
            .dispatch()
            .await?;
    }
    Ok(moved)
}

/// What a preference is stored against: one notification type, or a whole group.
#[derive(Clone, Copy, Debug)]
pub enum PreferenceTarget<'a> {
    Type(&'a dyn NotificationType),
    Group(&'a dyn NotificationGroup),
}

impl PreferenceTarget<'_> {
    /// The value of the `type` column: a type key, or a prefixed group key.
    #[must_use]
    pub fn key(self) -> String {
        match self {
            Self::Type(notification_type) => notification_type.value().to_owned(),
            Self::Group(group) => group_key(group),
        }
    }
}

/// Store what the recipient said about one channel of a type or group. `None` deletes the row,
/// which puts the channel back to "undecided": the type's default, or the group's row for a type
/// row.
///
/// # Errors
///
/// Fails for a channel the recipient can't configure, a preference the channel doesn't accept, a
/// recipient without a key, or a failed query.
pub async fn update_notification_preference(
    notifiable: &dyn Notifiable,
    target: PreferenceTarget<'_>,
    channel: &dyn Channel,
    preference: Option<ChannelPreference>,
) -> laravel::Result<()> {
    if !channel.user_configurable() {
        return Err(NotificationDeliveryError::NotConfigurable {
            channel: channel.value().to_owned(),
        }
        .into());
    }
    if let Some(preference) = preference
        && !preference.is_accepted_by(channel)
    {
        let accepted = ChannelPreference::accepted_by(channel)
            .iter()
            .map(|accepted| accepted.value())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(NotificationDeliveryError::PreferenceNotAccepted {
            channel: channel.value().to_owned(),
            accepted,
            preference: preference.value(),
        }
        .into());
    }
    let Some((morph_type, key)) = morph_of(notifiable) else {
        return Err(NotificationDeliveryError::UnsavedNotifiable.into());
    };

    let config = settings();
    let Some(preference) = preference else {
        db::table(config.tables.preferences.as_str())
            .filter(col("notifiable_type").eq(morph_type))
            .filter(key.names(
                &config.columns.notifiable_morph_key,
                config.keys.notifiable_morph,
            ))
            .filter(col("type").eq(target.key()))
            .filter(col("channel").eq(channel.value()))
            .delete()
            .await?;
        preferences::forget(notifiable);
        return Ok(());
    };

    // Both columns on every write: the row is one answer, so stepping back from "always" has to
    // clear the bypass rather than leave it behind.
    let bypass = preference.bypasses_suppression().then_some(true);
    // One statement on the table's unique index, so two tabs saving the same switch at once both
    // succeed and the later one wins.
    let mut row = morph_values(morph_type.clone(), &key, &config)
        .set("type", target.key())
        .set("channel", channel.value())
        .set("enabled", preference.delivers())
        .set("bypass_suppression", bypass);
    if let Some(id) = Key::generate(config.keys.primary) {
        row = row.set("id", id.bind(config.keys.primary));
    }
    db::table(config.tables.preferences.as_str())
        .upsert(
            timestamped(row),
            [
                "notifiable_type",
                config.columns.notifiable_morph_key.as_str(),
                "type",
                "channel",
            ],
            ["enabled", "bypass_suppression", "updated_at"],
        )
        .await?;
    // The answer just stored replaces one from before Laravel for Rust 0.4, whose uppercase ULID
    // the index takes for another recipient. Where the database ignores case the upsert already
    // found that row, and the second comparison keeps it.
    if config.keys.notifiable_morph == KeyType::Ulid
        && let Some(uppercase) = key.uppercase_ulid()
    {
        let morph_key = config.columns.notifiable_morph_key.as_str();
        db::table(config.tables.preferences.as_str())
            .filter(col("notifiable_type").eq(morph_type))
            .filter(col(morph_key).eq(uppercase))
            .filter(col(morph_key).ne(key.bind(KeyType::Ulid)))
            .filter(col("type").eq(target.key()))
            .filter(col("channel").eq(channel.value()))
            .delete()
            .await?;
    }
    preferences::forget(notifiable);
    Ok(())
}

/// One cell of a settings grid: a type and a channel, what the recipient gets there, and whether
/// they may change it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreferenceRow {
    #[serde(rename = "type")]
    pub notification_type: String,
    pub group: Option<String>,
    pub channel: String,
    pub preference: ChannelPreference,
    pub locked: bool,
    pub configurable: bool,
    pub quietable: bool,
    pub source: PreferenceSource,
}

/// Every registered type crossed with every channel it knows that this recipient can receive on:
/// the rows a settings page renders.
///
/// A locked channel is listed, so the page can show it as always on, but reports `configurable`
/// false and `source` default: nothing stored can change it. A channel the recipient has no route
/// for is left out rather than offered as a switch that does nothing.
///
/// # Errors
///
/// Fails when the preference query fails.
pub async fn list_notification_preferences(
    notifiable: &dyn Notifiable,
) -> laravel::Result<Vec<PreferenceRow>> {
    preferences::cached(async {
        let mut rows = Vec::new();
        for notification_type in registry::types() {
            let definition = notification_type.definition();
            let group = notification_type
                .group()
                .map(|group| group.value().to_owned());
            for channel in definition.channels() {
                if !channel.is_available_for(notifiable) {
                    continue;
                }
                let locked = definition.is_locked(channel);
                let (stored, source) = if locked {
                    (None, PreferenceSource::Default)
                } else {
                    (
                        preferences::preference(notifiable, notification_type, channel).await?,
                        preferences::source(notifiable, notification_type, channel).await?,
                    )
                };
                rows.push(PreferenceRow {
                    notification_type: notification_type.value().to_owned(),
                    group: group.clone(),
                    channel: channel.value().to_owned(),
                    preference: stored.unwrap_or_else(|| definition.default_preference(channel)),
                    locked,
                    configurable: !locked && channel.user_configurable(),
                    quietable: channel.is_quietable(),
                    source,
                });
            }
        }
        Ok(rows)
    })
    .await
}
