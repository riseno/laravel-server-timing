use laravel::http::header::HeaderName;
use laravel::http::{Next, Request, Response, middleware};
use tracing::Instrument;

use crate::layer::request_span;
use crate::{ServerTiming, ServerTimingConfig};

const SERVER_TIMING: HeaderName = HeaderName::from_static("server-timing");
const TIMING_ALLOW_ORIGIN: HeaderName = HeaderName::from_static("timing-allow-origin");

/// Times the request, when [`ServerTimingConfig`] says to, and sends its metrics in the
/// response's `Server-Timing` header. `total` is the time from this middleware to the response.
///
/// A timed request runs in a `server_timing` span at `debug`, whose operations the logging
/// [`layer`](crate::layer()) adds up. Without the layer, the request isn't timed.
///
/// [`ServerTimingServiceProvider`](crate::ServerTimingServiceProvider) adds it to the `web` and
/// `api` groups when timing is on, after their own middleware, so the allow-list can check the
/// signed-in user. Add it to routes outside them yourself:
///
/// ```no_run
/// # async fn hook() -> &'static str { "ok" }
/// # fn routes(route: &mut laravel::routing::Router) {
/// route.post("/hooks/stripe", hook).middleware(laravel_server_timing::server_timing);
/// # }
/// ```
#[middleware]
pub async fn server_timing(request: Request, next: Next) -> Response {
    let config = laravel::config();
    let settings = config.section::<ServerTimingConfig>();
    // A request that's timed already is the outer middleware's to answer.
    if ServerTiming::current().is_on() || !settings.times(&config.app, &request).await {
        return next.run(request).await;
    }
    let span = request_span();
    let Some(timing) = ServerTiming::start_request(&span, settings.max_metrics) else {
        return next.run(request).await;
    };

    let mut response = next.run(request).instrument(span).await;
    let headers = response.headers_mut();
    if let Some(value) = timing.header(settings.max_length) {
        headers.append(SERVER_TIMING, value);
    }
    if let Some(origin) = &settings.timing_allow_origin {
        headers.insert(TIMING_ALLOW_ORIGIN, origin.clone());
    }

    response
}
