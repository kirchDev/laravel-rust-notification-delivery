use laravel::console::{Console, clap, command};
use laravel::db::{self, Builder, col};
use laravel::time::ToSpan;

use crate::config::{NotificationDeliveryConfig, settings};
use crate::key::Key;

/// How many rows one delete removes at most.
const CHUNK: u64 = 1000;

/// Delete stored notifications past their retention window.
///
/// Two windows, because read notifications go stale faster than unread ones, and both default to
/// never deleting: a record of who was invited when can be the reason somebody still has access
/// years later, and deciding that for every application is not the package's call. Ships
/// unscheduled; add it to the application's scheduler.
#[derive(clap::Parser)]
#[command(name = "notification-delivery:prune")]
pub struct PruneDeliveredNotifications {
    /// Retention period in days for every notification (defaults to config).
    #[arg(long, allow_negative_numbers = true)]
    days: Option<i64>,
    /// Shorter retention period for notifications that have been read.
    #[arg(long = "read-days", allow_negative_numbers = true)]
    read_days: Option<i64>,
}

#[command]
impl PruneDeliveredNotifications {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let config = settings();
        let days = window(self.days, config.prune.retention_days, "days");
        let read_days = window(
            self.read_days,
            config.prune.retention_days_read,
            "read-days",
        );
        let (days, read_days) = match (days, read_days) {
            (Ok(days), Ok(read_days)) => (days, read_days),
            (Err(message), _) | (_, Err(message)) => {
                console.error(message);
                return Ok(1);
            }
        };
        if days.is_none() && read_days.is_none() {
            console.info("No retention window configured — nothing pruned.");
            return Ok(0);
        }

        let mut deleted = 0;
        if let Some(read_days) = read_days {
            let cutoff = laravel::now().checked_sub(read_days.days())?;
            deleted += prune(&config, |query| {
                query
                    .filter(col("read_at").is_not_null())
                    .filter(col("read_at").le(cutoff.clone()))
            })
            .await?;
        }
        if let Some(days) = days {
            let cutoff = laravel::now().checked_sub(days.days())?;
            deleted += prune(&config, |query| {
                query.filter(col("created_at").le(cutoff.clone()))
            })
            .await?;
        }
        console.info(format!("Pruned {deleted} stored notifications."));
        Ok(0)
    }
}

/// A window in days, from the option or the config, or `None` for "never delete".
///
/// A negative window is refused rather than clamped. Clamping it to zero would read as "delete
/// everything older than right now", which is the one outcome a typo in a retention setting must
/// never produce.
fn window(option: Option<i64>, configured: Option<i64>, name: &str) -> Result<Option<i64>, String> {
    match option.or(configured) {
        Some(days) if days < 0 => Err(format!(
            "A retention window must not be negative, got [{days}] for --{name}."
        )),
        days => Ok(days),
    }
}

/// Delete in chunks of ids rather than with one big `DELETE`: an inbox table is the one that grows
/// without bound, and a single statement over months of rows is how a prune job locks a
/// production table.
async fn prune(
    config: &NotificationDeliveryConfig,
    constrain: impl Fn(Builder) -> Builder,
) -> laravel::Result<u64> {
    let table = config.tables.notifications.as_str();
    let mut deleted = 0;
    loop {
        let ids = constrain(db::table(table))
            .limit(CHUNK)
            .pluck::<Key>("id")
            .await?;
        if ids.is_empty() {
            break;
        }
        let found = ids.len();
        deleted += db::table(table)
            .filter(col("id").is_in(ids.iter().map(|id| id.as_stored(config.keys.primary))))
            .delete()
            .await?;
        if (found as u64) < CHUNK {
            break;
        }
    }
    Ok(deleted)
}
