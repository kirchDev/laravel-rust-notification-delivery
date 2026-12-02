use crate::channel::Channel;
use crate::config::settings;
use crate::decision::{Deferred, DeliveryDecision, SuppressionDecision};
use crate::notifiable::Notifiable;
use crate::preferences;
use crate::suppression::{NeverSuppress, SuppressionPolicy};
use crate::types::NotificationType;

/// Run the gate chain for one notification type to one recipient, channel by channel, in order.
/// Each gate can stop the chain:
///
/// 1. Can this recipient receive on the channel at all?
/// 2. Is the channel locked? Then send, skipping gates 3 and 4.
/// 3. Has the recipient switched it off? No row means undecided, not off.
/// 4. Does the [`SuppressionPolicy`] say this is a bad moment? Skipped for a channel that is never
///    quiet and for one whose resolved preference is [`Always`](crate::ChannelPreference::Always).
///
/// [`to`](crate::to) runs it once per recipient and hands the result to both the inbox and the
/// channel selection; running it twice could disagree with itself between the two, with a policy
/// that reads the clock.
///
/// # Errors
///
/// Fails when a preference query or the suppression policy fails.
pub async fn decide(
    notifiable: &dyn Notifiable,
    notification_type: &dyn NotificationType,
) -> laravel::Result<DeliveryDecision> {
    let definition = notification_type.definition();
    let policy = settings().suppression.policy;
    let policy: &dyn SuppressionPolicy = policy.as_deref().unwrap_or(&NeverSuppress);

    let mut immediate: Vec<&'static dyn Channel> = Vec::new();
    let mut deferred = Vec::new();
    let mut dropped = Vec::new();
    for channel in definition.channels() {
        // Gate 1: the type knows the channel by construction here; what is still open is whether
        // this particular recipient can receive on it at all.
        if !channel.is_available_for(notifiable) {
            dropped.push(channel);
            continue;
        }
        // Gate 2: locked wins over everything after it. This is the inbox: a notification nobody
        // can switch off, because the alternative is losing it.
        if definition.is_locked(channel) {
            immediate.push(channel);
            continue;
        }
        // Gate 3: a stored row answers; no row is undecided and falls back to the type's own
        // default, which is what lets a new type ship without a backfill.
        let preference =
            match preferences::preference(notifiable, notification_type, channel).await? {
                Some(preference) => preference,
                None => definition.default_preference(channel),
            };
        if !preference.delivers() {
            dropped.push(channel);
            continue;
        }
        // Gate 4: only channels that interrupt out of band get asked. `live` never does: the tab
        // being open is the whole point of it. Nor does a channel the recipient (or the type's
        // default) wants always: that is a decision to be interrupted regardless.
        if !channel.is_quietable() || preference.bypasses_suppression() {
            immediate.push(channel);
            continue;
        }
        match policy
            .decide(notifiable, notification_type, channel)
            .await?
        {
            SuppressionDecision::Send => immediate.push(channel),
            SuppressionDecision::Drop => dropped.push(channel),
            SuppressionDecision::Defer(delay_seconds) => deferred.push(Deferred {
                channel,
                delay_seconds,
            }),
        }
    }

    Ok(DeliveryDecision::new(immediate, deferred, dropped))
}

/// Run gates 1 to 3 for a single channel: what the deferred delivery job re-checks when its delay
/// expires.
///
/// Gate 4 is deliberately not asked again. The hold already was the policy's verdict; asking a
/// second time would let a recipient who stays present past the delay be deferred again, and a
/// second deferral has nowhere to go but a discard. What can still have changed, the channel
/// becoming unavailable or the recipient switching it off, is gates 1 to 3.
///
/// # Errors
///
/// Fails when the preference query fails.
pub async fn decide_channel(
    notifiable: &dyn Notifiable,
    notification_type: &dyn NotificationType,
    channel: &dyn Channel,
) -> laravel::Result<SuppressionDecision> {
    let definition = notification_type.definition();
    if !definition.knows(channel) || !channel.is_available_for(notifiable) {
        return Ok(SuppressionDecision::drop());
    }
    if definition.is_locked(channel) {
        return Ok(SuppressionDecision::send());
    }
    let preference = match preferences::preference(notifiable, notification_type, channel).await? {
        Some(preference) => preference,
        None => definition.default_preference(channel),
    };
    Ok(if preference.delivers() {
        SuppressionDecision::send()
    } else {
        SuppressionDecision::drop()
    })
}
