use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use laravel::axum::extract::FromRequestParts;
use laravel::axum::http::request::Parts;
use laravel::http::HeaderValue;
use tracing::Span;
use tracing_subscriber::Registry;
use tracing_subscriber::registry::LookupSpan;

use crate::http::header::{self, Metric};
use crate::layer::KINDS;

/// The metrics of the request at hand, to add your own to its `Server-Timing` header.
///
/// Take it as a handler's argument, or get it with [`ServerTiming::current`]. In a request that
/// isn't timed it does nothing, so the code that measures doesn't need to know whether timing is
/// on. Metrics are kept by name: timing a name again adds to its duration.
///
/// ```no_run
/// use std::time::Duration;
/// use laravel_server_timing::ServerTiming;
///
/// async fn checkout(timing: ServerTiming) -> &'static str {
///     timing.start("pricing");
///     // ...
///     timing.stop("pricing");
///     timing.add("fraud check", Duration::from_millis(42));
///     timing.describe("region", "eu-west-1");
///
///     "ordered"
/// }
/// ```
#[derive(Debug, Clone, Default)]
pub struct ServerTiming(Option<Arc<Mutex<Timings>>>);

#[derive(Debug)]
struct Timings {
    started: Instant,
    max_metrics: usize,
    /// The time and count of each of [`KINDS`].
    kinds: [(Duration, usize); KINDS.len()],
    metrics: Vec<Metric>,
    running: Vec<(String, Instant)>,
}

impl ServerTiming {
    /// The metrics of the request this code runs for: in its handler, or in a task spawned with
    /// `laravel::task::spawn`, which carries the request's span. Outside a timed request, they do
    /// nothing.
    #[must_use]
    pub fn current() -> Self {
        Span::current()
            .with_subscriber(|(id, dispatch)| {
                let span = dispatch.downcast_ref::<Registry>()?.span(id)?;
                span.scope()
                    .find_map(|span| span.extensions().get::<Self>().cloned())
            })
            .flatten()
            .unwrap_or_default()
    }

    /// Starts timing the request that runs in `span`, or `None` when the layer that times it
    /// isn't installed.
    pub(crate) fn start_request(span: &Span, max_metrics: usize) -> Option<Self> {
        let timing = Self::new(max_metrics);
        span.with_subscriber(|(id, dispatch)| {
            let span = dispatch.downcast_ref::<Registry>()?.span(id)?;
            span.extensions_mut().insert(timing.clone());
            Some(())
        })
        .flatten()?;

        Some(timing)
    }

    fn new(max_metrics: usize) -> Self {
        Self(Some(Arc::new(Mutex::new(Timings {
            started: Instant::now(),
            max_metrics,
            kinds: Default::default(),
            metrics: Vec::new(),
            running: Vec::new(),
        }))))
    }

    pub(crate) fn is_on(&self) -> bool {
        self.0.is_some()
    }

    /// Adds `duration` to the metric `name`.
    pub fn add(&self, name: &str, duration: Duration) {
        if let Some(mut timings) = self.timings() {
            timings.add(name, duration);
        }
    }

    /// Describes the metric `name`, which needs no duration, such as a cache `miss` or the
    /// region that served the request.
    pub fn describe(&self, name: &str, description: &str) {
        if let Some(metric) = self
            .timings()
            .as_mut()
            .and_then(|timings| timings.metric(name))
        {
            metric.description = Some(description.to_owned());
        }
    }

    /// Starts timing `name` until [`stop`](Self::stop). Whatever is still running when the
    /// response is sent stops then.
    pub fn start(&self, name: &str) {
        let Some(mut timings) = self.timings() else {
            return;
        };
        timings.running.retain(|(running, _)| running != name);
        if timings.running.len() < timings.max_metrics {
            timings.running.push((name.to_owned(), Instant::now()));
        }
    }

    /// Stops timing `name`, and adds the time since [`start`](Self::start) to its metric.
    pub fn stop(&self, name: &str) {
        let Some(mut timings) = self.timings() else {
            return;
        };
        if let Some(index) = timings
            .running
            .iter()
            .position(|(running, _)| running == name)
        {
            let (name, started) = timings.running.swap_remove(index);
            timings.add(&name, started.elapsed());
        }
    }

    /// Runs `work`, and adds the time it takes to the metric `name`.
    pub async fn measure<T>(&self, name: &str, work: impl Future<Output = T>) -> T {
        let started = Instant::now();
        let output = work.await;
        self.add(name, started.elapsed());

        output
    }

    /// Adds an operation of the `kind`th of [`KINDS`].
    pub(crate) fn record(&self, kind: usize, duration: Duration) {
        if let Some(mut timings) = self.timings() {
            let (total, count) = &mut timings.kinds[kind];
            *total += duration;
            *count += 1;
        }
    }

