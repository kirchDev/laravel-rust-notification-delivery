# Changelog

# 0.2.0 (2026-12-29)

## ⚠ BREAKING CHANGES

- require laravel-rust 0.7 (#29, [becd3d5](https://github.com/kirchdev/laravel-rust-notification-delivery/commit/becd3d504410cdb86bd0054c312af686e41cf22f))
- **broadcast:** let a recipient listen on several channels (#35, [bf0698e](https://github.com/kirchdev/laravel-rust-notification-delivery/commit/bf0698e35d1f1c57867bc1b9979d6befc92969ad))
- **deferred:** encrypt a held-back notification in the queue (#36, [88f55ef](https://github.com/kirchdev/laravel-rust-notification-delivery/commit/88f55ef6b8f86cd324e9ec85b33e23d76ef481ee))

## Features

- choose the language of a delivery (#34, [2833ed7](https://github.com/kirchdev/laravel-rust-notification-delivery/commit/2833ed7e91c4acb6427fb67b8b71f91eafda24bb))

## Bug Fixes

- **preferences:** write a preference in one statement (#33, [e47d831](https://github.com/kirchdev/laravel-rust-notification-delivery/commit/e47d8319d30d744121c282eda34dadc60f527ffb))
- **migrations:** create the preferences table for UUID and ULID recipients on MySQL (#37, [a4dbb43](https://github.com/kirchdev/laravel-rust-notification-delivery/commit/a4dbb437730370e430fb743ec97ddcf78dfd0f48))
- keep applying preferences and inbox rows whose ULIDs are uppercase (#38, [2591ae8](https://github.com/kirchdev/laravel-rust-notification-delivery/commit/2591ae839cb8a2317eb3ec40fe51e894da5f0cd4))

# 0.1.1 (2026-12-29)

## Bug Fixes

- **deps:** bump the cargo-minor-patch group across 1 directory with 3 updates (#13, [6e0f19a](https://github.com/kirchdev/laravel-rust-notification-delivery/commit/6e0f19af582d3d958efa6f86cbf8d0e2af068187))

## 0.1.0 (2026-12-02)


### Features

* port notification delivery to laravel-rust ([848bce3](https://github.com/kirchDev/laravel-rust-notification-delivery/commit/848bce32570f05e05f1a0a7575cf2265bd4b776d))
