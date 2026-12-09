use std::fmt;
use std::future::{Future, ready};
use std::pin::Pin;
use std::sync::Arc;

use laravel::auth::Authenticatable;
use laravel::config::Section;
use laravel::config::app::App;
use laravel::http::{HeaderValue, Request};

type AllowFuture<'a> = Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

/// Says whether a request may be timed where timing is otherwise off.
type Allow = Arc<dyn for<'a> Fn(&'a Request) -> AllowFuture<'a> + Send + Sync>;

/// Which requests are timed, and the limits of their header.
///
/// Timing headers tell anyone who reads them how long your queries and calls take, so by default
/// requests are timed only where `APP_DEBUG` is on or `APP_ENV` is `local`. Elsewhere, as in
/// production, only the requests that [`allow`](Self::allow) or [`allow_users`](Self::allow_users)
/// let through are timed. Set fields in `with_config` to override the environment.
#[derive(Clone, Section)]
pub struct ServerTimingConfig {
    /// `true` times every request, and `false` none, not even the allowed ones. Unset, it follows
    /// `APP_DEBUG` and `APP_ENV`.
    #[env("SERVER_TIMING_ENABLED")]
    pub enabled: Option<bool>,
    /// The origins whose pages may read the timings of a cross-origin request, sent as
    /// `Timing-Allow-Origin`, such as `https://app.example.com` or `*`.
    #[env("SERVER_TIMING_ALLOW_ORIGIN")]
    pub timing_allow_origin: Option<HeaderValue>,
    /// The most metrics a response carries besides `total`, and keeps while it's handled.
    #[env("SERVER_TIMING_MAX_METRICS", default = 20)]
    pub max_metrics: usize,
    /// The longest `Server-Timing` header, in bytes. The metrics that don't fit are left out,
    /// from the last. Proxies such as nginx refuse a response whose headers outgrow a buffer of
    /// 4 or 8 KB.
    #[env("SERVER_TIMING_MAX_LENGTH", default = 2048)]
    pub max_length: usize,
    allow: Vec<Allow>,
}

impl ServerTimingConfig {
    /// Times the requests `allow` returns `true` for, where timing is otherwise off, as in
    /// production. On routes in the `web` group, cookies are already decrypted, so a cookie that
    /// your application set is one a visitor can't forge:
    ///
    /// ```no_run
    /// # let mut config = laravel_server_timing::ServerTimingConfig::default();
    /// config.allow(|request| request.cookie("server_timing").is_some());
    /// ```
    ///
    /// Each call adds to the allow-list, and a request is timed when any entry allows it.
    pub fn allow<F>(&mut self, allow: F) -> &mut Self
    where
        F: Fn(&Request) -> bool + Send + Sync + 'static,
    {
        self.allow
            .push(allowing(move |request| Box::pin(ready(allow(request)))));
        self
    }

    /// Times the requests of the signed-in users of type `U` that `allow` returns `true` for,
    /// where timing is otherwise off, as in production:
    ///
    /// ```no_run
    /// # #[derive(Clone)] struct User { id: i64, admin: bool }
    /// # impl laravel::auth::Authenticatable for User {
    /// #     type Id = i64;
    /// #     fn auth_id(&self) -> i64 { self.id }
    /// #     fn auth_password(&self) -> Option<&laravel::hash::PasswordHash> { None }
    /// #     fn remember_token(&self) -> Option<&str> { None }
    /// # }
    /// # let mut config = laravel_server_timing::ServerTimingConfig::default();
    /// config.allow_users(|user: &User| user.admin);
    /// ```
    ///
    /// Finding the user may take a query, which runs before timing starts.
    pub fn allow_users<U, F>(&mut self, allow: F) -> &mut Self
    where
        U: Authenticatable,
        F: Fn(&U) -> bool + Send + Sync + 'static,
    {
        let allow = Arc::new(allow);
        self.allow.push(allowing(move |request| {
            let allow = Arc::clone(&allow);
            Box::pin(async move {
                let user = request.user::<U>().await.ok().flatten();
                user.is_some_and(|user| allow(&user))
            })
        }));
        self
    }