    /// The header of the metrics so far, ending what's still running.
    pub(crate) fn header(&self, max_length: usize) -> Option<HeaderValue> {
        let mut timings = self.timings()?;
        let now = Instant::now();
        for (name, started) in std::mem::take(&mut timings.running) {
            timings.add(&name, now - started);
        }
        let metrics: Vec<_> = KINDS
            .iter()
            .zip(timings.kinds)
            .filter(|(_, (_, count))| *count > 0)
            .map(|(kind, (duration, count))| Metric {
                name: kind.metric.to_owned(),
                duration: Some(duration),
                description: kind.describe(count),
            })
            .chain(timings.metrics.iter().cloned())
            .collect();

        header::header(
            &metrics,
            now - timings.started,
            timings.max_metrics,
            max_length,
        )
    }

    fn timings(&self) -> Option<MutexGuard<'_, Timings>> {
        Some(
            self.0
                .as_ref()?
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

impl Timings {
    fn add(&mut self, name: &str, duration: Duration) {
        if let Some(metric) = self.metric(name) {
            *metric.duration.get_or_insert_default() += duration;
        }
    }

    /// The metric `name`, added when there's room for it.
    fn metric(&mut self, name: &str) -> Option<&mut Metric> {
        let index = match self.metrics.iter().position(|metric| metric.name == name) {
            Some(index) => index,
            None if self.metrics.len() < self.max_metrics => {
                self.metrics.push(Metric {
                    name: name.to_owned(),
                    duration: None,
                    description: None,
                });
                self.metrics.len() - 1
            }
            None => return None,
        };

        self.metrics.get_mut(index)
    }
}

/// The request's metrics, as a handler's argument.
impl<S: Send + Sync> FromRequestParts<S> for ServerTiming {
    type Rejection = Infallible;

    async fn from_request_parts(_parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::current())
    }
}

/// Runs `work`, and adds the time it takes to the metric `name` of the request it runs for.
///
/// ```no_run
/// # async fn render_invoice() -> String { String::new() }
/// # async fn example() {
/// let html = laravel_server_timing::measure("render", render_invoice()).await;
/// # }
/// ```
pub async fn measure<T>(name: &str, work: impl Future<Output = T>) -> T {
    ServerTiming::current().measure(name, work).await
}

/// Starts timing `name` for the request at hand, until [`stop`]. See [`ServerTiming::start`].
pub fn start(name: &str) {
    ServerTiming::current().start(name);
}

/// Stops timing `name` for the request at hand. See [`ServerTiming::stop`].
pub fn stop(name: &str) {
    ServerTiming::current().stop(name);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header without `total`, whose time varies.
    fn metrics(timing: &ServerTiming) -> String {
        let header = timing.header(4096).unwrap();
        let header = header.to_str().unwrap();

        header[..header.rfind("total;").unwrap()]
            .trim_end_matches(", ")
            .to_owned()
    }

    #[test]
    fn metrics_add_up_by_name_after_the_operations() {
        let timing = ServerTiming::new(20);
        timing.add("fraud check", Duration::from_millis(40));
        timing.describe("region", "eu-west-1");
        timing.add("fraud check", Duration::from_millis(2));
        timing.record(0, Duration::from_millis(3));
        timing.record(0, Duration::from_millis(4));
        timing.record(3, Duration::from_millis(80));

        assert_eq!(
            metrics(&timing),
            r#"db;dur=7.0;desc="2 queries", http;dur=80.0;desc="1 HTTP request", fraud_check;dur=42.0;desc="fraud check", region;desc="eu-west-1""#
        );
    }

    #[test]
    fn what_was_started_and_not_stopped_ends_with_the_header() {
        let timing = ServerTiming::new(20);
        timing.start("encode");
        timing.stop("encode");
        timing.stop("never started");
        timing.start("unfinished");

        let metrics = metrics(&timing);
        let names: Vec<_> = metrics
            .split(", ")
            .map(|metric| metric.split(';').next().unwrap())
            .collect();
        assert_eq!(names, ["encode", "unfinished"], "{metrics}");
        assert!(metrics.contains("unfinished;dur="), "{metrics}");
    }

    #[test]
    fn a_request_keeps_at_most_the_cap_of_its_own_metrics() {
        let timing = ServerTiming::new(3);
        for i in 0..100 {
            timing.add(&format!("step {i}"), Duration::from_millis(1));
            timing.start(&format!("running {i}"));
        }

        let timings = timing.timings().unwrap();
        assert_eq!(timings.metrics.len(), 3);
        assert_eq!(timings.running.len(), 3);
    }

    #[laravel::test]
    async fn outside_a_timed_request_nothing_is_kept() {
        let timing = ServerTiming::current();
        timing.add("render", Duration::from_millis(1));
        timing.start("render");

        assert!(!timing.is_on());
        assert_eq!(timing.measure("render", async { 7 }).await, 7);
        assert_eq!(measure("render", async { 8 }).await, 8);
        assert!(timing.header(4096).is_none());
    }
}
