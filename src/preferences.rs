use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use laravel::db::{self, FromRow, Row, col};
use laravel::http::{Next, Request, Response, middleware};
use laravel::time::Timestamp;

use crate::channel::{Channel, ChannelPreference};
use crate::config::settings;
use crate::key::Key;
use crate::notifiable::{Notifiable, morph_of};
use crate::types::{NotificationType, group_key};

/// Which tier answered a preference lookup.
///
/// A settings page needs this, not just the value: a switch showing "on" because the recipient
/// said so and one showing "on" because nobody has said anything look identical, and only the
/// second silently follows the type's default when that changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferenceSource {
    /// A row stored for this notification type.
    Type,
    /// A row stored for the type's group.
    Group,
    /// Nothing stored: the type's own default.
    Default,
}

impl PreferenceSource {
    /// The stored string, such as `group`.
    #[must_use]
    pub const fn value(self) -> &'static str {
        match self {
            Self::Type => "type",
            Self::Group => "group",
            Self::Default => "default",
        }
    }
}

/// One stored answer: whether the channel is on, and whether it skips the suppression policy.
#[derive(Clone, Copy, Debug)]
struct Stored {
    enabled: bool,
    bypass_suppression: Option<bool>,
}

/// One recipient's stored rows, keyed by `type|channel`.
type Rows = Arc<HashMap<String, Stored>>;

struct Preference {
    key: String,
    notifiable_key: String,
    updated_at: Option<Timestamp>,
    stored: Stored,
}

impl FromRow for Preference {
    fn from_row(row: &Row) -> laravel::Result<Self> {
        let preference: String = row.try_get("type")?;
        let channel: String = row.try_get("channel")?;
        Ok(Self {
            key: format!("{preference}|{channel}"),
            notifiable_key: row
                .try_get::<Key>(settings().columns.notifiable_morph_key.as_str())?
                .to_string(),
            updated_at: row.try_get("updated_at")?,
            stored: Stored {
                enabled: row.try_get("enabled")?,
                bypass_suppression: row.try_get("bypass_suppression")?,
            },
        })
    }
}

tokio::task_local! {
    static CACHE: RefCell<HashMap<String, Rows>>;
}

/// Run `future` with its own preference cache, so every lookup for one recipient is served from a
/// single query: a settings page resolves dozens of type and channel pairs, and a send resolves
/// several in a row.
///
/// The provider's middleware wraps every request in one, and every send through
/// [`to`](crate::to) and every deferred delivery opens one of its own. Outside a cache, every
/// lookup queries the database.
pub async fn cached<F: Future>(future: F) -> F::Output {
    if CACHE.try_with(|_| ()).is_ok() {
        return future.await;
    }
    CACHE.scope(RefCell::default(), future).await
}

/// Gives each request its own preference cache.
/// [`NotificationDeliveryServiceProvider`](crate::NotificationDeliveryServiceProvider) adds it to
/// every route.
#[middleware]
pub async fn cache_per_request(request: Request, next: Next) -> Response {
    cached(next.run(request)).await
}

/// Drop the cached rows for one recipient. Every preference write calls it, so a settings page
/// that saves and re-renders in one request shows what it just stored.
pub fn forget(notifiable: &dyn Notifiable) {
    let identity = identity(notifiable);
    let _ = CACHE.try_with(|cache| cache.borrow_mut().remove(&identity));
}

/// Drop every cached row.
pub fn flush() {
    let _ = CACHE.try_with(|cache| cache.borrow_mut().clear());
}

fn identity(notifiable: &dyn Notifiable) -> String {
    match notifiable.notifiable_key() {
        Some(key) => format!("{}#{key}", notifiable.notifiable_type()),
        None => format!("{}#", notifiable.notifiable_type()),
    }
}

