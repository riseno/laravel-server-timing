use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

use crate::{ServerTimingConfig, layer, server_timing};

/// Times requests as [`ServerTimingConfig`] says, and sends where their time went in a
/// `Server-Timing` header.
///
/// Register it in `src/app.rs`:
///
/// ```no_run
/// use laravel::Application;
///
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(laravel_server_timing::ServerTimingServiceProvider);
/// });
/// # let _ = app;
/// ```
///
/// Where no request may be timed, as in production without an allow-list, it adds neither the
/// middleware nor the logging layer, so requests cost what they would without it.
#[derive(Debug, Clone, Copy, Default)]
pub struct ServerTimingServiceProvider;

impl ServiceProvider for ServerTimingServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));

        let config = app.config();
        if !config.section::<ServerTimingConfig>().is_on(&config.app) {
            return;
        }
        app.middleware()
            .web(|web| {
                web.append(server_timing);
            })
            .api(|api| {
                api.append(server_timing);
            });
        app.logging().layer(layer());
    }
}
