# laravel-server-timing

A [`Server-Timing`](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Server-Timing) header for [Laravel Rust](https://laravel.com/rust), so the browser's devtools show where each request's time went, as [beyondcode/laravel-server-timing](https://github.com/beyondcode/laravel-server-timing) does for PHP.

## Why

Laravel already traces each request's queries, cache operations, Redis commands and outgoing HTTP requests (see [What's traced](https://laravel.com/rust/docs/tracing#whats-traced)). This crate adds them up for each request and sends them with the response, so you see them in devtools without a tracing backend.

## Requirements

Rust 1.99 or newer and `laravel-rust` 0.7.0. For `laravel-rust` 0.5, use `laravel-server-timing = "0.4"`; for 0.4, use `laravel-server-timing = "0.3"`; for 0.3, use `"0.2"`; for 0.2, use `"0.1"`.

## Install

```toml
laravel-server-timing = "0.5"
```

## At a glance

```rust
use laravel_server_timing::{self as server_timing, ServerTiming, ServerTimingConfig};

// src/app.rs: time each web and api request where APP_DEBUG is on or APP_ENV is local.
providers.add(server_timing::ServerTimingServiceProvider);

// A route outside the web and api groups.
route.post("/hooks/stripe", hook).middleware(server_timing::server_timing);

// Your own metrics, anywhere in a timed request.
let lines = server_timing::measure("load lines", load_lines()).await?;
server_timing::start("render");
server_timing::stop("render");

// Or with the handler's `timing: ServerTiming` argument.
timing.add("fraud check", started.elapsed());
timing.describe("region", "eu-west-1");

// with_config: time selected requests in production too.
config
    .section_mut::<ServerTimingConfig>()
    .allow_users(|user: &User| user.is_admin)
    .allow(|request| request.cookie("server_timing").is_some());
```

Every setting, metric and public item is in [docs/api.md](docs/api.md), and on [docs.rs](https://docs.rs/laravel-server-timing).

## Contents

- [Setting up](#setting-up)
- [Reading the timings](#reading-the-timings)
- [What's timed](#whats-timed)
- [Your own metrics](#your-own-metrics)
- [Production](#production)
- [Configuration](#configuration)
- [Testing your app](#testing-your-app)
- [Limits](#limits)
- [Testing the crate](#testing-the-crate)

## Setting up

Register the provider, and each `web` and `api` response carries its timings where `APP_DEBUG` is on or `APP_ENV` is `local`.

```rust
// src/app.rs
.with_providers(|providers| {
    providers.add(laravel_server_timing::ServerTimingServiceProvider);
})
```

```http
Server-Timing: db;dur=12.3;desc="4 queries", cache;dur=1.1;desc="2 cache operations", http;dur=88.0;desc="1 HTTP request", render;dur=20.4, total;dur=140.2
```

The provider appends the `server_timing` middleware to both groups, after their own middleware. A route outside them adds it itself:

```rust
route.post("/hooks/stripe", hook).middleware(laravel_server_timing::server_timing);
```

In production, requests aren't timed unless you allow them (see [Production](#production)).

## Reading the timings

Devtools show the header in the **Network** panel: pick a request and open its **Timing** tab.

```text
Server Timing                                       TIME
4 queries            ██                         12.30 ms
2 cache operations   ▏                           1.10 ms
1 HTTP request       ███████████████            88.00 ms
render               ███                        20.40 ms
total                ████████████████████████  140.20 ms
```

Each row is a metric's description, or its name when it has none, with its duration. Pages read the same metrics with `performance.getEntriesByType("navigation")[0].serverTiming`, or a resource's entry for a `fetch`, over HTTPS or on `localhost`. A page on another origin needs `SERVER_TIMING_ALLOW_ORIGIN` (see [Configuration](#configuration)).

## What's timed

Each metric adds up one kind of Laravel's spans for the request, and is left out when the request had none.

| Metric | What it adds up | Description |
| --- | --- | --- |
| `db` | Each query, and each transaction's `BEGIN`, `COMMIT`, `ROLLBACK` and savepoint | `4 queries` |
| `cache` | Each cache operation, such as `cache.get` | `2 cache operations` |
| `redis` | Each Redis command or pipeline | `3 Redis commands` |
| `http` | Each attempt of an outgoing request, faked ones included | `1 HTTP request` |
| `mail` | Each mail rendered and sent | |
| `sms` | Each SMS sent | `1 SMS` |
| `total` | From the middleware to the response | |

- Operations that ran at once, such as two requests joined, can add up to more than the time they took.
- A span inside another one counts once, as the outer one's: the query of the `database` cache store is cache time.
- `total` starts after the groups' own middleware, so the session's query or cache read isn't in it.
- Work in a task spawned with `laravel::task::spawn` counts for its request; a `tokio::spawn` task's doesn't. [How it works](docs/api.md#how-it-works) explains why.

## Your own metrics

Time your own work with `measure`, `start` and `stop`, or with a `ServerTiming` taken as the handler's argument.

```rust
use std::time::Instant;

use laravel_server_timing::{self as server_timing, ServerTiming};

async fn invoice(timing: ServerTiming) -> laravel::Result<String> {
    let lines = server_timing::measure("load lines", load_lines()).await?;

    server_timing::start("render");
    let html = render(&lines);
    server_timing::stop("render");

    let started = Instant::now();
    check_for_fraud(&lines).await?;
    timing.add("fraud check", started.elapsed());
    timing.describe("region", "eu-west-1");

    Ok(html)
}
```

That adds `load_lines;dur=…;desc="load lines"`, `render;dur=…`, `fraud_check;dur=…;desc="fraud check"` and `region;desc="eu-west-1"` after Laravel's metrics.

- Metrics are kept by name, so timing a name again adds to its duration.
- Whatever is started and not stopped stops when the response is sent.
- `ServerTiming::current()` finds the request's metrics anywhere in it, including tasks spawned with `laravel::task::spawn`.
- Outside a timed request, all of these do nothing, so the code that measures doesn't need to know whether timing is on.

## Production

To time selected requests in production, give `ServerTimingConfig` an allow-list in `src/app.rs`.

```rust
use laravel_server_timing::ServerTimingConfig;

.with_config(|config, _| {
    config
        .section_mut::<ServerTimingConfig>()
        // Your staff, signed in.
        .allow_users(|user: &User| user.is_admin)
        // A cookie your application set. The `web` group decrypts cookies, so a visitor can't
        // forge one.
        .allow(|request| request.cookie("server_timing").is_some());
})
```

The header tells anyone who reads it how many queries and calls a page makes and how long they take, which helps an attacker time a blind SQL injection or find the slowest endpoint to flood. That's why timing is off by default where `APP_DEBUG` is off and `APP_ENV` isn't `local`.

- A request is timed when any entry allows it.
- `allow_users` finds the signed-in user as `request.user()` does, which may take a query before timing starts.
- `allow` can check a header too, such as a token from your own config, but a header is easier to leak than a session.
- Without an allow-list, the provider adds neither the middleware nor the logging layer, and requests run as they would without the crate.
- With one, the layer is installed, and Laravel opens its query, cache and HTTP spans on every request, as it does when it exports traces. Only the allowed requests are added up and get the header.

## Configuration

Four environment variables change what's timed and how big the header gets; [docs/api.md](docs/api.md#configuration) has each one's default.

```ini
# Off everywhere, the allow-list included. `true` times every request, even in production.
SERVER_TIMING_ENABLED=false
```

`SERVER_TIMING_ALLOW_ORIGIN` lets pages on other origins read the timings, and `SERVER_TIMING_MAX_METRICS` and `SERVER_TIMING_MAX_LENGTH` cap the header. Fields set on `ServerTimingConfig` in `with_config` override the environment. An invalid value, such as an origin with a line break or a length that isn't a number, stops the application from starting.

## Testing your app

The header makes a handy check that a page doesn't make more queries than it should. A test's application doesn't install its logging, so install the layer in the test:

```rust
use tracing_subscriber::layer::SubscriberExt;

#[laravel::test]
async fn the_report_runs_four_queries(app: Application) {
    let subscriber = tracing_subscriber::registry().with(laravel_server_timing::layer());
    let _logging = tracing::subscriber::set_default(subscriber);

    let response = app.get("/report").await;

    response.assert_header_contains("server-timing", r#"desc="4 queries""#);
}
```

- The testing environment has `APP_DEBUG` on, so every request is timed.
- Keep these tests in a test file of their own, where each test installs the layer: `tracing` caches whether anyone listens at each call site, and tests without the layer would decide that for them.
- Add `tracing-subscriber = { version = "0.3", default-features = false, features = ["registry", "std"] }` to your dev-dependencies. It's already in Laravel's dependency tree.

## Limits

- **Caps.** A response carries at most `SERVER_TIMING_MAX_METRICS` metrics in `SERVER_TIMING_MAX_LENGTH` bytes, dropping from the last, and always sends `total`. Keep the length well below your proxy's header buffer, such as nginx's `proxy_buffer_size` of 4 or 8 KB. A request also keeps no more than `SERVER_TIMING_MAX_METRICS` of your own metrics while it's handled.
- **Escaping.** A name that a header token can't hold has those characters sent as `_`, with the name as you wrote it in the description. A description can never end the header or start another one. [The header](docs/api.md#the-header) has the rules.

Not supported yet:

- Views, which Laravel Rust 0.7.0 doesn't trace: time rendering with `measure`.
- The time before the middleware: the global middleware, starting the session and the CSRF check.
- Work after the response is sent, such as a streamed body, or a task still running.
- Each query as a metric of its own, or the slowest one: the metrics add up each kind.
- Queued jobs and console commands, which have no response to carry the header.
- Leaving Laravel's spans closed on the requests an allow-list doesn't time.

## Testing the crate

Unit tests sit next to the code they test. `tests/requests.rs` sends requests through Laravel's test client with SQLite, the in-memory cache and a faked HTTP client, and `tests/parallel.rs` sends twelve requests at once over four threads through the application's own logging.

## License

MIT. See [LICENSE](LICENSE).
