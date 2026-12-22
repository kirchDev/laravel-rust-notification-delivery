use std::collections::HashMap;

use laravel::notification::{Notifiables, Notification};
use laravel::time::Moment;

use crate::channel::{Channel, CoreChannel};
use crate::decision::DeliveryDecision;
use crate::deferred;
use crate::inbox;
use crate::notifiable::Notifiable;
use crate::payload::PayloadData;
use crate::preferences::cached;
use crate::resolver;
use crate::types::NotificationType;

/// A notification that carries a type key and a payload, and lets the gate chain pick its
/// channels.
///
/// It stays an ordinary Laravel for Rust notification: its `#[notification]` impl keeps its `mail`
/// method and friends. All this adds is who decides which of them run. Its `channels` method asks
/// [`delivers`] instead of deciding itself:
///
/// ```ignore
/// #[notification]
/// impl MemberInvited {
///     fn mail(&self, user: &User) -> impl Mailable { /* ... */ }
///
///     fn channels(&self, user: &User, channels: &mut Selected<Self, User>) {
///         if laravel_notification_delivery::delivers(user, &CoreChannel::Mail) {
///             channels.add(Mail);
///         }
///     }
/// }
///
/// impl TypedNotification for MemberInvited {
///     fn notification_type(&self) -> &'static dyn NotificationType {
///         &OrganisationNotification::MemberInvited
///     }
///
///     fn payload(&self, _: &dyn Notifiable) -> PayloadData {
///         PayloadData::new("notifications.member_invited")
///     }
/// }
/// ```
pub trait TypedNotification: Send + Sync + 'static {
    /// The stable key this notification is stored and configured under.
    fn notification_type(&self) -> &'static dyn NotificationType;

    /// What the inbox stores and the frontend renders: a translation key, its arguments, and any
    /// actions. Not a rendered string: the inbox translates client-side so a language switch
    /// takes effect without a reload, while mail translates server-side in the recipient's
    /// locale.
    fn payload(&self, notifiable: &dyn Notifiable) -> PayloadData;
}

tokio::task_local! {
    /// The gate chain's verdict for each recipient of the send in progress, keyed by the
    /// recipient's address. `channels` runs synchronously inside the send and can't query, so the
    /// verdict is computed before and read back here.
    static DECISIONS: HashMap<usize, DeliveryDecision>;
}

fn address<N: ?Sized>(notifiable: &N) -> usize {
    std::ptr::from_ref(notifiable).cast::<()>() as usize
}

/// Whether `channel` survived the gate chain for this recipient of the send in progress.
///
/// Call it from a notification's `channels` method. Outside a send through [`to`] there is no
/// verdict to read, and it answers `false`: a notification sent straight through
/// `laravel::notification` would otherwise skip the recipient's preferences.
#[must_use]
pub fn delivers<N: ?Sized>(notifiable: &N, channel: &dyn Channel) -> bool {
    decision(notifiable).is_some_and(|decision| decision.delivers(channel))
}

/// The gate chain's whole verdict for this recipient of the send in progress, or `None` outside a
/// send through [`to`].
#[must_use]
pub fn decision<N: ?Sized>(notifiable: &N) -> Option<DeliveryDecision> {
    DECISIONS
        .try_with(|decisions| decisions.get(&address(notifiable)).cloned())
        .ok()
        .flatten()
}

/// Start a notification to one or many recipients: `&user`, `&users` or a slice.
///
/// ```ignore
/// laravel_notification_delivery::to(&user).send(MemberInvited { organisation }).await?;
/// ```
pub fn to<'a, N: Notifiable>(notifiables: impl Notifiables<'a, N>) -> PendingDelivery<'a, N> {
    PendingDelivery {
        notifiables: notifiables.into_notifiables(),
    }
}

/// The recipients of a notification that is waiting to be sent. Start one with [`to`].
#[must_use = "a notification is delivered only by `send` or `queue`"]
pub struct PendingDelivery<'a, N> {
    notifiables: Vec<&'a N>,
}

impl<'a, N: Notifiable> PendingDelivery<'a, N> {
    /// Run the gate chain for each recipient, store the inbox row and fire its broadcast, hold
    /// back what the suppression policy deferred, and send the rest now.
    ///
    /// # Errors
    ///
    /// Fails when a query fails, the suppression policy fails, a deferred channel's notification
    /// is not registered in [`Deferrable`](crate::Deferrable), or Laravel for Rust's send fails.
    pub async fn send<T>(self, notification: T) -> laravel::Result<()>
    where
        T: TypedNotification + Notification<N>,
    {
        let notifiables = self.notifiables;
        let decisions = prepare(&notifiables, &notification).await?;
        DECISIONS
            .scope(
                decisions,
                laravel::notification::to(notifiables)
                    .send(notification)
                    .into_future(),
            )
            .await
    }

