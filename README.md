# laravel-server-timing

A [`Server-Timing`](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Server-Timing) header for [Laravel Rust](https://laravel.com/rust), the counterpart of [beyondcode/laravel-server-timing](https://github.com/beyondcode/laravel-server-timing) for PHP. Laravel already traces each request's database queries, cache operations, Redis commands and outgoing HTTP requests (see [What's traced](https://laravel.com/rust/docs/tracing#whats-traced)). This crate adds them up for each request and sends them with the response, so the browser's devtools show where the time went, without a tracing backend.

Requires Rust 1.99 or newer and `laravel-rust` 0.2.0. The crate isn't on crates.io yet:

```toml
laravel-server-timing = { git = "https://github.com/riseno/laravel-server-timing" }
```

Register the provider in `src/app.rs`:

```rust
.with_providers(|providers| {
    providers.add(laravel_server_timing::ServerTimingServiceProvider);
})
```

Where `APP_DEBUG` is on or `APP_ENV` is `local`, each response of a `web` or `api` route now carries a header such as:

```http
Server-Timing: db;dur=12.3;desc="4 queries", cache;dur=1.1;desc="2 cache operations", http;dur=88.0;desc="1 HTTP request", render;dur=20.4, total;dur=140.2
```

In production it stays off unless you allow selected requests (see [Production](#production)).

## In the browser

Open the devtools' **Network** panel, pick a request, and open its **Timing** tab. Below the browser's own phases (queueing, connection, waiting for the server, download), a **Server Timing** section lists one row per metric: its description, or its name when it has none, a bar as long as its duration, and the duration in milliseconds. For the header above, Chrome shows five rows, `4 queries` at 12.30 ms, `2 cache operations` at 1.10 ms, `1 HTTP request` at 88.00 ms with the longest bar, `render` at 20.40 ms, and `total` at 140.20 ms:

```text
Server Timing                                       TIME
4 queries            ██                         12.30 ms
2 cache operations   ▏                           1.10 ms
1 HTTP request       ███████████████            88.00 ms
render               ███                        20.40 ms
total                ████████████████████████  140.20 ms
```

Pages can read the same metrics with `performance.getEntriesByType("navigation")[0].serverTiming`, or a resource's entry for a `fetch`, over HTTPS or on `localhost`. A page on another origin needs [`Timing-Allow-Origin`](#configuration).

## What's timed

| Metric | Laravel's spans | Description |
| --- | --- | --- |
| `db` | Each query, and each transaction's `BEGIN`, `COMMIT`, `ROLLBACK` and savepoint | `4 queries` |
| `cache` | Each cache operation, such as `cache.get` | `2 cache operations` |
| `redis` | Each Redis command or pipeline | `3 Redis commands` |
| `http` | Each attempt of an outgoing request, faked ones included | `1 HTTP request` |
| `mail` | Each mail rendered and sent | |
| `sms` | Each SMS sent | `1 SMS` |
| `total` | From the middleware to the response | |

A metric is left out when the request had none of its spans. Each metric sums its spans, so operations that ran at once, such as two requests joined, can add up to more than the time they took. A span inside another one counts once, as the outer one's: the query of the `database` cache store is cache time.

The middleware runs after the `web` and `api` groups' own middleware, so `total` starts once the session is started, and the session's own query or cache read isn't in the metrics. Laravel Rust 0.2.0 doesn't trace views, so time rendering with [`measure`](#your-own-metrics).

## Your own metrics

Time your own work with `measure`, `start` and `stop`, or with a `ServerTiming` taken as the handler's argument:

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

That adds `load_lines;dur=…;desc="load lines"`, `render;dur=…`, `fraud_check;dur=…;desc="fraud check"` and `region;desc="eu-west-1"` after Laravel's metrics. A request keeps its metrics by name, so timing a name again adds to its duration, and whatever is started and not stopped stops when the response is sent. `ServerTiming::current()` finds the request's metrics anywhere in the request, including tasks spawned with `laravel::task::spawn`, which carry the request's span. Outside a timed request, all of these do nothing, so the code that measures doesn't need to know whether timing is on.

## Production

The header tells anyone who reads the response how many queries and calls a page makes and how long they take, which helps an attacker time a blind SQL injection or find the slowest endpoint to flood. So requests are timed only where `APP_DEBUG` is on or `APP_ENV` is `local`. To time selected requests in production, give `ServerTimingConfig` an allow-list in `src/app.rs`:

```rust
use laravel_server_timing::ServerTimingConfig;

.with_config(|config, _| {
    config
        .section_mut::<ServerTimingConfig>()
        // Your staff, signed in.
        .allow_users(|user: &User| user.is_admin)
        // A cookie that your application set. The `web` group decrypts cookies, so a visitor can't
        // forge one.
        .allow(|request| request.cookie("server_timing").is_some());
})
```

A request is timed when any entry allows it. `allow_users` finds the signed-in user as `request.user()` does, which may take a query before timing starts. `allow` can check a header too, such as a token from your own config, but a header is easier to leak than a session. `SERVER_TIMING_ENABLED=false` switches timing off everywhere, the allow-list included, and `SERVER_TIMING_ENABLED=true` times every request, even in production.

Where no request may be timed, as in production without an allow-list, the provider adds neither the middleware nor the logging layer, and requests run as they would without the crate. With an allow-list, the layer is installed, and Laravel then opens its query, cache and HTTP spans on every request, as it does when it exports traces. Only the allowed requests are added up and get the header.

## Configuration

| Variable | Default | What it sets |
| --- | --- | --- |
| `SERVER_TIMING_ENABLED` | *unset* | `true` times every request, `false` none. Unset, every request where `APP_DEBUG` is on or `APP_ENV` is `local`, and the allowed ones elsewhere |
| `SERVER_TIMING_ALLOW_ORIGIN` | *none* | Sent as `Timing-Allow-Origin` with each timed response, so pages on other origins can read the timings, such as `https://app.example.com` or `*` |
| `SERVER_TIMING_MAX_METRICS` | `20` | The most metrics a response carries besides `total` |
| `SERVER_TIMING_MAX_LENGTH` | `2048` | The longest header, in bytes |

Set the fields of `ServerTimingConfig` in `with_config` to override the environment. An invalid value, such as an origin with a line break or a length that isn't a number, stops the application from starting, with the other problems it finds.

## Limits and escaping

- The metrics past `SERVER_TIMING_MAX_METRICS`, and those that don't fit in `SERVER_TIMING_MAX_LENGTH`, are left out from the last, and `total` is always sent. Proxies refuse responses whose headers outgrow a buffer, such as nginx's `proxy_buffer_size` of 4 or 8 KB for all of them, so keep the cap well below it. A request also keeps no more than `SERVER_TIMING_MAX_METRICS` of your own metrics while it's handled, so a loop that names a metric for each item can't grow without bound.
- A name is sent as a token: each character a token can't hold becomes `_`, and the name as you wrote it goes in the description, which devtools show.
- A description is sent as a quoted string: `"` and `\` are escaped, and line breaks, other control characters and non-ASCII characters become `?`, so a description can never end the header or start another one.
- Durations are in milliseconds, with one decimal.

## How it works

For a timed request, the middleware opens a `server_timing` span at `debug` around the rest of the request, and keeps the request's metrics in it. The layer follows Laravel's spans: `db_query` in `laravel::db`, `cache` in `laravel::cache`, `redis` in `laravel::redis`, `http_client` in `laravel::http::client`, `mail` in `laravel::mail` and `sms` in `laravel::sms`. When one opens inside a timed request's span, the layer notes the time, and when it closes, adds its duration to that request. It follows the span tree rather than the thread or the task, so requests handled at once never mix their timings, and work in a task spawned with `laravel::task::spawn` counts for the request that spawned it. A task spawned with `tokio::spawn` doesn't carry the span, so its work isn't counted, as it isn't in Laravel's traces either. When Laravel exports traces, timed requests show the `server_timing` span too.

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

The testing environment has `APP_DEBUG` on, so every request is timed. Keep these tests in a test file of their own, where each test installs the layer, because `tracing` caches whether anyone listens at each call site, which tests without the layer would decide for them. Add `tracing-subscriber = { version = "0.3", default-features = false, features = ["registry", "std"] }` to your dev-dependencies; it's already in Laravel's dependency tree.

## Not supported yet

- Views, which Laravel Rust 0.2.0 doesn't trace: time rendering with `measure`.
- The time before the middleware: the global middleware, starting the session and the CSRF check aren't in `total` or the metrics.
- Work after the response is sent, such as a streamed body, or a task still running.
- Each query as a metric of its own, or the slowest one: the metrics add up each kind.
- Queued jobs and console commands, which have no response to carry the header.
- Leaving Laravel's spans closed on the requests an allow-list doesn't time.

## Testing the crate

The unit tests sit next to the code they test: the header's format, escaping and caps, metrics kept by name and capped for each request, spans matched by target and name and counted once, and the environment's settings and what they time in each environment. `tests/requests.rs` sends requests through Laravel's test client, with SQLite, the in-memory cache and a faked HTTP client: queries, cache operations and HTTP requests grouped, a handler's own metrics, no header and no layer when timing is off, the production allow-list by header and by user, the caps, `Timing-Allow-Origin`, a route that adds the middleware again, and three requests whose queries interleave on one thread. `tests/parallel.rs` installs the application's own logging, as `serve` does, and sends twelve requests at once over four threads.

## License

MIT. See [LICENSE](LICENSE).
