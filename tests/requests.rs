//! Requests through Laravel's test client. A test's application doesn't install its logging, so
//! each test installs the crate's layer, as production logging does. They share a file because
//! `tracing` caches whether anyone listens at each call site, which tests without the layer would
//! decide for them.

use std::time::Duration;

use laravel::auth::Authenticatable;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::http::client;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_server_timing::{ServerTiming, ServerTimingConfig, ServerTimingServiceProvider};
use tracing_subscriber::layer::SubscriberExt;

#[derive(Debug, Clone)]
struct User {
    id: i64,
    admin: bool,
}

impl Authenticatable for User {
    type Id = i64;

    fn auth_id(&self) -> i64 {
        self.id
    }

    fn auth_password(&self) -> Option<&PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        None
    }
}

async fn report() -> laravel::Result<&'static str> {
    for _ in 0..4 {
        laravel::db::query!("SELECT 1").scalar::<i64>().await?;
    }
    laravel::cache::put("rate", 1.1, 5.minutes()).await?;
    laravel::cache::get::<f64>("rate").await?;
    client::get("https://rates.example.com/eur").await?;

    Ok("report")
}

async fn custom(timing: ServerTiming) -> &'static str {
    laravel_server_timing::measure("render view", tokio::time::sleep(Duration::from_millis(5)))
        .await;
    laravel_server_timing::start("encode");
    laravel_server_timing::stop("encode");
    laravel_server_timing::start("unfinished");
    timing.add("fraud check", Duration::from_millis(40));
    timing.describe("region", "eu-west-1");

    "custom"
}

async fn queries(Params(count): Params<u32>) -> laravel::Result<String> {
    let work = async {
        for _ in 0..count {
            laravel::db::query!("SELECT 1").scalar::<i64>().await?;
            tokio::task::yield_now().await;
        }
        laravel::Result::<()>::Ok(())
    };
    laravel_server_timing::measure(&format!("request {count}"), work).await?;

    Ok(format!("{count} queries"))
}

async fn many(timing: ServerTiming) -> &'static str {
    for step in 0..50 {
        timing.add(&format!("step {step}"), Duration::from_millis(1));
    }

    "many"
}

async fn ping() -> &'static str {
    "pong"
}

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", "sqlite")
        .with_env(
            "DATABASE_URL",
            format!(
                "sqlite://{}/server-timing.sqlite?mode=rwc",
                env!("CARGO_TARGET_TMPDIR")
            ),
        )
        .with_providers(|providers| {
            providers.add(ServerTimingServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/report", report);
                route.get("/custom", custom);
                route.get("/queries/{count}", queries);
                route.get("/many", many);
                // The groups' middleware times it already.
                route
                    .get("/twice", ping)
                    .middleware(laravel_server_timing::server_timing);
            });
            routing.api(|route| {
                route.get("/ping", ping);
            });
        })
}

fn production() -> ApplicationBuilder {
    configure()
        .with_env("APP_ENV", "production")
        .with_env("APP_DEBUG", "false")
}

/// Installs the crate's layer on this thread, as the application's logging does.
fn follow_logging() -> tracing::subscriber::DefaultGuard {
    tracing::subscriber::set_default(
        tracing_subscriber::registry().with(laravel_server_timing::layer()),
    )
}

/// How many layers the application gives its logging.
fn log_layers(app: &Application) -> usize {
    let debug = format!("{app:?}");
    let (_, layers) = debug
        .split_once("LogLayers { layers: ")
        .expect("the application shows its log layers");

    layers[..layers.find(',').unwrap()].parse().unwrap()
}

/// The response's metrics, each by its name.
fn metrics(response: &TestResponse) -> Vec<(String, String)> {
    let header = response
        .header("server-timing")
        .expect("the response is timed");

    header
        .split(", ")
        .map(|metric| {
            let (name, params) = metric.split_once(';').unwrap_or((metric, ""));
            (name.to_owned(), params.to_owned())
        })
        .collect()
}

fn names(response: &TestResponse) -> Vec<String> {
    metrics(response)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

fn params<'a>(metrics: &'a [(String, String)], name: &str) -> &'a str {
    &metrics
        .iter()
        .find(|(metric, _)| metric == name)
        .unwrap_or_else(|| panic!("no {name} in {metrics:?}"))
        .1
}

/// A metric's duration, in milliseconds.
fn duration(params: &str) -> f64 {
    let duration = params
        .split(';')
        .find_map(|param| param.strip_prefix("dur="))
        .unwrap_or_else(|| panic!("no duration in {params}"));

    duration.parse().unwrap()
}

