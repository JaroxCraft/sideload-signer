//! The pages people see after logging in, and the pieces open pages fetch again.

mod activity;
mod app;
mod docs;
mod format;
mod job;
mod layout;
mod parts;
pub mod public;
mod review;
mod settings;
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
        .route("/status", get(status))
        .route("/docs", get(docs))
        .route("/partials/jobs/{id}", get(job_news))
        .route("/partials/list", get(list))
        .route("/partials/health", get(health))
        .route("/partials/status", get(status_details))
}

fn missing(site: &Shared, detail: &str) -> Response {
    (StatusCode::NOT_FOUND, public::missing(site, "Not here", detail)).into_response()
}

/// The list, with the newest app next to it.
async fn start(State(site): State<Shared>) -> Html {
    let apps = site.services.library.apps();
    let newest = apps.iter().map(|builds| &builds[0]).max_by(|a, b| a.created.total_cmp(&b.created));
    let content = match newest {
        Some(build) => app::build(&site, build),
        None => app::first_steps(&site),
    };
    shell(&site, "Apps", Place::Start, content)
}

async fn build(State(site): State<Shared>, Path(id): Path<String>) -> Response {
    let Some(build) = site.services.library.get(&id) else {
        return missing(&site, "This version does not exist or was deleted.");
    };
    shell(&site, &build.name, Place::App(&build.bundle_id), app::build(&site, &build)).into_response()
}

/// What an address may carry. Every page picks what it knows.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Options {
    /// Settings were just saved.
    saved: u8,
    /// Ask Apple again instead of using the last answer.
    refresh: u8,
    /// On a job page 1 to open the log; for news of a job the number of log lines already known.
    log: usize,
    /// The last change of a job the page knows.
    revision: u64,
    /// The path of the open page, to mark its entry in the list.
    at: String,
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
    let build = site.services.library.get(&job.build_id);
    let place = build.as_ref().map_or(Place::Job(&id), |build| Place::App(&build.bundle_id));
    shell(&site, &job::page_title(&job), place, content).into_response()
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

async fn settings(State(site): State<Shared>, Query(options): Query<Options>) -> Html {
    shell(&site, "Settings", Place::Settings, settings::settings(&site, options.saved != 0))
}

async fn status(State(site): State<Shared>, Query(options): Query<Options>) -> Html {
    shell(&site, "Status", Place::Status, status::status(options.refresh != 0))
}

async fn docs(State(site): State<Shared>) -> Html {
    shell(&site, "API", Place::Docs, docs::docs(&site))
}

async fn list(State(site): State<Shared>, Query(options): Query<Options>) -> Html {
    let job = options.at.strip_prefix("/jobs/");
    let signed = job.and_then(|id| Some(site.services.store.get(id)?.lock().build_id.clone()));
    let build = options.at.strip_prefix("/builds/").or(signed.as_deref());
    let build = build.and_then(|id| site.services.library.get(id));
    let place = match (&build, job) {
        (Some(build), _) => Place::App(&build.bundle_id),
        (None, Some(job)) => Place::Job(job),
        _ => Place::Start,
    };
    layout::list(&site, place)
}

/// Waits for Apple if nothing is known yet.
async fn health(State(site): State<Shared>) -> Html {
    let services = site.services.clone();
    blocking(move || services.status(false)).await;
    layout::health(&site)
}

async fn status_details(State(site): State<Shared>, Query(options): Query<Options>) -> Html {
    let services = site.services.clone();
    let status = blocking(move || services.status(options.refresh != 0)).await;
    status::status_details(&site, &status)
}
