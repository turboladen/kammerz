use axum::extract::State;
use axum::routing::{MethodRouter, get, post};
use axum::{Json, Router};
use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde_json::{Value, json};
use tower_governor::GovernorLayer;
use tower_governor::governor::GovernorConfigBuilder;
use tower_governor::key_extractor::{KeyExtractor, PeerIpKeyExtractor, SmartIpKeyExtractor};

use crate::AppState;
use crate::auth::{handlers, rate_limit};
use crate::error::{AppError, AppResult};

pub mod backup;
pub mod cameras;
pub mod development;
pub mod film_stocks;
pub mod import;
pub mod labs;
pub mod lens_mounts;
pub mod lenses;
pub mod rolls;
pub mod search;
pub mod settings;
pub mod shots;
pub mod stats;

pub fn create_router(state: AppState) -> Router {
    // Per-IP brute-force guard, scoped to the login route only (logout/me/business
    // routes are untouched). The key-extractor choice depends on whether we trust a
    // reverse proxy's `X-Forwarded-For`; both branches erase to the same
    // `MethodRouter<AppState>`. See `auth::rate_limit` for the rationale/constants.
    let login_route = if state.config.trust_proxy {
        login_route(SmartIpKeyExtractor)
    } else {
        login_route(PeerIpKeyExtractor)
    };

    // The billable Anthropic import endpoints are rate-limited with the same
    // per-IP scheme as login (kammerz-vlyu.14); the extractor choice tracks
    // trust-proxy mode identically. Both branches erase to `Router<AppState>`.
    let import_routes = if state.config.trust_proxy {
        import::router(SmartIpKeyExtractor)
    } else {
        import::router(PeerIpKeyExtractor)
    };

    Router::<AppState>::new()
        .route("/api/health", get(health))
        .route("/api/auth/login", login_route)
        .route("/api/auth/logout", post(handlers::logout))
        .route("/api/auth/me", get(handlers::me))
        .nest("/api/cameras", cameras::router())
        .nest("/api/maintenance", cameras::maintenance_router())
        .nest("/api/lenses", lenses::router())
        .nest("/api/lens-mounts", lens_mounts::router())
        .nest("/api/film-stocks", film_stocks::router())
        .nest("/api/labs", labs::router())
        .nest("/api/rolls", rolls::router())
        .nest("/api/shots", shots::router())
        .nest("/api/development", development::router())
        .nest("/api/search", search::router())
        .nest("/api/stats", stats::router())
        .nest("/api/settings", settings::router())
        .nest("/api/import", import_routes)
        .nest("/api/backup", backup::router())
        .with_state(state)
}

/// Build the `POST /api/auth/login` route with the brute-force rate limiter
/// attached, keyed by `extractor`. Generic over the key extractor so
/// `create_router` can pick `PeerIpKeyExtractor` (the default — peer socket IP)
/// or `SmartIpKeyExtractor` (X-Forwarded-For aware, for trust-proxy mode) without
/// duplicating the route/limiter setup; the resulting `MethodRouter<AppState>`
/// type is identical either way. See `auth::rate_limit` for the tuning constants
/// and `on_governor_error` for the error envelope.
fn login_route<K>(extractor: K) -> MethodRouter<AppState>
where
    // axum's `MethodRouter::layer` requires the layered service to be
    // `Send + Sync + 'static`; the governor layer holds the extractor and an
    // `Arc<RateLimiter<K::Key, ...>>`, so both `K` and its key type inherit those
    // bounds. Both concrete extractors we use (Peer/Smart) and their `IpAddr` key
    // satisfy them.
    K: KeyExtractor + Send + Sync + 'static,
    K::Key: Send + Sync,
{
    let limiter = GovernorLayer::new(
        GovernorConfigBuilder::default()
            .burst_size(rate_limit::LOGIN_BURST_SIZE)
            .per_second(rate_limit::LOGIN_REPLENISH_SECONDS)
            .key_extractor(extractor)
            .finish()
            .expect("login rate-limit config is valid"),
    )
    .error_handler(rate_limit::on_governor_error);

    post(handlers::login).layer(limiter)
}

/// Health check must complete its DB probe within this budget. The pool is
/// max=min=1 (src/db.rs), so a long-held connection would otherwise make the
/// probe wait out sqlx's 30s acquire timeout; a saturated-but-alive server is
/// reported unhealthy by design — a probe that hangs 30s is useless to the
/// systemd/uptime watchdog, and `just deploy` already gives up after 2s.
const HEALTH_DB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

async fn health(State(db): State<DatabaseConnection>) -> AppResult<Json<Value>> {
    // Liveness probe used by systemd/uptime monitors, CI readiness, and
    // `just deploy`. Accepting the TCP connection isn't enough: the DB file can
    // vanish if the NAS data dir is unmounted, leaving the process up but unable
    // to serve. Run a real round-trip query (NOT `ping()`, whose sqlx-sqlite
    // handler just confirms the worker thread is alive without touching the DB)
    // so a dead/unreachable database reports 503. The CI/deploy probes use
    // `curl -f`, so a non-2xx correctly fails readiness instead of a misleading
    // healthy 200.
    match tokio::time::timeout(HEALTH_DB_TIMEOUT, db.execute_unprepared("SELECT 1")).await {
        Err(_elapsed) => {
            return Err(AppError::ServiceUnavailable(
                "health DB check timed out".to_string(),
            ));
        }
        Ok(Err(e)) => {
            return Err(AppError::ServiceUnavailable(format!(
                "database check failed: {e}"
            )));
        }
        Ok(Ok(_)) => {}
    }

    // `version` identifies which build a deployment is running (the binary is
    // installed on a remote NAS, so the log line alone isn't always reachable);
    // `build` is the SHA `just deploy` greps for to confirm the new binary is
    // the one answering — keep both fields and their names stable.
    //
    // Exposing build/version on the UNAUTHENTICATED health endpoint is a
    // deliberate, reviewed decision (kammerz-vlyu.24): `just deploy` polls this
    // to verify the deployed SHA, and this is a single-user LAN/VPN app where the
    // precise-fingerprint / targeted-CVE risk is low and accepted. Do NOT drop or
    // auth-gate these fields to "harden" the endpoint — that silently breaks
    // deploy verification.
    Ok(Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "build": env!("KAMMERZ_BUILD_SHA"),
    })))
}