#[laravel::test]
async fn queries_cache_operations_and_outgoing_requests_are_grouped() {
    let _logging = follow_logging();
    let app = configure().create();
    assert_eq!(log_layers(&app), 1);

    app.scope(async || {
        let _http = client::fake().with("rates.example.com/*", json!({ "rate": 1.1 }));
        let response = app.get("/report").await;
        response.assert_ok();
        println!(
            "Server-Timing: {}",
            response.header("server-timing").unwrap()
        );

        assert_eq!(names(&response), ["db", "cache", "http", "total"]);
        let metrics = metrics(&response);
        assert!(params(&metrics, "db").ends_with(r#";desc="4 queries""#));
        assert!(params(&metrics, "cache").ends_with(r#";desc="2 cache operations""#));
        assert!(params(&metrics, "http").ends_with(r#";desc="1 HTTP request""#));
        let parts = ["db", "cache", "http"].map(|name| duration(params(&metrics, name)));
        assert!(parts.iter().sum::<f64>() <= duration(params(&metrics, "total")) + 0.3);
        response.assert_header_missing("timing-allow-origin");
    })
    .await;

    // The `api` group is timed too.
    let response = app.get("/api/ping").await;
    assert_eq!(names(&response), ["total"]);
}

#[laravel::test]
async fn a_handler_adds_its_own_metrics() {
    let _logging = follow_logging();
    let app = configure().create();

    let response = app.get("/custom").await;

    assert_eq!(
        names(&response),
        [
            "render_view",
            "encode",
            "fraud_check",
            "region",
            "unfinished",
            "total"
        ]
    );
    let metrics = metrics(&response);
    let render = params(&metrics, "render_view");
    assert!(render.ends_with(r#";desc="render view""#), "{render}");
    assert!(duration(render) >= 5.0, "{render}");
    assert_eq!(
        params(&metrics, "fraud_check"),
        r#"dur=40.0;desc="fraud check""#
    );
    assert_eq!(params(&metrics, "region"), r#"desc="eu-west-1""#);
    assert!(params(&metrics, "unfinished").starts_with("dur="));
}

#[laravel::test]
async fn off_means_no_header_and_no_layer() {
    let _logging = follow_logging();
    let off = [
        // The tests' default `testing` environment, without debug.
        configure().with_env("APP_DEBUG", "false").create(),
        configure()
            .with_env("SERVER_TIMING_ENABLED", "false")
            .create(),
        production().create(),
    ];

    for app in off {
        assert_eq!(log_layers(&app), 0);
        let response = app.get("/queries/2").await;
        response.assert_ok();
        response.assert_header_missing("server-timing");
        app.get("/api/ping")
            .await
            .assert_header_missing("server-timing");
    }

    let on = production()
        .with_env("SERVER_TIMING_ENABLED", "true")
        .create();
    assert_eq!(log_layers(&on), 1);
    on.get("/api/ping")
        .await
        .assert_header_present("server-timing");
}

#[laravel::test]
async fn in_production_only_the_allowed_requests_are_timed() {
    let _logging = follow_logging();
    let app = production()
        .with_config(|config, _| {
            config
                .section_mut::<ServerTimingConfig>()
                .allow(|request| request.header("x-server-timing") == Some("let-me-see"))
                .allow_users(|user: &User| user.admin);
        })
        .create();
    let admin = User { id: 1, admin: true };
    let customer = User {
        id: 2,
        admin: false,
    };

    for request in [
        app.get("/queries/1"),
        app.get("/queries/1").header("x-server-timing", "guess"),
        app.get("/queries/1").acting_as(&customer),
    ] {
        request.await.assert_header_missing("server-timing");
    }
    for request in [
        app.get("/queries/1")
            .header("x-server-timing", "let-me-see"),
        app.get("/queries/1").acting_as(&admin),
    ] {
        let response = request.await;
        assert_eq!(names(&response), ["db", "request_1", "total"]);
    }

    // Switched off, not even the allowed requests are timed.
    let off = production()
        .with_env("SERVER_TIMING_ENABLED", "false")
        .with_config(|config, _| {
            config.section_mut::<ServerTimingConfig>().allow(|_| true);
        })
        .create();
    assert_eq!(log_layers(&off), 0);
    off.get("/queries/1")
        .await
        .assert_header_missing("server-timing");
}

#[laravel::test]
async fn the_header_keeps_to_its_caps() {
    let _logging = follow_logging();

    let app = configure()
        .with_env("SERVER_TIMING_MAX_METRICS", "5")
        .create();
    let response = app.get("/many").await;
    assert_eq!(
        names(&response),
        ["step_0", "step_1", "step_2", "step_3", "step_4", "total"]
    );

    let app = configure()
        .with_env("SERVER_TIMING_MAX_LENGTH", "120")
        .create();
    let response = app.get("/many").await;
    let header = response.header("server-timing").unwrap();
    assert!(header.len() <= 120, "{header}");
    assert!(
        header.starts_with(r#"step_0;dur=1.0;desc="step 0", "#),
        "{header}"
    );
    assert_eq!(names(&response).last().unwrap(), "total");
}

#[laravel::test]
async fn a_request_is_timed_once_when_its_route_adds_the_middleware_again() {
    let _logging = follow_logging();
    let app = configure().create();

    let response = app.get("/twice").await;

    assert_eq!(
        response.headers().get_all("server-timing").iter().count(),
        1
    );
    assert_eq!(names(&response), ["total"]);
}

#[laravel::test]
async fn cross_origin_pages_may_read_the_timings() {
    let _logging = follow_logging();
    let app = configure()
        .with_env("SERVER_TIMING_ALLOW_ORIGIN", "https://app.example.com")
        .create();

    app.get("/api/ping")
        .await
        .assert_header("timing-allow-origin", "https://app.example.com");
}

#[laravel::test]
async fn concurrent_requests_keep_their_own_timings() {
    let _logging = follow_logging();
    let app = configure().create();

    // Each request yields after every query, so their queries interleave on this thread.
    let (one, two, three) = tokio::join!(
        app.get("/queries/1").into_future(),
        app.get("/queries/2").into_future(),
        app.get("/queries/3").into_future(),
    );

    for (count, response) in [(1, one), (2, two), (3, three)] {
        let metrics = metrics(&response);
        let noun = if count == 1 { "query" } else { "queries" };
        assert!(
            params(&metrics, "db").ends_with(&format!(r#";desc="{count} {noun}""#)),
            "{metrics:?}"
        );
        assert_eq!(
            names(&response),
            ["db", &format!("request_{count}"), "total"]
        );
    }
}
