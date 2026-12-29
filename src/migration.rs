//! Helpers the migrations in `database/migrations` share.

use laravel::db::schema::{Blueprint, ColumnDefinition};

use crate::config::KeyType;
pub(crate) use crate::config::settings as config;

/// Add the `id` primary key in the column type `kind` stores.
pub(crate) fn primary_key(table: &mut Blueprint, kind: KeyType) {
    match kind {
        KeyType::Id => {
            table.id();
        }
        KeyType::Uuid => {
            table.uuid("id").primary();
        }
        KeyType::Ulid => {
            table.ulid("id").primary();
        }
    }
}

/// The length of the preferences' `channel` column.
///
/// MySQL allows 3072 bytes in an index and counts four for a character. Three columns of 255 leave
/// `notification_preferences_unique` room for an integer key, but not for the 36 characters of a
/// UUID or the 26 of a ULID.
pub(crate) const fn channel_length(morph_key: KeyType) -> u32 {
    match morph_key {
        KeyType::Id => 255,
        KeyType::Uuid | KeyType::Ulid => 191,
    }
}

/// Add a column holding a key of `kind`.
pub(crate) fn key_column<'t>(
    table: &'t mut Blueprint,
    name: &str,
    kind: KeyType,
) -> &'t mut ColumnDefinition {
    match kind {
        KeyType::Id => table.big_integer(name).unsigned(),
        KeyType::Uuid => table.uuid(name),
        KeyType::Ulid => table.ulid(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unique_preference_fits_a_mysql_index() {
        for (kind, key_bytes) in [
            (KeyType::Id, 8),
            (KeyType::Uuid, 36 * 4),
            (KeyType::Ulid, 26 * 4),
        ] {
            // `notifiable_type` and `type` have 255 characters each.
            let bytes = (255 + 255 + channel_length(kind)) * 4 + key_bytes;
            assert!(bytes <= 3072, "{kind}: {bytes} bytes");
        }
        // The default schema is laravel-notification-delivery's.
        assert_eq!(channel_length(KeyType::Id), 255);
    }
}
