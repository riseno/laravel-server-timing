//! Requests on many threads at once, through the logging the application installs, as `serve`
//! does. Alone in its test binary, since the logging is the process's.

use laravel::testing::prelude::*;
use laravel_server_timing::ServerTimingServiceProvider;

async fn queries(Params(count): Params<u32>) -> laravel::Result<&'static str> {
    for _ in 0..count {
        laravel::db::query!("SELECT 1").scalar::<i64>().await?;
        tokio::task::yield_now().await;
    }
    laravel_server_timing::start(&format!("request {count}"));

    Ok("done")
}

#[test]
fn parallel_requests_keep_their_own_timings() {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("LOG_LEVEL", "error")
        .with_env("DB_CONNECTION", "sqlite")
        .with_env(
            "DATABASE_URL",
            format!(
                "sqlite://{}/server-timing-parallel.sqlite?mode=rwc",
                env!("CARGO_TARGET_TMPDIR")
            ),
        )
        .with_providers(|providers| {
            providers.add(ServerTimingServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/queries/{count}", queries);
            });
        })
        .create();
    let _logging = app.init_logging().unwrap();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let requests: Vec<_> = (1..=12)
            .map(|count| {
                let app = app.clone();
                tokio::spawn(async move { (count, app.get(format!("/queries/{count}")).await) })
            })
            .collect();

        for request in requests {
            let (count, response) = request.await.unwrap();
            let header = response.header("server-timing").unwrap();
            let noun = if count == 1 { "query" } else { "queries" };
            assert!(
                header.starts_with("db;dur=")
                    && header.contains(&format!(r#";desc="{count} {noun}", request_{count};dur="#)),
                "{header}"
            );
            assert_eq!(header.matches("request_").count(), 1, "{header}");
        }
    });
}
