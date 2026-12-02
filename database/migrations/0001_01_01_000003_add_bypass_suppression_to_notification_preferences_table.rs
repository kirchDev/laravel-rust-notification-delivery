use laravel::db::AnyTransaction;

use crate::migration::config;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let config = config();

    // A column of its own rather than a third value of `enabled`, so every reader of `enabled`
    // keeps working. Nullable, because only "always" sets it: null means "subject to the
    // suppression policy", which is what every row written before this column existed meant.
    tx.schema()
        .alter(&config.tables.preferences, |table| {
            table.boolean("bypass_suppression").nullable().after("enabled");
        })
        .await
}
