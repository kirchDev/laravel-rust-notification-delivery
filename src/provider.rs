use std::collections::HashSet;

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

use crate::config::NotificationDeliveryConfig;
use crate::console::PruneDeliveredNotifications;
use crate::error::NotificationDeliveryError;
use crate::preferences::cache_per_request;

laravel::db::migrations!(fn migrations = "database/migrations");

/// Registers the config, the migrations, the prune command and the per-request preference cache.
///
/// ```ignore
/// Application::configure().with_providers(|providers| {
///     providers.add(laravel_notification_delivery::NotificationDeliveryServiceProvider);
/// });
/// ```
pub struct NotificationDeliveryServiceProvider;

impl ServiceProvider for NotificationDeliveryServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.commands().add::<PruneDeliveredNotifications>();
        app.middleware().append(cache_per_request);
    }

    /// Rejects table and column names that would break the migrations or the queries, before the
    /// first request rather than on it.
    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let config = app.config().section::<NotificationDeliveryConfig>();
        for (setting, name) in config.identifiers() {
            let valid = !name.is_empty()
                && name
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_');
            if !valid {
                return Err(NotificationDeliveryError::InvalidConfig {
                    setting,
                    reason: format!(
                        "`{name}` must be a non-empty name of letters, digits and underscores"
                    ),
                }
                .into());
            }
        }

        if config.tables.notifications == config.tables.preferences {
            return Err(NotificationDeliveryError::InvalidConfig {
                setting: "tables",
                reason: "every table needs a name of its own".to_owned(),
            }
            .into());
        }

        let mut values = HashSet::new();
        for notification_type in &config.types {
            if !values.insert(notification_type.value()) {
                return Err(NotificationDeliveryError::InvalidConfig {
                    setting: "types",
                    reason: format!(
                        "two registered types share the key `{}`",
                        notification_type.value()
                    ),
                }
                .into());
            }
        }
        Ok(())
    }
}
