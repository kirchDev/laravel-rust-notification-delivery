# laravel-rust-notification-delivery

A Rust **library crate**, not an app: stored notifications with read state, per-recipient channel preferences and a gate chain that decides delivery for [Laravel for Rust](https://docs.rs/laravel-rust) notifications. Imported as `laravel_notification_delivery`. It follows Laravel for Rust's package guide (https://laravel.com/rust/docs/packages). There is no host app: each test boots its own application from `tests/common/mod.rs` (`#[laravel::test(app = …)]`) on in-memory SQLite.

## Commands

- `cargo test`, `cargo fmt --all` (`--check` in CI), `cargo clippy --all-features --all-targets -- -D warnings`, `cargo deny check`.
- `pnpm check` / `check:fix` — oxlint + oxfmt over JS, JSON, YAML and Markdown, the TypeScript typecheck, and the permission-policy parity check.
- The full local check is `pnpm check && cargo fmt --all --check && cargo clippy --all-features --all-targets -- -D warnings && cargo test && cargo deny check`.
- Conventional Commits, enforced by commitlint. Never `--no-verify` unless asked. bumpthis cuts releases on `main`, and the release publishes to crates.io.

## Architecture

- `src/provider.rs` wires everything: the `NotificationDeliveryConfig` section, the migrations, the `notification-delivery:prune` command and the `cache_per_request` middleware; `boot` validates the config.
- A send (`src/send.rs`, `to(…).send/queue`) runs the gate chain (`src/resolver.rs`) for every recipient inside `preferences::cached`, stores the inbox row (`src/inbox.rs`), schedules deferred channels (`src/deferred.rs`), then hands over to Laravel for Rust. The notification's `channels` reads the verdict through `delivers`, from the task-local `DECISIONS` — `channels` is synchronous and can't query.
- Gate 4 is `config.suppression.policy` (`src/suppression.rs`), `NeverSuppress` when unset.
- Table names, the morph key column and key types come from the config at run time — in the queries and in the migrations (`database/migrations/*.rs`, helpers in `src/migration.rs`). That is why `StoredNotification` is a `FromRow` struct over `db::table`, not a `#[model]`.

## Things that are easy to get wrong

- Every write to preferences calls `preferences::forget`. A new write path that skips it serves stale preferences for the rest of the request.
- `delivers` answers `false` outside a send through `to(…)`; that is what stops a direct `laravel::notification` send from skipping the preferences. Keep it.
- A deferred pair must be registered in `Deferrable`; `send` checks it **before** writing anything, so a failed send never leaves a half-written inbox.
- A held-back job carries the notification encrypted (`DeliverDeferredNotification::data`) and hands the channel to the framework's queued delivery. Never put notification content in the job in the clear, or send from the job itself.
- A preference is written with one `upsert` on the table's unique index. Don't split it into a check and a write: two tabs saving at once would hit the index.
- ULIDs are stored in lowercase, as Laravel writes them. Never build one through the `ulid` crate, which prints uppercase. Rows from before laravel-rust 0.4 hold them in uppercase: write a key with `Key::bind`, but look rows up with `Key::names`, which matches both. A lookup that misses the uppercase row drops an opt-out.
- No preference row means "undecided", never "off" — the type's default applies.
- The migrations keep laravel-notification-delivery's file names (`0001_01_01_<sequence>_<name>.rs`) and produce its schema for the same settings, so a shared database counts them as run. Don't rename them; a new migration takes the next sequence number.
- The stored `payload` JSON and the broadcast payloads (`publicId`, `announce`, `unreadCount`) are read by frontends of both implementations — keep the shape.
- The crate depends on `laravel-rust` with `database` only; the application picks the driver. A plain `cargo build` therefore fails: tests and Clippy with `--all-targets` get SQLite from the dev-dependency, while `cargo doc`, docs.rs and publishing pass `--features laravel-rust/database-sqlite`.
- `build.rs` makes Cargo watch `database/migrations`; `migrations!` embeds the directory at compile time and would miss a new file otherwise.
- Errors the package returns are `NotificationDeliveryError` variants with a `#[status]`; don't return a bare `anyhow` error.
- A test that changes the package config uses a factory in `tests/common/mod.rs`; a test that needs booting to fail uses `common::unmigrated()`, because `refresh_database` migrates during boot.
- Console output from `Console::info` and `Console::error` goes to stderr; assert it with `assert_error_output_contains`.
- Code comments explain the why on their own terms — don't justify code by pointing at the PHP package.
