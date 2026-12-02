use crate::config::settings;
use crate::decision::DeliveryDecision;
use crate::events::NotificationBroadcasted;
use crate::key::Key;
use crate::models::{insert, json, morph_values};
use crate::notifiable::{Notifiable, morph_of};
use crate::payload::PayloadData;
use crate::types::NotificationType;

/// The inbox: writes the stored notification and fires the broadcast.
///
/// This is the one channel that must never be skipped, which is why
/// [`CoreChannel::Inbox`](crate::CoreChannel::Inbox) is not user-configurable and is expected to
/// sit in a type's `locked` list. Everything else is a copy of what lives here.
///
/// Returns the stored row's key, or `None` for a recipient without a key: an on-demand route or
/// an unsaved model is deliverable by mail, not storable.
pub(crate) async fn store(
    notifiable: &dyn Notifiable,
    notification_type: &dyn NotificationType,
    payload: &PayloadData,
    decision: &DeliveryDecision,
) -> laravel::Result<Option<Key>> {
    let Some((morph_type, key)) = morph_of(notifiable) else {
        return Ok(None);
    };
    let config = settings();
    let row = morph_values(morph_type, &key, &config)
        .set("type", notification_type.value())
        .set("payload", json(payload));
    let id = insert(&config.tables.notifications, row, &config).await?;

    if notification_type.definition().broadcast {
        NotificationBroadcasted::new(
            notifiable,
            payload.for_delivery(id.to_string(), decision.announces()),
        )
        .dispatch()
        .await?;
    }
    Ok(Some(id))
}
