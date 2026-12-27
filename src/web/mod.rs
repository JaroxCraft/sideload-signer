//! HTTP: pages, the JSON API, resumable uploads and the public install links.

mod api;
mod assets;
mod auth;
mod error;
mod install;
mod openapi;
mod pages;
mod settings;
mod setup;
mod uploads;

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde::Serialize;
use tower_http::compression::CompressionLayer;
use utoipa::{OpenApi, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::services::Services;
use auth::Auth;
use error::{Error, Result};

pub use auth::hash_password;

/// What every request needs. The login can change while the site runs (from the settings page), so
/// handlers read it at the moment they need it.
pub struct Site {
    pub services: Arc<Services>,
    auth: RwLock<Arc<Auth>>,
    /// Held while settings are saved, so the login always follows the settings that were saved last.
    saving: Mutex<()>,
    /// Pages reload themselves when their files change, and apps can be read before signing is set up.
    pub development: bool,
    pub asset_version: String,
    uploads: uploads::Uploads,
    /// Checking a password is slow on purpose; only a few run at once so they cannot tie up the server.
    login_checks: tokio::sync::Semaphore,
}

type Shared = Arc<Site>;

impl Site {
    fn auth(&self) -> Arc<Auth> {
        self.auth.read().unwrap().clone()
    }

    /// Signing is not set up, but the development server still lets apps be uploaded and read.
    fn inspection_only(&self) -> bool {
        self.development && !self.services.ready()
    }

    fn require_signing(&self) -> Result<()> {
        if self.services.ready() {
            Ok(())
        } else {
            Err(Error::conflict("Finish configuring signing in Settings first."))
        }
    }
}

/// Who is asking and over what, with forwarded headers believed only from configured proxies.
#[derive(Clone, Copy)]
struct Client {
    address: IpAddr,
    https: bool,
}

fn client(site: &Site, headers: &HeaderMap, peer: IpAddr) -> Client {
    let active = site.services.active();
    let trusted = |address: IpAddr| active.settings.trusted_proxies.iter().any(|network| network.contains(address));
    let peer = peer.to_canonical();
    if !trusted(peer) {
        return Client { address: peer, https: false };
    }
    // Every proxy appends the address it saw, so the last one that is not a proxy is the client.
    let forwarded = headers.get_all("x-forwarded-for").iter().filter_map(|value| value.to_str().ok());
    let chain: Vec<IpAddr> =
        forwarded.flat_map(|value| value.split(',')).filter_map(|part| part.trim().parse().ok()).collect();
    let address = chain.iter().rev().copied().find(|address| !trusted(*address)).unwrap_or(peer);
    let https = headers.get("x-forwarded-proto").is_some_and(|value| value == "https");
    Client { address, https }
}

pub fn app(services: Arc<Services>, development: bool) -> std::io::Result<Router> {
    let auth = Auth::new(&services.active().settings)?;
    let site = Arc::new(Site {
        uploads: uploads::Uploads::new(services.active().settings.uploads_dir()),
        services,
        auth: RwLock::new(Arc::new(auth)),
        saving: Mutex::new(()),
        development,
        asset_version: if development { "dev".into() } else { assets::version() },
        login_checks: tokio::sync::Semaphore::new(2),
    });
    // Routes and their documentation are collected together, so neither can be forgotten.
    let documented = OpenApiRouter::with_openapi(openapi::Introduction::openapi());
    let (api, mut description) = documented.merge(api::routes()).merge(uploads::routes()).split_for_parts();
    let (install, more) = install::routes(&site).split_for_parts();
    let (health, rest) = OpenApiRouter::new().routes(routes!(get_health)).split_for_parts();
    description.merge(more);
    description.merge(rest);
    let description: Arc<str> = description.to_json().map_err(std::io::Error::other)?.into();
    let describe = |State(site): State<Shared>| async move {
        ([(header::CONTENT_TYPE, "application/json")], openapi::text(&site, &description))
    };
    // Everything behind the login goes through one check, before any request body is read.
    let private = Router::new()
        .merge(pages::routes())
        .merge(api)
        .merge(setup::routes())
        .route("/api/openapi.json", axum::routing::get(describe))
        .route_layer(middleware::from_fn_with_state(site.clone(), auth::require_login));
    let router = Router::new()
        .merge(private)
        .merge(auth::routes())
        .merge(assets::routes(development))
        .merge(health)
        .layer(CompressionLayer::new())
        // Apps are compressed already, and iOS asks for parts of them.
        .merge(install)
        .fallback(unknown_address)
        .layer(middleware::from_fn(explain_errors))
        .layer(middleware::from_fn(security_headers))
        .with_state(site.clone());
    uploads::sweep_regularly(site);
    Ok(router)
}

async fn unknown_address(State(site): State<Shared>, uri: Uri) -> Response {
    const DETAIL: &str = "There is nothing at this address.";
    if uri.path().starts_with("/api/") {
        return Error::not_found(DETAIL).into_response();
    }
    (StatusCode::NOT_FOUND, pages::public::missing(&site, "Not here", DETAIL)).into_response()
}

/// The framework reports unreadable requests as plain text. The API answers every error the same way.
async fn explain_errors(request: Request, next: Next) -> Response {
    let is_api = request.uri().path().starts_with("/api/");
    let response = next.run(request).await;
    let kind = response.headers().get(header::CONTENT_TYPE).and_then(|kind| kind.to_str().ok()).unwrap_or("text/plain");
    let failed = response.status().is_client_error() || response.status().is_server_error();
    if !is_api || !failed || !kind.starts_with("text/plain") {
        return response;
    }
    let status = response.status();
    let text = axum::body::to_bytes(response.into_body(), 4096).await.unwrap_or_default();
    let reason = status.canonical_reason().unwrap_or("Failed");
    Error::new(status, if text.is_empty() { reason.into() } else { String::from_utf8_lossy(&text) }).into_response()
}

#[derive(Serialize, ToSchema)]
struct Health {
    #[schema(example = true)]
    ok: bool,
    #[schema(example = "3.0.0")]
    version: &'static str,
    /// Whether an app is being signed.
    #[schema(example = false)]
    busy: bool,
}

/// Whether the service runs
#[utoipa::path(get, path = "/healthz", tag = "Service", security(()), responses((status = 200, description = "It runs", body = Health)))]
async fn get_health(State(site): State<Shared>) -> Json<Health> {
    Json(Health { ok: true, version: crate::VERSION, busy: site.services.runner.is_busy() })
}

/// Pages load only their own files, are never shown inside other sites, and do not reveal their
/// address elsewhere: install links are secret.
async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self'; font-src 'self'; \
             connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    response
}

fn peer(extensions: &Extensions) -> IpAddr {
    let peer = extensions.get::<ConnectInfo<SocketAddr>>();
    peer.map_or(IpAddr::from([127, 0, 0, 1]), |ConnectInfo(address)| address.ip())
}

/// Run work that blocks (disk, Apple, password checks) away from the threads that serve requests.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    result_of(tokio::task::spawn_blocking(work)).await
}

/// Wait for a task. It goes on even when the request that waits is dropped.
async fn result_of<T>(task: tokio::task::JoinHandle<T>) -> T {
    task.await.unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))
}
