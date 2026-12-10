# laravel-server-timing reference

Every public item is at the crate root, as `laravel_server_timing::name`. The [README](../README.md) shows how to use them, and [docs.rs](https://docs.rs/laravel-server-timing) has the full documentation.

- [Items](#items)
- [Configuration](#configuration)
- [Metrics and spans](#metrics-and-spans)
- [The header](#the-header)
- [How it works](#how-it-works)

## Items

| Item | What it does |
| --- | --- |
| `ServerTimingServiceProvider` | Reads `ServerTimingConfig`. Where any request may be timed, appends `server_timing` to the `web` and `api` groups and adds `layer()` to the logging. Elsewhere it adds nothing |
| `ServerTimingConfig` | The configuration section. Its fields are under [Configuration](#configuration) |
| `ServerTimingConfig::allow(f: impl Fn(&Request) -> bool)` | Times the requests `f` allows where timing is otherwise off. Each call adds an entry, and any entry can allow a request |
| `ServerTimingConfig::allow_users::<U>(f: impl Fn(&U) -> bool)` | Times the requests of the signed-in `U: Authenticatable` that `f` allows. Finding the user may take a query, before timing starts |
| `server_timing` | The middleware. Times the request when the config says to, and sends `Server-Timing`, plus `Timing-Allow-Origin` when set. A request that's timed already isn't timed again. Without the layer, nothing is timed |
| `layer()` | The `tracing` layer that adds Laravel's spans to the request they ran for. For a subscriber of your own, as in a test |
| `ServerTiming` | The request's metrics. A handler's argument (never rejected), or `ServerTiming::current()`. Outside a timed request, every method does nothing |
| `ServerTiming::add(name, duration)` | Adds `duration` to the metric `name` |
| `ServerTiming::describe(name, description)` | Sets the description of `name`, which needs no duration, such as a cache `miss` |
| `ServerTiming::start(name)`, `stop(name)` | Times `name` between the two. Whatever is still running when the response is sent stops then |
| `ServerTiming::measure(name, future).await` | Runs `future`, and adds the time it takes to `name` |
| `measure`, `start`, `stop` | The same as `ServerTiming::current()`'s methods |

## Configuration

`ServerTimingConfig` reads these. Set its fields in `with_config` to override the environment.

| Env var | Field | Default | What it sets |
| --- | --- | --- | --- |
| `SERVER_TIMING_ENABLED` | `enabled: Option<bool>` | unset | `true` times every request, `false` none, the allow-list included. Unset: every request where `APP_DEBUG` is on or `APP_ENV` is `local`, and the allowed ones elsewhere |
| `SERVER_TIMING_ALLOW_ORIGIN` | `timing_allow_origin: Option<HeaderValue>` | none | Sent as `Timing-Allow-Origin` with each timed response, so pages on other origins can read the timings, such as `https://app.example.com` or `*` |
| `SERVER_TIMING_MAX_METRICS` | `max_metrics: usize` | `20` | The most metrics a response carries besides `total`, and the most of your own a request keeps while it's handled |
| `SERVER_TIMING_MAX_LENGTH` | `max_length: usize` | `2048` | The longest header, in bytes |
| | `allow(..)`, `allow_users(..)` | none | The [allow-list](#items) |

An invalid value stops the application from starting, with the other problems it finds.

## Metrics and spans

Laravel's metrics come first, in this order, then yours in the order they were first named, then `total`.

| Metric | Span target | Span name |
| --- | --- | --- |
| `db` | `laravel::db` | `db_query` |
| `cache` | `laravel::cache` | `cache` |
| `redis` | `laravel::redis` | `redis` |
| `http` | `laravel::http::client` | `http_client` |
| `mail` | `laravel::mail` | `mail` |
| `sms` | `laravel::sms` | `sms` |

Each description counts the spans, such as `1 query` or `4 queries`, except that `mail` has none: a mail is rendered and sent in two spans, so a count would mislead. `total` runs from the middleware to the response.

A timed request runs in a span named `server_timing`, at `debug`, with the target `laravel_server_timing`.

## The header

- An entry is `name;dur=12.3;desc="..."`. A duration is in milliseconds, with one decimal. A metric that was only described has no `dur`.
- A name is sent as a token: each character a token can't hold becomes `_`, and an empty name becomes `metric`. When the name changed, the name as you wrote it is the description, unless the metric has one.
- A description is a quoted string: `"` and `\` are escaped, and line breaks, other control characters and non-ASCII characters become `?`.
- When not even `total` fits in `max_length`, the response has no header. The other caps are under [Limits](../README.md#limits).

## How it works

For a timed request, the middleware opens the `server_timing` span around the rest of the request, and keeps the request's metrics in it. When one of the spans above opens inside it, the layer notes the time, and when it closes, adds its duration to that request.

- The layer follows the span tree, not the thread or the task, so requests handled at once never mix their timings.
- A task spawned with `laravel::task::spawn` carries the request's span, so its work counts. One spawned with `tokio::spawn` doesn't, as it isn't in Laravel's traces either.
- When Laravel exports traces, timed requests show the `server_timing` span too.
