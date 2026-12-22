#![recursion_limit = "256"]

shadow_rs::shadow!(build);

pub mod session_store;
mod web;

#[derive(serde::Deserialize, Debug, Clone)]
pub struct Config {
    #[serde(alias = "leptos_site_addr")]
    pub host_addr: String,
    pub database_url: String,
    pub github_client_id: oauth2::ClientId,
    pub github_client_secret: oauth2::ClientSecret,
    pub facebook_client_id: oauth2::ClientId,
    pub facebook_client_secret: oauth2::ClientSecret,
    pub base_url: String,
    pub local_client_id: oauth2::ClientId,
    pub local_client_secret: oauth2::ClientSecret,
    pub local_base_url: String,
    #[serde(alias = "leptos_site_root")]
    pub local_dist_path: String,
}

#[derive(Clone)]
#[cfg(not(feature = "local"))]
struct CanonicalBaseUrl(String);

#[cfg(not(feature = "local"))]
async fn redirect_to_canonical_host(
    axum::extract::State(CanonicalBaseUrl(base_url)): axum::extract::State<CanonicalBaseUrl>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let Ok(base_uri) = base_url.parse::<axum::http::Uri>() else {
        return next.run(req).await;
    };
    let Some(canonical_authority) = base_uri.authority().map(|authority| authority.as_str()) else {
        return next.run(req).await;
    };
    let request_authority = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|host| host.to_str().ok());

    if request_authority == Some(canonical_authority) {
        return next.run(req).await;
    }

    let Some(scheme) = base_uri.scheme_str() else {
        return next.run(req).await;
    };
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|path_and_query| path_and_query.as_str())
        .unwrap_or("/");
    let redirect_to = format!("{scheme}://{canonical_authority}{path_and_query}");

    (
        axum::http::StatusCode::PERMANENT_REDIRECT,
        [(axum::http::header::LOCATION, redirect_to)],
    )
        .into_response()
}

pub async fn create_app(
    config: Config,
    pool: sqlx::sqlite::SqlitePool,
    session_store: crate::session_store::SqliteStore,
) -> Result<axum::Router, anyhow::Error> {
    use leptos_axum::LeptosRoutes;

    let leptos_options = leptos::config::get_configuration(None)
        .map(|conf| conf.leptos_options)
        .unwrap_or_else(|_| {
            leptos::config::LeptosOptions::builder()
                .output_name("frontend")
                .site_root(config.local_dist_path.clone())
                .site_pkg_dir("pkg")
                .build()
        });
    let mut session_layer = tower_sessions::SessionManagerLayer::new(session_store.clone())
        .with_same_site(tower_sessions::cookie::SameSite::Lax)
        .with_expiry(tower_sessions::Expiry::OnInactivity(
            std::time::Duration::from_secs(7 * 24 * 60 * 60).try_into()?,
        ));
    if cfg!(feature = "local") {
        session_layer = session_layer.with_secure(false);
    } else {
        // 本番環境で有効にする
        session_layer = session_layer.with_secure(true).with_http_only(true);
    }

    let backend_settings = if cfg!(feature = "local") {
        let fake_github_browser_base_url = format!("{}/fake-github", config.local_base_url);
        let fake_github_server_base_url = format!("{}/fake-github", config.base_url);
        let fake_facebook_browser_base_url = format!("{}/fake-facebook", config.local_base_url);
        let fake_facebook_server_base_url = format!("{}/fake-facebook", config.base_url);
        web::login::BackendSettings {
            facebook_client_id: config.facebook_client_id.clone(),
            facebook_client_secret: config.facebook_client_secret.clone(),
            facebook_auth_url: format!("{fake_facebook_browser_base_url}/v20.0/dialog/oauth"),
            facebook_token_url: format!("{fake_facebook_server_base_url}/v20.0/oauth/access_token"),
            facebook_user_url: format!("{fake_facebook_server_base_url}/v20.0/me"),
            github_client_id: config.local_client_id.clone(),
            github_client_secret: config.local_client_secret.clone(),
            github_auth_url: format!("{fake_github_browser_base_url}/login/oauth/authorize"),
            github_token_url: format!("{fake_github_server_base_url}/login/oauth/access_token"),
            github_user_url: format!("{fake_github_server_base_url}/user"),
            base_url: config.local_base_url.clone(),
        }
    } else {
        web::login::BackendSettings {
            facebook_client_id: config.facebook_client_id.clone(),
            facebook_client_secret: config.facebook_client_secret.clone(),
            facebook_auth_url: web::login::facebook::AUTH_URL.to_string(),
            facebook_token_url: web::login::facebook::TOKEN_URL.to_string(),
            facebook_user_url: web::login::facebook::USER_URL.to_string(),
            github_client_id: config.github_client_id.clone(),
            github_client_secret: config.github_client_secret.clone(),
            github_auth_url: web::login::github::AUTH_URL.to_string(),
            github_token_url: web::login::github::TOKEN_URL.to_string(),
            github_user_url: web::login::github::USER_URL.to_string(),
            base_url: config.base_url.clone(),
        }
    };

    let backend = web::login::Backend::new(pool.clone(), backend_settings);
    let site_root = std::path::PathBuf::from(&*leptos_options.site_root);
    let app_pkg_dir = site_root.join(&*leptos_options.site_pkg_dir);
    let web_state = crate::web::State::new(config.clone(), pool, leptos_options.clone())?;
    let app_routes = leptos_axum::generate_route_list_with_exclusions(
        app::App,
        Some(
            leptos::server_fn::axum::server_fn_paths()
                .map(|(path, _)| path.to_string())
                .collect(),
        ),
    );

    // tower_governor's per_* is the interval after which ONE quota element is
    // replenished: per_second(20) would allow one request every 20 seconds.
    // 20 requests/second is per_millisecond(50).
    let governor_conf = tower_governor::governor::GovernorConfigBuilder::default()
        .key_extractor(tower_governor::key_extractor::SmartIpKeyExtractor)
        .per_millisecond(50)
        .burst_size(40)
        .finish()
        .expect("valid api rate limit config");
    let governor_limiter = governor_conf.limiter().clone();
    std::thread::spawn(move || {
        let interval = std::time::Duration::from_secs(60);
        loop {
            std::thread::sleep(interval);
            tracing::debug!(
                storage_size = governor_limiter.len(),
                "api rate limiter cleanup"
            );
            governor_limiter.retain_recent();
        }
    });

    let mut app = axum::Router::new()
        .route(
            "/api/{*fn_name}",
            axum::routing::post(crate::web::server_fn::server_fn)
                .layer(tower_governor::GovernorLayer::new(governor_conf)),
        )
        .leptos_routes_with_handler(app_routes, crate::web::app::app_shell)
        .nest_service("/app/pkg", tower_http::services::ServeDir::new(app_pkg_dir))
        .route_service(
            "/river-lines.geojson",
            tower_http::services::ServeFile::new(site_root.join("river-lines.geojson")),
        )
        .layer(tower_http::cors::CorsLayer::very_permissive())
        .route("/admin", axum::routing::get(crate::web::admin::admin))
        .route(
            "/admin/apply",
            axum::routing::post(crate::web::admin::admin_apply),
        )
        .route(
            "/admin/delete_waypoints",
            axum::routing::post(crate::web::admin::admin_delete_waypoints),
        )
        .route(
            "/login/github",
            axum::routing::post(crate::web::login::github::login),
        )
        .route(
            "/oauth/callback/github",
            axum::routing::get(crate::web::login::github::callback),
        )
        .route(
            "/login/facebook",
            axum::routing::post(crate::web::login::facebook::login),
        )
        .route(
            "/oauth/callback/facebook",
            axum::routing::get(crate::web::login::facebook::callback),
        )
        .route("/logout", axum::routing::post(crate::web::login::logout))
        .route(
            "/version",
            axum::routing::get(|| async { build::CLAP_LONG_VERSION }),
        )
        .fallback(crate::web::handler_404)
        .layer(axum_login::AuthManagerLayerBuilder::new(backend, session_layer).build())
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(tower_default_headers::DefaultHeadersLayer::new({
            let mut default_headers = axum::http::header::HeaderMap::new();
            default_headers.insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::header::HeaderValue::from_static("no-store"),
            );
            default_headers
        }))
        .with_state(web_state);
    #[cfg(feature = "local")]
    {
        app = app.nest("/fake-github", crate::web::fake_github::router());
        app = app.nest("/fake-facebook", crate::web::fake_facebook::router());
    }
    #[cfg(not(feature = "local"))]
    {
        app = app.layer(axum::middleware::from_fn_with_state(
            CanonicalBaseUrl(config.base_url.clone()),
            redirect_to_canonical_host,
        ));
    }

    Ok(app)
}