async fn rows_for(notifiable: &dyn Notifiable) -> laravel::Result<Rows> {
    let identity = identity(notifiable);
    if let Ok(Some(rows)) = CACHE.try_with(|cache| cache.borrow().get(&identity).cloned()) {
        return Ok(rows);
    }

    // Nothing was ever stored against a recipient without a key, so there is nothing to load,
    // and no query to waste on finding that out again.
    let rows: Rows = match morph_of(notifiable) {
        None => Arc::default(),
        Some((morph_type, key)) => {
            let config = settings();
            let morph_key = config.columns.notifiable_morph_key.as_str();
            let mut rows = db::table(config.tables.preferences.as_str())
                .select([
                    morph_key,
                    "type",
                    "channel",
                    "enabled",
                    "bypass_suppression",
                    "updated_at",
                ])
                .filter(col("notifiable_type").eq(morph_type))
                .filter(key.names(morph_key, config.keys.notifiable_morph))
                .get::<Preference>()
                .await?;
            // Two rows answer the same question only when one spells the recipient's ULID in
            // uppercase and the other in lowercase. The newer answer comes last and wins; within
            // the same second it is the lowercase one, which is how rows are written today.
            rows.sort_by(|a, b| {
                (&a.updated_at, &a.notifiable_key).cmp(&(&b.updated_at, &b.notifiable_key))
            });
            Arc::new(rows.into_iter().map(|row| (row.key, row.stored)).collect())
        }
    };

    let _ = CACHE.try_with(|cache| cache.borrow_mut().insert(identity, rows.clone()));
    Ok(rows)
}

/// The single stored row that answers for this type and channel, and the tier it came from.
///
/// Resolution is row-wise, never per attribute: the one row that answers whether a channel is on
/// also answers whether it bypasses suppression. A type row set to "when away" therefore puts a
/// channel back under the policy even when its group row says "always": at most one stored row
/// ever answers.
async fn row(
    notifiable: &dyn Notifiable,
    notification_type: &dyn NotificationType,
    channel: &dyn Channel,
) -> laravel::Result<Option<(Stored, PreferenceSource)>> {
    let rows = rows_for(notifiable).await?;
    let value = channel.value();
    if let Some(stored) = rows.get(&format!("{}|{value}", notification_type.value())) {
        return Ok(Some((*stored, PreferenceSource::Type)));
    }
    Ok(notification_type.group().and_then(|group| {
        rows.get(&format!("{}|{value}", group_key(group)))
            .map(|stored| (*stored, PreferenceSource::Group))
    }))
}

/// Gate 3, and the three-tier lookup behind it: a row for the type wins, a row for the type's
/// group answers otherwise, and no row at all is `None`, "undecided".
///
/// Undecided is not off. The caller falls back to the type's own default, which is what makes a
/// newly added type take effect immediately for every existing recipient with no backfill.
///
/// # Errors
///
/// Fails when the query fails.
pub async fn preference(
    notifiable: &dyn Notifiable,
    notification_type: &dyn NotificationType,
    channel: &dyn Channel,
) -> laravel::Result<Option<ChannelPreference>> {
    Ok(row(notifiable, notification_type, channel)
        .await?
        .map(|(stored, _)| {
            ChannelPreference::from_stored(stored.enabled, stored.bypass_suppression, channel)
        }))
}

/// Whether the recipient switched this channel on or off, or `None` when they never said.
///
/// # Errors
///
/// Fails when the query fails.
pub async fn resolve(
    notifiable: &dyn Notifiable,
    notification_type: &dyn NotificationType,
    channel: &dyn Channel,
) -> laravel::Result<Option<bool>> {
    Ok(row(notifiable, notification_type, channel)
        .await?
        .map(|(stored, _)| stored.enabled))
}

/// Which tier answers for this type and channel.
///
/// # Errors
///
/// Fails when the query fails.
pub async fn source(
    notifiable: &dyn Notifiable,
    notification_type: &dyn NotificationType,
    channel: &dyn Channel,
) -> laravel::Result<PreferenceSource> {
    Ok(row(notifiable, notification_type, channel)
        .await?
        .map_or(PreferenceSource::Default, |(_, source)| source))
}
