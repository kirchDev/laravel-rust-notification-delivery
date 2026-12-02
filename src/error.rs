use laravel::errors::Status;

/// The errors the package's own operations return, each with its HTTP status.
#[derive(Debug, thiserror::Error, Status)]
pub enum NotificationDeliveryError {
    /// A preference was written for a channel a recipient can't configure, such as the inbox.
    #[error("The [{channel}] channel is not user-configurable.")]
    #[status(422)]
    NotConfigurable { channel: String },

    /// A preference the channel can't express, such as `when_away` on a channel that is never
    /// quiet.
    #[error("The [{channel}] channel accepts only [{accepted}], not [{preference}].")]
    #[status(422)]
    PreferenceNotAccepted {
        channel: String,
        accepted: String,
        preference: &'static str,
    },

    /// A preference was written for a recipient without a key, which has nothing to store it
    /// against.
    #[error("Preferences can only be stored for a recipient with a key.")]
    #[status(422)]
    UnsavedNotifiable,

    /// A suppression policy held a channel back for a notification the deferred delivery job
    /// can't rebuild. Found before anything is stored or sent.
    #[error(
        "Notification [{notification}] to [{notifiable}] was deferred, but the pair is not \
         registered in NotificationDeliveryConfig::deferrable."
    )]
    #[status(500)]
    NotDeferrable {
        notification: &'static str,
        notifiable: &'static str,
    },

    /// A table or column name in [`NotificationDeliveryConfig`](crate::NotificationDeliveryConfig)
    /// can't be used. Found at boot.
    #[error("NotificationDeliveryConfig::{setting} is invalid: {reason}")]
    #[status(500)]
    InvalidConfig {
        setting: &'static str,
        reason: String,
    },
}
