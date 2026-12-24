//! The pages people see after logging in, and the pieces open pages fetch again.

mod activity;
mod api;
mod app;
mod format;
mod home;
mod job;
mod layout;
mod parts;
pub mod public;
mod review;
mod settings;
mod setup;
mod status;

use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use maud::Html;
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{Error, Result};
use super::{Shared, blocking};
use layout::{Place, shell};
use settings::Area;

/// How long a page waits for news before it asks again.
const LONGEST_WAIT: Duration = Duration::from_secs(25);
/// Changes that follow each other quickly are reported together.
const SHORTEST_GAP: Duration = Duration::from_millis(120);

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/", get(start))
        .route("/builds/{id}", get(build))
        .route("/jobs", get(activity))
        .route("/jobs/{id}", get(job))
        .route("/settings", get(settings))
        .route("/settings/apps", get(settings_apps))
        .route("/settings/access", get(settings_access))
        .route("/status", get(status))
        .route("/api", get(api_reference))
        .route("/partials/jobs/{id}", get(job_news))
        .route("/partials/running", get(running))
        .route("/partials/health", get(health))
        .route("/partials/signing", get(signing))
        .route("/partials/status", get(status_details))
        .route("/partials/devices", get(devices))
}

fn missing(site: &Shared, detail: &str) -> Response {
    (StatusCode::NOT_FOUND, public::missing(site, "Not here", detail)).into_response()
}

async fn start(State(site): State<Shared>) -> Html {
    shell(&site, "Apps", Place::Apps, home::home(&site))
}

async fn build(State(site): State<Shared>, Path(id): Path<String>) -> Response {
    let Some(build) = site.services.library.get(&id) else {
        return missing(&site, "This version does not exist or was deleted.");
    };
    shell(&site, &build.name, Place::Apps, app::page(&site, &build)).into_response()
}

/// What an address may carry. Every page picks what it knows.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Options {
    /// Ask Apple again instead of using the last answer.
    refresh: u8,
    /// On a job page 1 to open the log; for news of a job the number of log lines already known.
    log: usize,
    /// The last change of a job the page knows.
    revision: u64,
    /// The team key the page shows.
    key: String,
}

async fn activity(State(site): State<Shared>) -> Html {
    shell(&site, "Activity", Place::Activity, activity::activity(&site))
}

async fn job(State(site): State<Shared>, Path(id): Path<String>, Query(options): Query<Options>) -> Response {
    let Some(handle) = site.services.store.get(&id) else {
        return missing(&site, "This entry does not exist or was deleted.");
    };
    // Read first: a change after this is fetched by the page.
    let revision = *handle.watch().borrow();
    let job = handle.lock().clone();
    let content = job::page(&site, &job, revision, options.log != 0);
    shell(&site, &job::page_title(&job), Place::Activity, content).into_response()
}

/// Answers as soon as the job changes: the parts of its page and the new log lines.
async fn job_news(
    State(site): State<Shared>, Path(id): Path<String>, Query(options): Query<Options>,
) -> Result<Json<Value>> {
    let job = site.services.store.get(&id).ok_or_else(|| Error::not_found("Unknown job"))?;
    let mut changes = job.watch();
    let _ = tokio::time::timeout(LONGEST_WAIT, changes.wait_for(|revision| *revision != options.revision)).await;
    if options.revision != 0 {
        tokio::time::sleep(SHORTEST_GAP).await;
    }
    // Read before the job, so a change in between is reported next time instead of being lost.
    let revision = *changes.borrow_and_update();
    let job = job.lock().clone();
    Ok(Json(json!({
        "revision": revision,
        "state": job.state,
        "title": job::page_title(&job),
        "parts": {"job-main": job::main(&site, &job).into_string(), "job-tech": job::technical(&job).into_string()},
        "log": job.log_since(options.log),
        "log_total": job.log_total(),
        "finished": job.state.finished(),
    })))
}

async fn settings(State(site): State<Shared>) -> Html {
    let content = settings::area(Area::Signing, settings::signing(&site));
    shell(&site, "Settings", Place::Settings, content)
}

async fn settings_apps(State(site): State<Shared>) -> Html {
    shell(&site, "Settings", Place::Settings, settings::area(Area::Apps, settings::apps(&site)))
}

async fn settings_access(State(site): State<Shared>) -> Html {
    shell(&site, "Settings", Place::Settings, settings::area(Area::Access, settings::access(&site)))
}

async fn status(State(site): State<Shared>, Query(options): Query<Options>) -> Html {
    let content = settings::area(Area::Status, status::status(options.refresh != 0));
    shell(&site, "Status", Place::Settings, content)
}

async fn api_reference(State(site): State<Shared>) -> Html {
    api::reference(&site)
}

async fn running(State(site): State<Shared>) -> Html {
    layout::running(&site)
}

/// Waits for Apple if nothing is known yet.
async fn health(State(site): State<Shared>) -> Html {
    let services = site.services.clone();
    blocking(move || services.status(false)).await;
    layout::health(&site)
}

/// The same for the start page.
async fn signing(State(site): State<Shared>) -> Html {
    let services = site.services.clone();
    blocking(move || services.status(false)).await;
    status::summary(&site)
}

/// The iPhones Apple knows, for the setup.
async fn devices(State(site): State<Shared>, Query(options): Query<Options>) -> Html {
    let (services, key) = (site.services.clone(), options.key.clone());
    match blocking(move || services.devices(&key)).await {
        // This was the last thing that was not known, or the account of the page is not in use anymore.
        Some(Ok(_)) if site.services.is_set_up() => setup::outdated(),
        None => setup::outdated(),
        Some(found) => setup::devices(&options.key, found),
    }
}

async fn status_details(State(site): State<Shared>, Query(options): Query<Options>) -> Html {
    let services = site.services.clone();
    let status = blocking(move || services.status(options.refresh != 0)).await;
    status::status_details(&site, &status)
}
