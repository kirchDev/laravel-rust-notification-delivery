use std::any::{Any, type_name};
use std::fmt;

use laravel::config::queue::ConnectionConfig;
use laravel::db::{self, col};
use laravel::model::Model;
use laravel::notification::Notification;
use laravel::queue::{Queueable, job};
use laravel::time::{Timestamp, ToSpan};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value as Json;

use crate::channel::Channel;
use crate::config::settings;
use crate::decision::{Deferred, DeliveryDecision};
use crate::error::NotificationDeliveryError;
use crate::models::notifications_of;
use crate::notifiable::Notifiable;
use crate::preferences::cached;
use crate::resolver;
use crate::send::{TypedNotification, deliver_later};
use crate::suppression::BoxFuture;

/// One notification and recipient type the deferred delivery job can rebuild.
#[derive(Clone, Copy)]
pub(crate) struct Entry {
    name: &'static str,
    notification: fn(&dyn Any) -> serde_json::Result<Json>,
    notifiable: fn(&dyn Any) -> serde_json::Result<Json>,
    deliver: fn(DeliverDeferredNotification) -> BoxFuture<'static, laravel::Result<()>>,
}

/// The notifications whose channels a suppression policy may hold back.
///
/// A held-back channel is delivered by a queued job, and a job outlives the process that queued
/// it: the worker has to rebuild the notification and its recipient from what the job carries.
/// Each pair registered here says how. The notification travels as JSON; the recipient travels as
/// its model key and is loaded again when the job runs, so the job sees the recipient as it is
/// then, not as it was.
///
/// ```ignore
/// config
///     .section_mut::<NotificationDeliveryConfig>()
///     .deferrable
///     .add::<MemberInvited, User>();
/// ```
///
/// Without a suppression policy nothing is ever deferred, and nothing needs registering. With one,
/// a send that defers an unregistered pair fails before it stores or sends anything.
#[derive(Clone, Default)]
pub struct Deferrable {
    entries: Vec<Entry>,
}

impl fmt::Debug for Deferrable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.entries.iter().map(|entry| entry.name))
            .finish()
    }
}

impl Deferrable {
    /// Let the deferred delivery job rebuild notification `T` to recipient model `N`.
    pub fn add<T, N>(&mut self) -> &mut Self
    where
        T: TypedNotification + Notification<N> + Serialize + DeserializeOwned,
        N: Notifiable + Model,
    {
        let name = type_name::<(T, N)>();
        if !self.entries.iter().any(|entry| entry.name == name) {
            self.entries.push(Entry {
                name,
                notification: |notification| {
                    serde_json::to_value(notification.downcast_ref::<T>().expect("registered type"))
                },
                notifiable: |notifiable| {
                    let notifiable = notifiable.downcast_ref::<N>().expect("registered type");
                    serde_json::to_value(N::META.key.get(notifiable))
                },
                deliver: |job| Box::pin(deliver::<T, N>(job)),
            });
        }
        self
    }

    /// Whether the pair is registered.
    #[must_use]
    pub fn contains<T: 'static, N: 'static>(&self) -> bool {
        let name = type_name::<(T, N)>();
        self.entries.iter().any(|entry| entry.name == name)
    }

    fn find(&self, name: &str) -> Option<Entry> {
        self.entries
            .iter()
            .find(|entry| entry.name == name)
            .copied()
    }
}

/// The registered entry for `T` to `N`, or the error a send that defers it fails with.
pub(crate) fn entry_for<T: 'static, N: 'static>() -> laravel::Result<Entry> {
    settings()
        .deferrable
        .find(type_name::<(T, N)>())
        .ok_or_else(|| {
            NotificationDeliveryError::NotDeferrable {
                notification: type_name::<T>(),
                notifiable: type_name::<N>(),
            }
            .into()
        })
}

/// What the sender chose for the whole send, which a held-back channel keeps.
#[derive(Clone, Debug, Default)]
pub(crate) struct Choices {
    pub locale: Option<String>,
    pub connection: Option<String>,
    pub queue: Option<String>,
}

/// The job that delivers one held-back channel, ready to be queued.
pub(crate) struct Hold {
    job: DeliverDeferredNotification,
    delay_seconds: u64,
}

impl Hold {
    pub(crate) fn new<T: Any, N: Any>(
        entry: Entry,
        notification: &T,
        notifiable: &N,
        held: &Deferred,
        choices: &Choices,
    ) -> laravel::Result<Self> {
        let mut job =
            DeliverDeferredNotification::from_entry(entry, notification, notifiable, held.channel)?;
        job.locale.clone_from(&choices.locale);
        job.connection.clone_from(&choices.connection);
        job.queue.clone_from(&choices.queue);
        Ok(Self {
            job,
            delay_seconds: held.delay_seconds,
        })
    }

    /// Queue the job on the sender's connection and queue.
    pub(crate) async fn schedule(self) -> laravel::Result<()> {
        let delay = i64::try_from(self.delay_seconds).unwrap_or(i64::MAX);
        let connection = self.job.connection.clone().filter(|name| can_wait(name));
        let queue = self.job.queue.clone();
        let mut pending = self.job.dispatch().delay(delay.seconds());
        if let Some(connection) = connection {
            pending = pending.on_connection(connection);
        }
        if let Some(queue) = queue {
            pending = pending.on_queue(queue);
        }
        pending.await?;
        Ok(())
    }
}

/// Whether a job on this connection can wait. A `sync` connection runs it at once whatever its
/// delay, which would turn the hold into a send, so the hold goes to the default connection.
fn can_wait(connection: &str) -> bool {
    !matches!(
        laravel::config().queue.connections.get(connection),
        Some(ConnectionConfig::Sync)
    )
}

