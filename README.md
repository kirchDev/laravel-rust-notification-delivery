<div align="center">

# 🔔 laravel-rust-notification-delivery

**Notification delivery for [Laravel for Rust](https://docs.rs/laravel-rust) — stored notifications with read state, per-recipient channel preferences, and a gate chain that decides delivery before any channel runs, on the same schema as [laravel-notification-delivery](https://github.com/kirchDev/laravel-notification-delivery).**

[![Crates.io](https://img.shields.io/crates/v/laravel-rust-notification-delivery.svg?style=flat-square&color=4f46e5)](https://crates.io/crates/laravel-rust-notification-delivery)
[![Downloads](https://img.shields.io/crates/d/laravel-rust-notification-delivery.svg?style=flat-square&color=4f46e5)](https://crates.io/crates/laravel-rust-notification-delivery)
[![docs.rs](https://img.shields.io/docsrs/laravel-rust-notification-delivery?style=flat-square)](https://docs.rs/laravel-rust-notification-delivery)
[![Tests](https://img.shields.io/github/actions/workflow/status/kirchDev/laravel-rust-notification-delivery/ci.yml?branch=main&style=flat-square&label=tests)](https://github.com/kirchDev/laravel-rust-notification-delivery/actions/workflows/ci.yml)
[![MSRV](https://img.shields.io/crates/msrv/laravel-rust-notification-delivery?style=flat-square&color=dea584)](https://crates.io/crates/laravel-rust-notification-delivery)
[![License: MIT](https://img.shields.io/crates/l/laravel-rust-notification-delivery.svg?style=flat-square&color=10b981)](LICENSE)

**Looking for Laravel or Laravel for Go?** → [laravel-notification-delivery](https://github.com/kirchDev/laravel-notification-delivery) · [laravel-go-notification-delivery](https://github.com/kirchDev/laravel-go-notification-delivery)

</div>

---

```rust
laravel_notification_delivery::to(&user).send(MemberInvited { organisation }).await?;

user.unread_notification_count().await?; // 1 — from a store laravel-rust never kept
```

That's it. The notification is stored, the bell updates, the toast fires if the recipient wants it, and the mail goes out unless they said otherwise — all decided before the notification picks its channels.

## 🤔 Why

Every application that needs a notification bell grows this layer itself, usually twice and never quite the same way. This crate is that layer and nothing else: every notification stays a Laravel for Rust `#[notification]`, every channel stays a Laravel for Rust channel. Only the decision changes hands.

## 📦 Installation

```bash
cargo add laravel-rust-notification-delivery
```

The crate brings no database driver of its own: it uses whichever one your application enables on `laravel-rust` 0.7 (`database-sqlite`, `database-postgres` or `database-mysql`).

Register the provider and your notification types. The provider brings the config, the migrations, the `notification-delivery:prune` command and the per-request preference cache:

```rust
use laravel::prelude::*;
use laravel_notification_delivery::{NotificationDeliveryConfig, NotificationDeliveryServiceProvider};

fn main() -> ExitCode {
    Application::configure()
        .with_providers(|providers| {
            providers.add(NotificationDeliveryServiceProvider);
        })
        .with_config(|config, _| {
            let delivery = config.section_mut::<NotificationDeliveryConfig>();
            delivery.types.extend(OrganisationNotification::ALL);
            delivery.deferrable.add::<MemberInvited, User>();
        })
        .run()
}
```

The migrations run with your own on the next `migrate`.

> [!IMPORTANT]
> Set table names, the morph key column and key types (`tables`, `columns`, `keys`) **before** you migrate — the migrations read the config when they run and bake it into the schema. `keys.notifiable_morph` must match the key type of the models you notify.

## 🚀 Quick start

A recipient implements `Notifiable` — a morph type, a key, optionally a mail address:

```rust
use laravel_notification_delivery::{Key, Notifiable, model_key, model_type};

impl Notifiable for User {
    fn notifiable_type(&self) -> String { model_type::<Self>().to_owned() }
    fn notifiable_key(&self) -> Option<Key> { Some(model_key(self)) }
    fn mail_address(&self) -> Option<Address> { Some(Address::new(&self.email)) }
}
```

A type is a stable string key, never a struct name — structs move, and moved structs leave historical rows pointing nowhere:

```rust
#[derive(Debug)]
enum OrganisationNotification { MemberInvited }

impl NotificationType for OrganisationNotification {
    fn value(&self) -> &'static str { "organisation.member.invited" }
    fn group(&self) -> Option<&'static dyn NotificationGroup> { Some(&Group::Organisation) }
    fn definition(&self) -> NotificationDefinition {
        match self {
            Self::MemberInvited => NotificationDefinition::new()
                .default([&CoreChannel::Live as &dyn Channel, &CoreChannel::Mail])
                .locked([&CoreChannel::Inbox as &dyn Channel]),
        }
    }
}
```

The notification names its type and payload, and asks the gate chain in `channels`:

```rust
impl TypedNotification for MemberInvited {
    fn notification_type(&self) -> &'static dyn NotificationType { &OrganisationNotification::MemberInvited }
    fn payload(&self, _: &dyn Notifiable) -> PayloadData {
        PayloadData::new("notifications.member_invited")
    }
}

#[laravel::notification]
impl MemberInvited {
    fn mail(&self, user: &User) -> Message { /* … */ }

    fn channels(&self, user: &User, channels: &mut Selected<Self, User>) {
        if delivers(user, &CoreChannel::Mail) {
            channels.add(Mail);
        }
    }
}
```

Send through `laravel_notification_delivery::to(…)`, with `.send(n)` or `.queue(n)`; `.locale("de")` before either picks the language of the messages, held-back ones included. `delivers` answers `false` outside such a send, so a notification sent straight through `laravel::notification` never skips the recipient's preferences.

## ✨ Features

- **📥 A real inbox** — stored notifications with read/unread state, keyed by a **stable type string**.
- **🎚️ Preferences that resolve three ways** — per type, per group, or the type's own default. Sparse storage: a new type ships with its default and no backfill.
- **🚪 A gate chain before the channel selection** — availability, locked channels, the recipient's choice, then your own suppression policy.
- **🧩 Channels are a trait, not an enum** — the crate ships `inbox`, `live` and `mail`; you add push, SMS or anything else.
- **⏳ Deferred delivery** — a held-back channel becomes a queued job that delivers only if the notification is still unread. The notification waits encrypted, on the connection and queue you chose.
- **📡 One broadcast, two jobs** — the same event carries the data sync **and** the interruption, so switching the toast off never leaves the bell stale.
- **🧰 Configurable schema** — table names, the morph key column and key types (`Id` / `Uuid` / `Ulid`).
- **🔁 Shared database with laravel-notification-delivery** — same tables, same migration names.

## 🚦 The gate chain

Per notification, recipient and channel, in order. Each gate can stop the chain.

| #   | Gate                                                                    | Owner   |
| :-- | :---------------------------------------------------------------------- | :------ |
| 1   | Does the type know this channel, and can this recipient receive on it?  | crate   |
| 2   | Is the channel locked? Then send, skipping gates 3 and 4.               | crate   |
| 3   | Has the recipient switched it off? **No row means undecided, not off.** | crate   |
| 4   | Does the `SuppressionPolicy` say this is a bad moment?                  | **you** |

| Channel | Does                                                              | Configurable      | Quietable |
| :------ | :---------------------------------------------------------------- | :---------------- | :-------- |
| `inbox` | Writes the row **and** broadcasts `NotificationBroadcasted`.      | never             | no        |
| `live`  | The toast in an open tab — sets `announce` on the payload.        | per type or group | no        |
| `mail`  | Laravel for Rust's mail channel; needs a non-empty `mail_address`.    | per type or group | yes       |

Gate 4 defaults to `NeverSuppress`. `DeviceSessionSuppression` holds quietable channels back while the recipient has a device seen within `presence_window` seconds; set it, or your own policy, in `suppression.policy`.

> [!TIP]
> **"Inbox always, live when online, otherwise mail" needs no escalation logic.** The inbox is locked, `live` sets `announce` and the open tab decides whether a toast appears, and a deferred mail is discarded as soon as `read_at` is set.

<details>
<summary>Deferred delivery needs the pair registered</summary>

A deferred channel is delivered by the `notification-delivery.deliver-deferred` job, which rebuilds the notification and loads the recipient again by its key. The notification is encrypted with your application key while it waits; once the hold is over, the job hands the channel to Laravel for Rust's own queued delivery, with its retries. Register every notification/recipient pair that may be held back:

```rust
delivery.deferrable.add::<MemberInvited, User>();  // MemberInvited: Serialize + Deserialize, User: #[model]
```

A send that would defer an unregistered pair fails with `NotificationDeliveryError::NotDeferrable` **before** anything is written.

</details>

## 📋 Inbox & preferences

The crate ships **no routes** — every operation is a function you call from your own handlers, so the response shape stays yours. Each takes the recipient first and scopes to their rows:

```rust
use laravel_notification_delivery::*;

let inbox = list_notifications(&user, 20, false).await?;
let unread = count_unread_notifications(&user).await?;

mark_notification_as_read(&user, &public_id).await?;
mark_all_notifications_as_read(&user).await?;

update_notification_preference(
    &user,
    PreferenceTarget::Type(&OrganisationNotification::MemberInvited),
    &CoreChannel::Mail,
    Some(ChannelPreference::Always),
).await?;
let grid = list_notification_preferences(&user).await?;  // the settings page, with where each value came from
```

A preference resolves three tiers deep — the type row, then the `group:…` row, then the definition's default. A quietable channel takes `Off`, `WhenAway` or `Always` (which skips the suppression policy); any other channel takes `Off` or `On`. Passing `None` **clears** the preference and puts the recipient back on the default.

The `HasNotificationDelivery` trait adds `delivered_notifications`, `unread_notifications`, `unread_notification_count` and `notification_preferences` to every `Notifiable`.

## 📡 Events & broadcasting

| Event                     | When                                         | Payload                                                         |
| :------------------------ | :------------------------------------------- | :-------------------------------------------------------------- |
| `NotificationBroadcasted` | A notification was stored (unless the type sets `broadcast(false)`). | `name`, `payload`, `actions`, `publicId`, `announce` |
| `NotificationRead`        | A mark-as-read actually moved a row.         | `publicId` (`null` after mark-all), `unreadCount`               |

Both broadcast on the private channels `Notifiable::receives_broadcast_notifications_on` names — `<morph>.<key>` alone by default, such as `private-user.1`. Override it to keep a channel your frontend already authorises, or to reach several.

## 🧹 Pruning

```bash
cargo run -- notification-delivery:prune                        # windows from config — both unset by default
cargo run -- notification-delivery:prune --days=365 --read-days=90
```

Two windows, because read notifications go stale faster than unread ones. Both default to `None`: **never delete**. The command ships unscheduled; a negative window is refused rather than clamped.

## 🔁 Sharing a database with laravel-notification-delivery

The migrations carry the same names, tables, columns and indexes as [laravel-notification-delivery](https://github.com/kirchDev/laravel-notification-delivery)'s for the same settings, so either application can migrate first. Align the morph types and the type keys — the [guide](docs/1.guides/5.share-a-database-with-laravel-notification-delivery.md) walks through it.

## 🚨 Errors and boot checks

The crate's own errors are a `NotificationDeliveryError` with an HTTP status: a preference a channel can't take answers **422**, an unregistered deferrable pair **500**. The provider checks table and column names and duplicate type keys when the application boots, so a config the queries couldn't use stops the deploy instead of failing the first request.

## ⚙️ Configuration

| Setting                                   | Default                      | What it controls                                                       |
| :---------------------------------------- | :--------------------------- | :--------------------------------------------------------------------- |
| `tables.*` / `columns.notifiable_morph_key` | `delivered_notifications`, `notification_preferences`, `notifiable_id` | Names. Set **before** migrating. |
| `keys.primary` / `keys.notifiable_morph`  | `KeyType::Id`                | `Id` / `Uuid` / `Ulid`. Set **before** migrating.                      |
| `channels`                                | `CoreChannel::ALL`           | The channels a settings page offers. The first of a value wins.        |
| `types`                                   | empty                        | The types a settings page lists.                                       |
| `deferrable`                              | empty                        | Notification/recipient pairs a deferred job may rebuild.               |
| `suppression.policy`                      | `None` (never suppress)      | Gate 4.                                                                |
| `suppression.presence_window` / `defer`   | `300` / `120` seconds        | `DeviceSessionSuppression`'s windows.                                  |
| `suppression.devices_table` / `devices_user_foreign_key` | `user_devices` / `user_id` | Where `DeviceSessionSuppression` reads presence.          |
| `prune.retention_days` / `retention_days_read` | `None`                  | The prune command's windows.                                           |

## 🤝 Contributing

PRs welcome — branch off and target `dev`. Conventional Commits required (enforced via commitlint); husky lints and formats on `git commit`. `cargo test` runs the suite on in-memory SQLite, each test on its own `#[laravel::test]` application — no host app required. Setup and the full set of checks: [CONTRIBUTING.md](CONTRIBUTING.md).

> [!TIP]
> Run `pnpm check:fix` (meta tooling) and `cargo fmt --all` before pushing — CI will catch what husky missed.

## 🛣️ Versioning

[Semantic Versioning](https://semver.org/) via [bumpthis](https://github.com/kirchDev/bumpthis) — see [CHANGELOG.md](CHANGELOG.md). The `laravel-rust` crate is pre-1.0 as well, so a minor release of this crate may follow a breaking minor release of `laravel-rust`.

> [!WARNING]
> **Upgrading from 0.1 with ULID keys:** `laravel-rust` 0.4 and later write ULIDs in lowercase, earlier versions in uppercase. Rows this crate stored in uppercase, opt-outs included, keep applying. [Lowercase the keys](docs/1.guides/6.upgrade-to-laravel-rust-0-7.md) of the models you notify, and this crate's rows if Laravel reads them too.

## 📄 License

[MIT](LICENSE) © [Titus Kirch](https://github.com/TitusKirch/) / [IT-Dienstleistungen Titus Kirch](https://kirch.dev)
