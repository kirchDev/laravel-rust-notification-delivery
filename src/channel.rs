use std::any::Any;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::notifiable::Notifiable;

/// A delivery channel.
///
/// A trait rather than an enum the package owns: an enum here would be closed, and no
/// application could add push, SMS or a channel some third party ships next year. The package
/// contributes [`CoreChannel`]; an application contributes its own enum and lists it in
/// [`NotificationDeliveryConfig::channels`](crate::NotificationDeliveryConfig::channels).
///
/// Two channels are the same channel when they are the same type and have the same
/// [`value`](Self::value), so an application's channel never collides with a core one by
/// accident.
pub trait Channel: Any + fmt::Debug + Send + Sync {
    /// The stable string the channel is stored under, such as `mail`.
    fn value(&self) -> &'static str;

    /// Whether a recipient may switch this channel off. False for the inbox: a notification store
    /// that can be switched off is not a store.
    fn user_configurable(&self) -> bool;

    /// Whether the [`SuppressionPolicy`](crate::SuppressionPolicy) (gate 4) applies. True for
    /// channels that interrupt out of band, such as mail and push. False for `live`, where the
    /// open tab is the whole point.
    fn is_quietable(&self) -> bool;

    /// Whether this recipient can receive on this channel at all.
    ///
    /// Delivery quietly skips a channel the recipient has no route for, which is fine for
    /// delivery and wrong for a settings page: it would offer a push switch to somebody with no
    /// device registered. Downcast the recipient through [`Any`] to read your own model.
    fn is_available_for(&self, notifiable: &dyn Notifiable) -> bool;

    /// Column order in a settings UI. Lower sorts first.
    fn sort_order(&self) -> i32;
}

/// Whether `a` and `b` are the same channel: the same type with the same value.
#[must_use]
pub fn same_channel(a: &dyn Channel, b: &dyn Channel) -> bool {
    (a as &dyn Any).type_id() == (b as &dyn Any).type_id() && a.value() == b.value()
}

/// The three channels the package ships.
///
/// Push and SMS are deliberately absent. Dedicated channel crates ship the delivery, the
/// subscription storage and the cleanup of expired endpoints; a second copy here would be worse
/// and permanent. An application wires one in with its own enum, which is why [`Channel`] is a
/// trait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CoreChannel {
    /// Writes the row and fires [`NotificationBroadcasted`](crate::NotificationBroadcasted). The
    /// truth.
    Inbox,
    /// The toast in an open tab: sets `announce` on the broadcast payload.
    Live,
    /// Laravel for Rust's mail channel.
    Mail,
}

impl CoreChannel {
    /// Every core channel, in UI order.
    pub const ALL: &'static [&'static dyn Channel] = &[&Self::Inbox, &Self::Live, &Self::Mail];
}

impl Channel for CoreChannel {
    fn value(&self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Live => "live",
            Self::Mail => "mail",
        }
    }

    /// The inbox is never configurable: the notification a recipient switched the store off for
    /// is the one they come looking for later.
    fn user_configurable(&self) -> bool {
        !matches!(self, Self::Inbox)
    }

    /// `live` is not quietable, and that is the subtle one. The broadcast carries a data sync
    /// (counter and list, which must always run or the bell shows stale numbers until the next
    /// reload) and an interruption (the toast). Only the second is a delivery anyone would want
    /// to hold back, and holding it back for a tab that is open right now means nothing: they
    /// are already looking. Push, which interrupts through the OS, is quietable for exactly the
    /// reason `live` is not.
    fn is_quietable(&self) -> bool {
        matches!(self, Self::Mail)
    }

    /// Mail needs an address. A recipient without one, such as an invitation's on-demand route
    /// that only lives in the inbox, would otherwise get a mail switch that does nothing.
    fn is_available_for(&self, notifiable: &dyn Notifiable) -> bool {
        match self {
            Self::Inbox | Self::Live => true,
            Self::Mail => notifiable
                .mail_address()
                .is_some_and(|address| !address.email().trim().is_empty()),
        }
    }

    fn sort_order(&self) -> i32 {
        match self {
            Self::Inbox => 0,
            Self::Live => 10,
            Self::Mail => 20,
        }
    }
}

/// What a recipient can say about one channel: the four answers a settings page offers.
///
/// Which of them a channel accepts follows from whether gate 4 applies to it. A quietable channel
/// has three: off, "when I'm away" (the suppression policy decides) and "always" (the policy is
/// skipped). A channel that is never quiet has nothing for a policy to decide, so it has two: off
/// and on.
///
/// Stored as two columns rather than one, so the row that answers `enabled` goes on answering it
/// for every reader that predates the bypass: `enabled` is off-or-not, and `bypass_suppression`
/// is true only for [`Always`](Self::Always) and null otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelPreference {
    Off,
    /// A channel that is never quiet, switched on.
    On,
    /// A quietable channel, delivered subject to the suppression policy.
    WhenAway,
    /// A quietable channel, delivered without asking the suppression policy at all.
    Always,
}

impl ChannelPreference {
    /// Read a stored row back as the preference it expresses on this channel.
    #[must_use]
    pub fn from_stored(
        enabled: bool,
        bypass_suppression: Option<bool>,
        channel: &dyn Channel,
    ) -> Self {
        if !enabled {
            return Self::Off;
        }
        if !channel.is_quietable() {
            return Self::On;
        }
        if bypass_suppression == Some(true) {
            Self::Always
        } else {
            Self::WhenAway
        }
    }

    /// The preferences this channel can express, in the order a form offers them.
    #[must_use]
    pub fn accepted_by(channel: &dyn Channel) -> &'static [Self] {
        if channel.is_quietable() {
            &[Self::Off, Self::WhenAway, Self::Always]
        } else {
            &[Self::Off, Self::On]
        }
    }

    #[must_use]
    pub fn is_accepted_by(self, channel: &dyn Channel) -> bool {
        Self::accepted_by(channel).contains(&self)
    }

    #[must_use]
    pub const fn delivers(self) -> bool {
        !matches!(self, Self::Off)
    }

    #[must_use]
    pub const fn bypasses_suppression(self) -> bool {
        matches!(self, Self::Always)
    }

    /// The stored string, such as `when_away`.
    #[must_use]
    pub const fn value(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::WhenAway => "when_away",
            Self::Always => "always",
        }
    }
}

impl fmt::Display for ChannelPreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.value())
    }
}

impl FromStr for ChannelPreference {
    type Err = String;

    /// Parse a value a settings form sent, such as `when_away`.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "on" => Ok(Self::On),
            "when_away" => Ok(Self::WhenAway),
            "always" => Ok(Self::Always),
            other => Err(format!(
                "expected `off`, `on`, `when_away` or `always`, found `{other}`"
            )),
        }
    }
}
