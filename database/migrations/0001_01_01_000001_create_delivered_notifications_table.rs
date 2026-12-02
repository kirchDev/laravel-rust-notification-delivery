use laravel::db::AnyTransaction;

use crate::migration::{config, key_column, primary_key};

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();
    let notifications = config.tables.notifications.clone();
    let morph_key = config.columns.notifiable_morph_key.clone();

    // The index names are fixed rather than derived from the table name, so a database shared
    // with an application on another stack finds the same names whatever the table is called.
    tx.schema()
        .create(&notifications, |table| {
            primary_key(table, config.keys.primary);
            table.string("notifiable_type");
            key_column(table, &morph_key, config.keys.notifiable_morph);
            table.string("type");
            table.json("payload");
            table.timestamp("read_at").nullable();
            table.timestamps();
            table
                .index(["type"])
                .name(format!("{notifications}_type_index"));
            // The unread badge and the "unread only" filter.
            table
                .index(["notifiable_type", morph_key.as_str(), "read_at"])
                .name("delivered_notifications_inbox_index");
            // The inbox list, newest first.
            table
                .index(["notifiable_type", morph_key.as_str(), "created_at"])
                .name("delivered_notifications_recent_index");
        })
        .await
}
