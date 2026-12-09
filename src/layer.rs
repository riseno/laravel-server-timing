use std::time::Instant;

use tracing::span::{Attributes, Id};
use tracing::subscriber::Interest;
use tracing::{Metadata, Span, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{LevelFilter, dynamic_filter_fn};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

use crate::ServerTiming;

/// The spans Laravel runs an operation in, and the metric each adds its time to.
pub(crate) struct Kind {
    target: &'static str,
    span: &'static str,
    pub(crate) metric: &'static str,
    /// What one of them is called, and more than one, to describe how many there were. Devtools
    /// show the description in place of the name, so it says what they are. A mail is rendered
    /// and sent in two spans, so its count would mislead.
    nouns: Option<(&'static str, &'static str)>,
}

impl Kind {
    pub(crate) fn describe(&self, count: usize) -> Option<String> {
        let (one, many) = self.nouns?;

        Some(format!("{count} {}", if count == 1 { one } else { many }))
    }
}

/// The target of the span a timed request runs in.
const TARGET: &str = env!("CARGO_CRATE_NAME");

/// The metrics a request's own operations add up to, in the header's order.
pub(crate) const KINDS: [Kind; 6] = [
    Kind {
        target: "laravel::db",
        span: "db_query",
        metric: "db",
        nouns: Some(("query", "queries")),
    },
    Kind {
        target: "laravel::cache",
        span: "cache",
        metric: "cache",
        nouns: Some(("cache operation", "cache operations")),
    },
    Kind {
        target: "laravel::redis",
        span: "redis",
        metric: "redis",
        nouns: Some(("Redis command", "Redis commands")),
    },
    Kind {
        target: "laravel::http::client",
        span: "http_client",
        metric: "http",
        nouns: Some(("HTTP request", "HTTP requests")),
    },
    Kind {
        target: "laravel::mail",
        span: "mail",
        metric: "mail",
        nouns: None,
    },
    Kind {
        target: "laravel::sms",
        span: "sms",
        metric: "sms",
        nouns: Some(("SMS", "SMS")),
    },
];

/// The `tracing` layer that adds the time of each query, cache operation, Redis command, outgoing
/// request, mail and SMS to the metrics of the request it ran for.
///
/// It follows those spans only inside the span of a request that the middleware times, and lets
/// other requests' spans pass. A span inside another one's time counts once, as that one's: the
/// query of a cache in the database is cache time. Once it's installed, Laravel opens its
/// operation spans in every request, as it does when it exports traces, since `tracing` asks the
/// layer at each span whether it wants it.
///
/// [`ServerTimingServiceProvider`](crate::ServerTimingServiceProvider) adds it to the
/// application's logging when timing is on. Add it yourself where that logging isn't installed,
/// as in a test:
///
/// ```
/// use tracing_subscriber::layer::SubscriberExt;
///
/// let subscriber = tracing_subscriber::registry().with(laravel_server_timing::layer());
/// let _installed = tracing::subscriber::set_default(subscriber);
/// ```
pub fn layer<S>() -> impl Layer<S> + Send + Sync + 'static
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    let callsites = |metadata: &'static Metadata<'static>| {
        if is_request_span(metadata) || kind(metadata).is_some() {
            Interest::sometimes()
        } else {
            Interest::never()
        }
    };
    // This layer sees only the timed requests' spans and their operations, so an operation that
    // has a current span here runs for a timed request. Other layers' callsites reach the filter
    // too, so it checks the metadata first.
    let timed = |metadata: &Metadata<'_>, cx: &Context<'_, S>| {
        is_request_span(metadata) || (kind(metadata).is_some() && cx.lookup_current().is_some())
    };

    TimingLayer.with_filter(
        dynamic_filter_fn(timed)
            .with_callsite_filter(callsites)
            // The operation spans are at `debug`, and so is the request's.
            .with_max_level_hint(LevelFilter::DEBUG),
    )
}

