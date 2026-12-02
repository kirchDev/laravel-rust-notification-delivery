use crate::channel::{Channel, CoreChannel};
use crate::types::contains;

/// What gate 4 decided for one channel: deliver now, drop it, or hold it back.
///
/// "Hold it back" can't be expressed in the channel selection, which runs once and synchronously.
/// A deferred channel is therefore left out of it, and a job takes its place that re-checks when
/// the delay expires and either delivers or discards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuppressionDecision {
    Send,
    Drop,
    /// Hold the channel back for this many seconds. Build it with
    /// [`SuppressionDecision::defer`].
    Defer(u64),
}

impl SuppressionDecision {
    #[must_use]
    pub const fn send() -> Self {
        Self::Send
    }

    #[must_use]
    pub const fn drop() -> Self {
        Self::Drop
    }

    /// Hold the channel back for `seconds`. A delay of zero or less is a send: holding something
    /// back for no time at all only buys a queue round-trip and a second chance to lose the
    /// notification.
    #[must_use]
    pub const fn defer(seconds: i64) -> Self {
        if seconds > 0 {
            Self::Defer(seconds.unsigned_abs())
        } else {
            Self::Send
        }
    }

    #[must_use]
    pub const fn is_send(self) -> bool {
        matches!(self, Self::Send)
    }

    #[must_use]
    pub const fn is_drop(self) -> bool {
        matches!(self, Self::Drop)
    }

    #[must_use]
    pub const fn is_defer(self) -> bool {
        matches!(self, Self::Defer(_))
    }

    /// How long a deferred channel is held back, in seconds; zero for any other verdict.
    #[must_use]
    pub const fn delay_seconds(self) -> u64 {
        match self {
            Self::Defer(seconds) => seconds,
            _ => 0,
        }
    }
}

/// One channel held back, and for how long.
#[derive(Clone, Copy, Debug)]
pub struct Deferred {
    pub channel: &'static dyn Channel,
    pub delay_seconds: u64,
}

/// What the gate chain decided for one notification to one recipient: which channels deliver
/// now, which are held back and for how long, and which were dropped.
///
/// Computed once per recipient and read twice: the inbox asks whether `live` survived, so it can
/// set `announce` on the payload it broadcasts, and the channel selection takes the immediate
/// list.
#[derive(Clone, Debug, Default)]
pub struct DeliveryDecision {
    immediate: Vec<&'static dyn Channel>,
    deferred: Vec<Deferred>,
    dropped: Vec<&'static dyn Channel>,
}

impl DeliveryDecision {
    #[must_use]
    pub const fn new(
        immediate: Vec<&'static dyn Channel>,
        deferred: Vec<Deferred>,
        dropped: Vec<&'static dyn Channel>,
    ) -> Self {
        Self {
            immediate,
            deferred,
            dropped,
        }
    }

    #[must_use]
    pub fn immediate(&self) -> &[&'static dyn Channel] {
        &self.immediate
    }

    #[must_use]
    pub fn deferred(&self) -> &[Deferred] {
        &self.deferred
    }

    #[must_use]
    pub fn dropped(&self) -> &[&'static dyn Channel] {
        &self.dropped
    }

    /// The values of the channels that deliver now, such as `["inbox", "live", "mail"]`.
    #[must_use]
    pub fn values(&self) -> Vec<&'static str> {
        self.immediate
            .iter()
            .map(|channel| channel.value())
            .collect()
    }

    /// Whether `channel` delivers now.
    #[must_use]
    pub fn delivers(&self, channel: &dyn Channel) -> bool {
        contains(&self.immediate, channel)
    }

    /// Whether this delivery should interrupt: the toast in an open tab, as opposed to the bell
    /// counter quietly moving. The data sync happens either way; only the interruption is a
    /// delivery anybody would want to switch off.
    #[must_use]
    pub fn announces(&self) -> bool {
        self.delivers(&CoreChannel::Live)
    }
}