#[cfg(test)]
mod config_tests {
    use super::Config;

    #[test]
    fn config_reads_leptos_env_aliases() {
        let config = envy::from_iter::<_, Config>(
            [
                ("LEPTOS_SITE_ADDR", "127.0.0.1:18080"),
                ("DATABASE_URL", "sqlite::memory:"),
                ("GITHUB_CLIENT_ID", "github-client"),
                ("GITHUB_CLIENT_SECRET", "github-secret"),
                ("FACEBOOK_CLIENT_ID", "facebook-client"),
                ("FACEBOOK_CLIENT_SECRET", "facebook-secret"),
                ("BASE_URL", "http://localhost:18080"),
                ("LOCAL_CLIENT_ID", "local-client"),
                ("LOCAL_CLIENT_SECRET", "local-secret"),
                ("LOCAL_BASE_URL", "http://localhost:18080"),
                ("LEPTOS_SITE_ROOT", "target/site"),
            ]
            .map(|(key, value)| (key.to_string(), value.to_string())),
        )
        .expect("config should deserialize from leptos aliases");

        assert_eq!(config.host_addr, "127.0.0.1:18080");
        assert_eq!(config.local_dist_path, "target/site");
    }

    #[test]
    fn config_rejects_duplicate_env_aliases() {
        let result = envy::from_iter::<_, Config>(
            [
                ("HOST_ADDR", "0.0.0.0:8080"),
                ("LEPTOS_SITE_ADDR", "127.0.0.1:18080"),
                ("DATABASE_URL", "sqlite::memory:"),
                ("GITHUB_CLIENT_ID", "github-client"),
                ("GITHUB_CLIENT_SECRET", "github-secret"),
                ("FACEBOOK_CLIENT_ID", "facebook-client"),
                ("FACEBOOK_CLIENT_SECRET", "facebook-secret"),
                ("BASE_URL", "http://localhost:18080"),
                ("LOCAL_CLIENT_ID", "local-client"),
                ("LOCAL_CLIENT_SECRET", "local-secret"),
                ("LOCAL_BASE_URL", "http://localhost:18080"),
                ("LOCAL_DIST_PATH", "dist"),
                ("LEPTOS_SITE_ROOT", "target/site"),
            ]
            .map(|(key, value)| (key.to_string(), value.to_string())),
        );

        assert!(result.is_err());
    }
}