/// The span a timed request runs in, whose [`ServerTiming`] its operations add to.
pub(crate) fn request_span() -> Span {
    tracing::debug_span!(target: TARGET, "server_timing")
}

fn is_request_span(metadata: &Metadata<'_>) -> bool {
    metadata.is_span() && metadata.target() == TARGET && metadata.name() == "server_timing"
}

struct TimingLayer;

/// A timed operation: the request it runs for, its kind, and when it began.
struct Open {
    timing: ServerTiming,
    kind: usize,
    started: Instant,
}

impl<S> Layer<S> for TimingLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let Some(kind) = kind(attributes.metadata()) else {
            return;
        };
        let Some(span) = ctx.span(id) else {
            return;
        };
        // The parent this layer sees is the request's span, or an operation whose time this one
        // is part of.
        let timing = span
            .parent()
            .and_then(|parent| parent.extensions().get::<ServerTiming>().cloned());
        if let Some(timing) = timing {
            span.extensions_mut().insert(Open {
                timing,
                kind,
                started: Instant::now(),
            });
        }
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(&id) else {
            return;
        };
        let Some(open) = span.extensions_mut().remove::<Open>() else {
            return;
        };
        open.timing.record(open.kind, open.started.elapsed());
    }
}

/// The index in [`KINDS`] of the operation a span runs.
fn kind(metadata: &Metadata<'_>) -> Option<usize> {
    if !metadata.is_span() {
        return None;
    }

    KINDS
        .iter()
        .position(|kind| metadata.name() == kind.span && metadata.target() == kind.target)
}

#[cfg(test)]
mod tests {
    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    fn installed() -> tracing::subscriber::DefaultGuard {
        tracing::subscriber::set_default(tracing_subscriber::registry().with(layer()))
    }

    /// The header's metrics, without their durations, which vary.
    fn metrics(timing: &ServerTiming) -> Vec<String> {
        let header = timing.header(4096).unwrap();

        header
            .to_str()
            .unwrap()
            .split(", ")
            .map(|metric| {
                let parts: Vec<_> = metric
                    .split(';')
                    .filter(|part| !part.starts_with("dur="))
                    .collect();
                parts.join(";")
            })
            .collect()
    }

    #[test]
    fn a_timed_request_counts_each_operation_once() {
        let _installed = installed();
        let request = request_span();
        let timing = ServerTiming::start_request(&request, 20).unwrap();

        tracing::debug_span!(target: "laravel::db", "db_query").in_scope(|| {});
        request.in_scope(|| {
            tracing::debug_span!(target: "laravel::db", "db_query").in_scope(|| {});
            tracing::info_span!("app::report").in_scope(|| {
                tracing::debug_span!(target: "laravel::db", "db_query").in_scope(|| {});
            });
            // A cache in the database runs its query inside the cache's span.
            tracing::debug_span!(target: "laravel::cache", "cache").in_scope(|| {
                tracing::debug_span!(target: "laravel::db", "db_query").in_scope(|| {});
            });
            tracing::debug_span!(target: "laravel::cache", "other").in_scope(|| {});
        });

        assert_eq!(
            metrics(&timing),
            [
                r#"db;desc="2 queries""#,
                r#"cache;desc="1 cache operation""#,
                "total"
            ]
        );
    }

    #[test]
    fn spans_are_matched_by_target_and_name() {
        let _installed = installed();
        let request = request_span();

        assert_eq!(request.metadata().map(is_request_span), Some(true));
        assert_eq!(
            tracing::debug_span!(target: "laravel::db", "db_query")
                .metadata()
                .and_then(kind),
            Some(0)
        );
        assert_eq!(
            tracing::debug_span!(target: "app", "db_query")
                .metadata()
                .and_then(kind),
            None
        );
        assert_eq!(KINDS[0].describe(1).as_deref(), Some("1 query"));
        assert_eq!(KINDS[0].describe(4).as_deref(), Some("4 queries"));
        assert_eq!(KINDS[4].describe(2), None);
    }
}