    /// Whether any request of the application may be timed.
    pub(crate) fn is_on(&self, app: &App) -> bool {
        self.every_request(app).unwrap_or(!self.allow.is_empty())
    }

    /// Whether to time `request`.
    pub(crate) async fn times(&self, app: &App, request: &Request) -> bool {
        if let Some(every) = self.every_request(app) {
            return every;
        }
        for allow in &self.allow {
            if allow(request).await {
                return true;
            }
        }

        false
    }

    /// `Some(true)` when every request is timed, `Some(false)` when none is, and `None` when
    /// the allow-list decides.
    fn every_request(&self, app: &App) -> Option<bool> {
        match self.enabled {
            Some(enabled) => Some(enabled),
            None if app.debug || app.env.is_local() => Some(true),
            None => None,
        }
    }
}

impl fmt::Debug for ServerTimingConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerTimingConfig")
            .field("enabled", &self.enabled)
            .field("timing_allow_origin", &self.timing_allow_origin)
            .field("max_metrics", &self.max_metrics)
            .field("max_length", &self.max_length)
            .field("allow", &self.allow.len())
            .finish()
    }
}

/// Gives the closure the signature of an [`Allow`], which inference doesn't find by itself.
fn allowing<F>(allow: F) -> Allow
where
    F: for<'a> Fn(&'a Request) -> AllowFuture<'a> + Send + Sync + 'static,
{
    Arc::new(allow)
}

#[cfg(test)]
mod tests {
    use laravel::config::Env;

    use super::*;

    fn read(variables: &[(&str, &str)]) -> (ServerTimingConfig, App) {
        let env = Env::from_iter(variables.iter().copied());

        (ServerTimingConfig::from_env(&env), App::from_env(&env))
    }

    #[test]
    fn the_defaults_time_nothing_in_production() {
        let (config, app) = read(&[]);

        assert_eq!(config.enabled, None);
        assert_eq!(config.timing_allow_origin, None);
        assert_eq!(config.max_metrics, 20);
        assert_eq!(config.max_length, 2048);
        assert!(app.env.is_production());
        assert!(!config.is_on(&app));
    }

    #[test]
    fn debug_or_local_time_every_request() {
        for variables in [&[("APP_DEBUG", "true")][..], &[("APP_ENV", "local")]] {
            let (config, app) = read(variables);
            assert_eq!(config.every_request(&app), Some(true), "{variables:?}");
        }
    }

    #[test]
    fn the_allow_list_turns_timing_on_unless_it_is_switched_off() {
        let (mut config, app) = read(&[]);
        config.allow(|_| true);
        assert!(config.is_on(&app));
        assert_eq!(config.every_request(&app), None);

        let (mut config, app) = read(&[("SERVER_TIMING_ENABLED", "false"), ("APP_DEBUG", "true")]);
        config.allow(|_| true);
        assert!(!config.is_on(&app));

        let (config, app) = read(&[("SERVER_TIMING_ENABLED", "true")]);
        assert_eq!(config.every_request(&app), Some(true));
    }

    #[test]
    fn the_limits_and_origin_come_from_the_environment() {
        let (config, _) = read(&[
            ("SERVER_TIMING_ALLOW_ORIGIN", "https://app.example.com"),
            ("SERVER_TIMING_MAX_METRICS", "5"),
            ("SERVER_TIMING_MAX_LENGTH", "512"),
        ]);

        assert_eq!(
            config.timing_allow_origin.unwrap(),
            "https://app.example.com"
        );
        assert_eq!(config.max_metrics, 5);
        assert_eq!(config.max_length, 512);
    }

    #[test]
    fn a_bad_value_stops_the_application_from_starting() {
        let env = Env::from_iter([
            (
                "SERVER_TIMING_ALLOW_ORIGIN",
                "https://a.example\nSet-Cookie: x",
            ),
            ("SERVER_TIMING_MAX_LENGTH", "a lot"),
        ]);
        let _ = ServerTimingConfig::from_env(&env);
        let problems = env.validate().unwrap_err().to_string();

        assert!(
            problems.contains("SERVER_TIMING_ALLOW_ORIGIN"),
            "{problems}"
        );
        assert!(problems.contains("SERVER_TIMING_MAX_LENGTH"), "{problems}");
    }
}
