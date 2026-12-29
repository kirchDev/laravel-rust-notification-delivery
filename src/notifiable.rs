use std::any::Any;

use laravel::mail::Address;
use laravel::model::Model;

use crate::key::Key;

/// A recipient: anything a notification is delivered to.
///
/// Rows store the recipient as a morph, its type and key, rather than as a `user_id`: an
/// invitation sent to somebody without an account yet still needs a row, and a `NOT NULL
/// user_id` has none for it. A model implements it with the two helpers below:
///
/// ```ignore
/// use laravel::mail::Address;
/// use laravel_notification_delivery::{Key, Notifiable, model_key, model_type};
///
/// impl Notifiable for User {
///     fn notifiable_type(&self) -> String {
///         model_type::<Self>().to_owned()
///     }
///
///     fn notifiable_key(&self) -> Option<Key> {
///         Some(model_key(self))
///     }
///
///     fn mail_address(&self) -> Option<Address> {
///         Some(Address::new(&self.email).with_name(&self.name))
///     }
/// }
/// ```
pub trait Notifiable: Any + Send + Sync {
    /// The morph type rows store in `notifiable_type`, such as `user`.
    fn notifiable_type(&self) -> String;

    /// The key rows store in the morph key column, or `None` when there is nothing to store
    /// against: an unsaved model, or an on-demand route that only receives mail. `None` means
    /// "nothing to persist", not "key zero", so such a recipient has no inbox and no
    /// preferences.
    fn notifiable_key(&self) -> Option<Key>;

    /// The address [`CoreChannel::Mail`](crate::CoreChannel::Mail) reaches, or `None` when the
    /// recipient has none. A recipient without one is not offered mail in the settings grid and
    /// is never mailed.
    fn mail_address(&self) -> Option<Address> {
        None
    }

    /// The private channels the package's events broadcast on, without the `private-` prefix.
    ///
    /// Defaults to `<notifiable_type>.<key>`, such as `user.1`; the key is left empty for a
    /// recipient without one. Override it to keep a channel the frontend already authorises,
    /// or to reach several. None at all switches the broadcasts off.
    fn receives_broadcast_notifications_on(&self) -> Vec<String> {
        vec![format!(
            "{}.{}",
            self.notifiable_type(),
            self.notifiable_key()
                .map(|key| key.to_string())
                .unwrap_or_default()
        )]
    }
}

/// The morph type of model `M`: the struct's name in snake case unless `#[model(morph = "..")]`
/// sets one.
#[must_use]
pub fn model_type<M: Model>() -> &'static str {
    M::META.morph
}

/// The key of `model`.
#[must_use]
pub fn model_key<M: Model>(model: &M) -> Key
where
    M::Key: Clone + Into<Key>,
{
    M::META.key.get(model).clone().into()
}

/// The morph type and key a recipient's rows are stored under, or `None` without a key.
pub(crate) fn morph_of(notifiable: &dyn Notifiable) -> Option<(String, Key)> {
    notifiable
        .notifiable_key()
        .map(|key| (notifiable.notifiable_type(), key))
}
