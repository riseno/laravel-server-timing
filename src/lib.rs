//! A `Server-Timing` header for Laravel Rust, so the browser's devtools show where a request's
//! time went, as beyondcode/laravel-server-timing does for PHP.
//!
//! [`ServerTimingServiceProvider`] adds the [`server_timing`] middleware to the `web` and `api`
//! groups, and the logging [`layer`] that adds up the spans Laravel already traces: database
//! queries, cache operations, Redis commands, outgoing HTTP requests, mail and SMS. Each response
//! carries their time and count, your own metrics, and the `total`:
//!
//! ```text
//! Server-Timing: db;dur=12.3;desc="4 queries", cache;dur=1.1;desc="2 cache operations", http;dur=88.0;desc="1 HTTP request", total;dur=140.2
//! ```
//!
//! Add your own with [`measure`], [`start`] and [`stop`], or with a handler's [`ServerTiming`].
//! [`ServerTimingConfig`] times requests only where `APP_DEBUG` is on or `APP_ENV` is `local`,
//! unless an allow-list lets one through, because the header tells anyone how long your
//! application takes. Where no request may be timed, the provider adds nothing.

mod config;
mod header;
mod layer;
mod middleware;
mod provider;
mod timing;

pub use config::ServerTimingConfig;
pub use layer::layer;
pub use middleware::server_timing;
pub use provider::ServerTimingServiceProvider;
pub use timing::{ServerTiming, measure, start, stop};
