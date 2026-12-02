use std::any::Any;
use std::fmt;

use crate::channel::{Channel, ChannelPreference, same_channel};

/// The prefix that turns a group into a preference key. One prefix, not a second schema: the
/// `type` column carries either a type key or a prefixed group key.
pub const GROUP_PREFIX: &str = "group:";

/// A coarse bucket a notification type belongs to, such as "organisation", "billing" or
/// "security".
///
/// It exists for the middle tier of preference resolution: a recipient who switches mail off for
/// a whole group needs a key to store that against, and `group:<value>` is that key. The package
/// needs nothing else from a group; an application's own enum brings labels, icons and ordering.
pub trait NotificationGroup: Any + fmt::Debug + Send + Sync {
    /// The stable string the group is stored under.
    fn value(&self) -> &'static str;
}

/// A notification type: a stable string key, its group, and its channel definition.
///
/// Rows store the key, never a struct name: structs move, and moved structs leave historical rows
/// pointing nowhere. `organisation.member.invited` survives every rename of the code that sends
/// it.
///
/// Implement it on an enum, with `definition` as one `match` so a forgotten case fails to compile
/// instead of silently yielding no channels:
///
/// ```ignore
/// impl NotificationType for OrganisationNotification {
///     fn value(&self) -> &'static str {
///         match self {
///             Self::MemberInvited => "organisation.member.invited",
///         }
///     }
///
///     fn group(&self) -> Option<&'static dyn NotificationGroup> {
///         Some(&Group::Organisation)
///     }
///
///     fn definition(&self) -> NotificationDefinition {
///         match self {
///             Self::MemberInvited => NotificationDefinition::new()
///                 .default([&CoreChannel::Live, &CoreChannel::Mail])
///                 .locked([&CoreChannel::Inbox]),
///         }
///     }
/// }
/// ```
pub trait NotificationType: Any + fmt::Debug + Send + Sync {
    /// The key rows are stored and configured under.
    fn value(&self) -> &'static str;

    /// The group this type belongs to, or `None` when the application does not group. Return the
    /// same group for every case of one enum: one enum per group is what makes a group-level
    /// settings row meaningful.
    fn group(&self) -> Option<&'static dyn NotificationGroup>;

    /// Which channels this type knows, which are on by default, and which can't be switched off.
    fn definition(&self) -> NotificationDefinition;
}

/// The preference key of a group: the middle resolution tier.
#[must_use]
pub fn group_key(group: &dyn NotificationGroup) -> String {
    format!("{GROUP_PREFIX}{}", group.value())
}

/// What a notification type says about its channels.
#[derive(Clone, Debug)]
pub struct NotificationDefinition {
    /// On unless the recipient says otherwise.
    pub default: Vec<&'static dyn Channel>,
    /// Always on; gates 3 and 4 are skipped for these.
    pub locked: Vec<&'static dyn Channel>,
    /// Which channels this type offers beyond its locked and always ones. `None` means "the
    /// defaults", the usual case. Name it explicitly to offer a channel that is off by default but
    /// can be switched on; it then replaces the defaults as the list of known channels, so repeat
    /// them. Locked channels are always known, listed here or not: a list that could omit one would
    /// drop the notification it exists to guarantee.
    pub available: Option<Vec<&'static dyn Channel>>,
    /// False switches the [`NotificationBroadcasted`](crate::NotificationBroadcasted) fan-out off,
    /// for a bulk send that must not produce ten thousand WebSocket events. A property of the
    /// type, never of a recipient's preference.
    pub broadcast: bool,
    /// On, and past the suppression policy, unless the recipient says otherwise: the default
    /// [`ChannelPreference::Always`] for a security alert that should not wait until the
    /// recipient is away. Unlike `locked`, a stored type or group row still wins. Known whether or
    /// not `available` repeats it. On a channel that is never quiet it is plain `default`.
    pub always: Vec<&'static dyn Channel>,
}

impl Default for NotificationDefinition {
    fn default() -> Self {
        Self::new()
    }
}

impl NotificationDefinition {
    /// A definition that knows no channels and broadcasts.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            default: Vec::new(),
            locked: Vec::new(),
            available: None,
            broadcast: true,
            always: Vec::new(),
        }
    }

    #[must_use]
    pub fn default(mut self, channels: impl IntoIterator<Item = &'static dyn Channel>) -> Self {
        self.default = channels.into_iter().collect();
        self
    }

    #[must_use]
    pub fn locked(mut self, channels: impl IntoIterator<Item = &'static dyn Channel>) -> Self {
        self.locked = channels.into_iter().collect();
        self
    }

    #[must_use]
    pub fn available(mut self, channels: impl IntoIterator<Item = &'static dyn Channel>) -> Self {
        self.available = Some(channels.into_iter().collect());
        self
    }

    #[must_use]
    pub fn always(mut self, channels: impl IntoIterator<Item = &'static dyn Channel>) -> Self {
        self.always = channels.into_iter().collect();
        self
    }

    #[must_use]
    pub const fn broadcast(mut self, broadcast: bool) -> Self {
        self.broadcast = broadcast;
        self
    }

    /// Every channel this type knows, once each, in UI order.
    #[must_use]
    pub fn channels(&self) -> Vec<&'static dyn Channel> {
        let mut channels: Vec<&'static dyn Channel> = Vec::new();
        let listed = self
            .locked
            .iter()
            .chain(&self.always)
            .chain(self.available.as_ref().unwrap_or(&self.default));
        for &channel in listed {
            if !contains(&channels, channel) {
                channels.push(channel);
            }
        }
        // A stable sort, so channels sharing a sort order keep the order they were listed in.
        channels.sort_by_key(|channel| channel.sort_order());
        channels
    }

    #[must_use]
    pub fn knows(&self, channel: &dyn Channel) -> bool {
        contains(&self.channels(), channel)
    }

    #[must_use]
    pub fn is_locked(&self, channel: &dyn Channel) -> bool {
        contains(&self.locked, channel)
    }

    /// Whether the channel is on for a recipient who has expressed no preference. A locked or an
    /// always channel is on by definition, whether or not it is also listed as a default.
    #[must_use]
    pub fn is_default(&self, channel: &dyn Channel) -> bool {
        self.is_locked(channel)
            || contains(&self.always, channel)
            || contains(&self.default, channel)
    }

    /// What a recipient who has expressed no preference gets on this channel.
    ///
    /// A locked channel skips gate 4 as well as gate 3, so on a quietable channel it reads as
    /// [`ChannelPreference::Always`].
    #[must_use]
    pub fn default_preference(&self, channel: &dyn Channel) -> ChannelPreference {
        if !self.is_default(channel) {
            return ChannelPreference::Off;
        }
        if !channel.is_quietable() {
            return ChannelPreference::On;
        }
        if self.is_locked(channel) || contains(&self.always, channel) {
            ChannelPreference::Always
        } else {
            ChannelPreference::WhenAway
        }
    }
}

pub(crate) fn contains(haystack: &[&'static dyn Channel], needle: &dyn Channel) -> bool {
    haystack
        .iter()
        .any(|channel| same_channel(*channel, needle))
}