/// One channel the suppression policy held back, delivered or discarded when its delay expires.
///
/// The "if unread" rule lives here, and it is what makes "inbox always, live when online,
/// otherwise mail" fall out of the gates with no escalation logic anywhere: whoever saw the toast
/// has read the notification by now, and whoever was away has not.
///
/// The policy is not consulted a second time: the hold was its verdict. When the delay expires an
/// unread notification is delivered and a read one is discarded, and only gates 1 to 3, a channel
/// that became unavailable or one the recipient switched off meanwhile, can still turn it down.
///
/// It sends only the held channel rather than re-sending the notification, because sending it
/// again would write a second inbox row for something that was already delivered.
///
/// It queues that channel rather than sending it itself, so the delivery is Laravel for Rust's own
/// job: on the channel's connection and queue unless the sender chose others, encrypted, and
/// retried as `MAIL_TRIES` and its counterparts say.
#[derive(Clone, Debug, Queueable)]
pub struct DeliverDeferredNotification {
    /// The registered pair that rebuilds the notification and its recipient.
    pub notification: String,
    /// The notification as JSON, encrypted with the application key: it waits in the queue as
    /// long as the hold lasts and may carry anything, a sign-in code included.
    pub data: String,
    /// The recipient's model key, as JSON.
    pub notifiable: Json,
    /// The value of the held channel.
    pub channel: String,
    /// The language the sender chose with [`PendingDelivery::locale`](crate::PendingDelivery::locale),
    /// or `None` for the one the recipient prefers.
    pub locale: Option<String>,
    /// The queue connection the sender chose, or `None` for the channel's own.
    pub connection: Option<String>,
    /// The queue the sender chose, or `None` for the channel's own.
    pub queue: Option<String>,
}

impl DeliverDeferredNotification {
    /// The job that delivers `notification` to `notifiable` on `channel` alone, once it runs.
    ///
    /// # Errors
    ///
    /// Fails when the pair is not registered in [`Deferrable`], or the notification or the
    /// recipient's key can't be serialized, or the application has no key to encrypt with.
    pub fn new<T: 'static, N: 'static>(
        notification: &T,
        notifiable: &N,
        channel: &dyn Channel,
    ) -> laravel::Result<Self> {
        Self::from_entry(entry_for::<T, N>()?, notification, notifiable, channel)
    }

    fn from_entry<T: Any, N: Any>(
        entry: Entry,
        notification: &T,
        notifiable: &N,
        channel: &dyn Channel,
    ) -> laravel::Result<Self> {
        Ok(Self {
            notification: entry.name.to_owned(),
            data: laravel::crypt::encrypt((entry.notification)(notification)?)?,
            notifiable: (entry.notifiable)(notifiable)?,
            channel: channel.value().to_owned(),
            locale: None,
            connection: None,
            queue: None,
        })
    }
}

// Laravel for Rust's own retries for a delivery. A retry is safe: queueing the channel is the last
// thing the job does.
#[job(
    name = "notification-delivery.deliver-deferred",
    tries = 3,
    backoff = [10.seconds(), 1.minutes()],
)]
impl DeliverDeferredNotification {
    async fn handle(self) -> laravel::Result<()> {
        let Some(entry) = settings().deferrable.find(&self.notification) else {
            // The pair was registered when the job was queued and is gone now: the deploy in
            // between removed it. There is nothing left that could rebuild the notification.
            tracing::warn!(
                notification = %self.notification,
                "dropping a deferred notification that is no longer registered as deferrable"
            );
            return Ok(());
        };
        (entry.deliver)(self).await
    }
}

async fn deliver<T, N>(job: DeliverDeferredNotification) -> laravel::Result<()>
where
    T: TypedNotification + Notification<N> + DeserializeOwned,
    N: Notifiable + Model,
{
    cached(async move {
        let key: N::Key = serde_json::from_value(job.notifiable)?;
        // A recipient deleted while the channel was held back has nobody left to deliver to.
        let Some(notifiable) = db::table(N::META.table)
            .filter(N::META.key.eq(key))
            .first::<N>()
            .await?
        else {
            return Ok(());
        };
        let notification: T = laravel::crypt::decrypt(&job.data)?;
        let notification_type = notification.notification_type();

        if was_read(&notifiable, notification_type.value()).await? {
            return Ok(());
        }
        // The channel is found again through the type's own definition, so a channel the type no
        // longer knows is dropped like any other channel gate 1 turns down.
        let Some(channel) = notification_type
            .definition()
            .channels()
            .into_iter()
            .find(|channel| channel.value() == job.channel)
        else {
            return Ok(());
        };
        if !resolver::decide_channel(&notifiable, notification_type, channel)
            .await?
            .is_send()
        {
            return Ok(());
        }

        let decision = DeliveryDecision::new(vec![channel], Vec::new(), Vec::new());
        let choices = Choices {
            locale: job.locale,
            connection: job.connection,
            queue: job.queue,
        };
        deliver_later(&notifiable, notification, decision, choices).await
    })
    .await
}

/// Whether the recipient has already read this notification.
///
/// Read against the newest stored row for this recipient and type: the row this delivery created,
/// unless a second notification of the same type arrived in the meantime, in which case reading
/// that one is just as good an answer to "did they see it". A type that does not write to the
/// inbox has no row, and no row is not read.
async fn was_read(notifiable: &dyn Notifiable, notification_type: &str) -> laravel::Result<bool> {
    let config = settings();
    let Some(query) = notifications_of(notifiable, &config) else {
        return Ok(false);
    };
    let read_at = query
        .filter(col("type").eq(notification_type))
        .order_by(col("id").desc())
        .value::<Option<Timestamp>>("read_at")
        .await?;
    Ok(matches!(read_at, Some(Some(_))))
}
