# Changelog

## 0.5.0

- Supports `laravel-rust` 0.7.0, which it now requires. For `laravel-rust` 0.5, stay on 0.4.
- No changes to the crate's API: the breaking changes in 0.6.0 and 0.7.0 don't touch it.

## 0.4.0

- Supports `laravel-rust` 0.5.0, which it now requires. For `laravel-rust` 0.4, stay on 0.3.
- No changes to the crate's API: 0.5.0's breaking changes (job dispatch returning an `Option`, `retry_on_lost_connection` removed, new `App` fields) don't touch it. The crate writes nothing to a database.

## 0.3.0

- Supports `laravel-rust` 0.4.0, which it now requires. For `laravel-rust` 0.3, stay on 0.2.
- No changes to the crate's API: 0.4.0's breaking changes don't touch it.
- Added the packages.atomesh.io page as the crate's homepage on crates.io.

## 0.2.1

- Reorganized the source into folders and rewrote the README; no API changes.

## 0.2.0

- Supports `laravel-rust` 0.3.0, which it now requires. For `laravel-rust` 0.2, stay on 0.1.
- No changes to the crate's API: 0.3.0's breaking changes (the database drivers, CSRF's `403`, fallbacks) don't touch it. Laravel's spans keep their names and targets, so the metrics are the same, and queries on the new database drivers still count as `db`.

## 0.1.0

- First release: a `Server-Timing` header that adds up each request's queries, cache operations, Redis commands, outgoing HTTP requests, mail and SMS, with your own metrics and a production allow-list.
