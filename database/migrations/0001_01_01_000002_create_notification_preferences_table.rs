use laravel::db::Transaction;

use crate::migration::{channel_length, config, key_column, primary_key};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let config = config();
    let morph_key = config.columns.notifiable_morph_key.clone();

    // One row per (recipient, type or group, channel). No row is "undecided", which is what lets
    // a new notification type ship without backfilling a row for every recipient.
    tx.schema()
        .create(&config.tables.preferences, |table| {
            primary_key(table, config.keys.primary);
            table.string("notifiable_type");
            key_column(table, &morph_key, config.keys.notifiable_morph);
            table.string("type");
            table
                .string("channel")
                .length(channel_length(config.keys.notifiable_morph));
            table.boolean("enabled");
            table.timestamps();
            table
                .unique(["notifiable_type", morph_key.as_str(), "type", "channel"])
                .name("notification_preferences_unique");
            // The resolver reads all of one recipient's rows at once.
            table
                .index(["notifiable_type", morph_key.as_str()])
                .name("notification_preferences_notifiable_index");
        })
        .await
}
