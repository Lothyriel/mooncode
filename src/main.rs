mod error;
mod fetcher;
mod lsp;
mod snippets;

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, header::CONTENT_SECURITY_POLICY},
    middleware::{self, Next},
    routing::{get, post},
};
use fetcher::PublicFetcher;
use lsp::{LspSessionManager, create_session, lsp_websocket};
use snippets::{SnippetStore, create_snippet, get_snippet, recover_snippet, update_snippet};
use std::{env, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tower_http::{services::ServeDir, trace::TraceLayer};
use tracing_subscriber::EnvFilter;

pub(crate) struct AppState {
    snippets: SnippetStore,
    sessions: LspSessionManager,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("mooncode=info,tower_http=info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let config = Config::from_env()?;
    let fetcher = PublicFetcher::new(
        config.definitions_cache_ttl,
        config.connect_timeout,
        config.request_timeout,
    );
    let snippets = SnippetStore::new(fetcher.clone(), config.snippet_ttl);
    snippets.spawn_cleanup();

    let state = Arc::new(AppState {
        snippets,
        sessions: LspSessionManager::new(
            config.tmp_root.clone(),
            config.lua_runtime.clone(),
            config.session_idle_ttl,
        ),
    });
    let app = build_router(state, config.static_dir.clone(), config.csp_header()?);

    let listener = tokio::net::TcpListener::bind(config.addr).await?;
    tracing::info!(addr = %config.addr, "Mooncode server listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

fn build_router(state: Arc<AppState>, static_dir: PathBuf, csp: HeaderValue) -> Router {
    let api = Router::new()
        .route("/snippets", post(create_snippet))
        .route("/snippets/recover", post(recover_snippet))
        .route("/snippets/{id}", get(get_snippet).put(update_snippet))
        .route("/sessions", post(create_session))
        .route("/sessions/{id}/lsp", get(lsp_websocket))
        .with_state(state);

    let index_file = tower_http::services::ServeFile::new(static_dir.join("index.html"));

    Router::new()
        .nest("/api", api)
        .route_service("/", index_file.clone())
        .route_service("/editor", index_file.clone())
        .route_service("/editor/{*path}", index_file)
        .fallback_service(ServeDir::new(static_dir))
        .layer(middleware::from_fn(move |request: Request, next: Next| {
            let csp = csp.clone();
            async move {
                let mut response = next.run(request).await;
                response.headers_mut().insert(CONTENT_SECURITY_POLICY, csp);
                response
            }
        }))
        .layer(TraceLayer::new_for_http())
}

#[derive(Clone)]
struct Config {
    addr: SocketAddr,
    connect_timeout: Duration,
    definitions_cache_ttl: Duration,
    lua_runtime: String,
    request_timeout: Duration,
    session_idle_ttl: Duration,
    snippet_ttl: Duration,
    static_dir: PathBuf,
    tmp_root: PathBuf,
}

impl Config {
    fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let cwd = env::current_dir()?;

        Ok(Self {
            addr: env::var("MOONCODE_ADDR")
                .unwrap_or_else(|_| "127.0.0.1:3000".to_string())
                .parse()?,
            connect_timeout: duration_from_env("MOONCODE_CONNECT_TIMEOUT_SECONDS", 5),
            definitions_cache_ttl: duration_from_env("MOONCODE_DEFINITIONS_CACHE_SECONDS", 10 * 60),
            lua_runtime: env::var("MOONCODE_LUA_RUNTIME").unwrap_or_else(|_| "Lua 5.4".to_string()),
            request_timeout: duration_from_env("MOONCODE_REQUEST_TIMEOUT_SECONDS", 15),
            session_idle_ttl: duration_from_env("MOONCODE_SESSION_IDLE_SECONDS", 5 * 60),
            snippet_ttl: duration_from_env("MOONCODE_SNIPPET_TTL_SECONDS", 24 * 60 * 60),
            static_dir: env::var("MOONCODE_STATIC_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| cwd.join("frontend/dist")),
            tmp_root: env::var("MOONCODE_TMP_ROOT")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("/tmp/mooncode")),
        })
    }

    fn csp_header(&self) -> Result<HeaderValue, Box<dyn std::error::Error>> {
        Ok(HeaderValue::from_static(
            "default-src 'self'; connect-src 'self' ws: wss:; script-src 'self' 'unsafe-inline' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; worker-src 'self' blob:",
        ))
    }
}

fn duration_from_env(name: &str, default_seconds: u64) -> Duration {
    env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or_else(|| Duration::from_secs(default_seconds))
}

async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(%error, "failed to install Ctrl-C handler");
    }
}