    /// Like [`send`](Self::send), but queue the Laravel for Rust channels for a worker. The gate
    /// chain, the inbox row and the broadcast still happen now: the inbox is the record of the
    /// notification and must not wait for a worker.
    pub fn queue<T>(self, notification: T) -> PendingQueuedDelivery<'a, N, T>
    where
        T: TypedNotification + Notification<N>,
    {
        PendingQueuedDelivery {
            notifiables: self.notifiables,
            notification,
            connection: None,
            queue: None,
            delay: None,
        }
    }
}

/// A notification whose Laravel for Rust channels are queued when you await it. Start one with
/// [`PendingDelivery::queue`].
#[must_use = "a notification is delivered only when awaited"]
pub struct PendingQueuedDelivery<'a, N, T> {
    notifiables: Vec<&'a N>,
    notification: T,
    connection: Option<String>,
    queue: Option<String>,
    delay: Option<Moment>,
}

impl<N: Notifiable, T: TypedNotification + Notification<N>> PendingQueuedDelivery<'_, N, T> {
    /// Queue the channel jobs on this connection.
    pub fn on_connection(mut self, connection: impl Into<String>) -> Self {
        self.connection = Some(connection.into());
        self
    }

    /// Queue the channel jobs on this queue.
    pub fn on_queue(mut self, queue: impl Into<String>) -> Self {
        self.queue = Some(queue.into());
        self
    }

    /// Delay the channel jobs. The inbox row is written now either way.
    pub fn delay(mut self, delay: impl Into<Moment>) -> Self {
        self.delay = Some(delay.into());
        self
    }

    /// Run the gate chain, store the inbox row, and queue the rest.
    ///
    /// # Errors
    ///
    /// Fails as [`PendingDelivery::send`] does, or when queueing fails.
    pub async fn dispatch(self) -> laravel::Result<()> {
        let Self {
            notifiables,
            notification,
            connection,
            queue,
            delay,
        } = self;
        let decisions = prepare(&notifiables, &notification).await?;
        let mut pending = laravel::notification::to(notifiables).queue(notification);
        if let Some(connection) = connection {
            pending = pending.on_connection(connection);
        }
        if let Some(queue) = queue {
            pending = pending.on_queue(queue);
        }
        if let Some(delay) = delay {
            pending = pending.delay(delay);
        }
        DECISIONS.scope(decisions, pending.into_future()).await
    }
}

impl<'a, N: Notifiable, T: TypedNotification + Notification<N>> IntoFuture
    for PendingQueuedDelivery<'a, N, T>
{
    type Output = laravel::Result<()>;
    type IntoFuture = crate::suppression::BoxFuture<'a, laravel::Result<()>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.dispatch())
    }
}

/// Decide for every recipient, then act on the decisions: the inbox row and its broadcast first,
/// then the deferred jobs. Nothing is stored or scheduled until every recipient is decided and
/// every deferral is known to be deliverable later, so a configuration error never leaves half a
/// send behind.
async fn prepare<N, T>(
    notifiables: &[&N],
    notification: &T,
) -> laravel::Result<HashMap<usize, DeliveryDecision>>
where
    N: Notifiable,
    T: TypedNotification + Notification<N>,
{
    cached(async {
        let notification_type = notification.notification_type();
        let mut decided = Vec::with_capacity(notifiables.len());
        for notifiable in notifiables {
            let decision = resolver::decide(*notifiable, notification_type).await?;
            decided.push((*notifiable, decision));
        }

        let deferrals = if decided
            .iter()
            .any(|(_, decision)| !decision.deferred().is_empty())
        {
            Some(deferred::entry_for::<T, N>()?)
        } else {
            None
        };

        let mut decisions = HashMap::with_capacity(decided.len());
        for (notifiable, decision) in decided {
            if decision.delivers(&CoreChannel::Inbox) {
                let payload = notification.payload(notifiable);
                inbox::store(notifiable, notification_type, &payload, &decision).await?;
            }
            if let Some(entry) = deferrals {
                for held in decision.deferred() {
                    deferred::schedule(entry, notification, notifiable, held).await?;
                }
            }
            decisions.insert(address(notifiable), decision);
        }
        Ok(decisions)
    })
    .await
}

/// Send `notification` to `notifiable` on exactly the channels `decision` lets through, without
/// storing or scheduling anything: what a deferred delivery does once its delay expires.
pub(crate) async fn deliver_now<N, T>(
    notifiable: &N,
    notification: T,
    decision: DeliveryDecision,
) -> laravel::Result<()>
where
    N: Notifiable,
    T: TypedNotification + Notification<N>,
{
    let decisions = HashMap::from([(address(notifiable), decision)]);
    DECISIONS
        .scope(
            decisions,
            laravel::notification::to(notifiable)
                .send(notification)
                .into_future(),
        )
        .await
}
