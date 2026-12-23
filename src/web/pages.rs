//! The pages people see after logging in, and the pieces open pages fetch again.

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use maud::Markup;
use serde::Deserialize;

use super::error::Result;
use super::views::{self, Place};
use super::{Shared, blocking, job_view};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/", get(start))
        .route("/builds/{id}", get(build))
        .route("/jobs", get(activity))
        .route("/jobs/{id}", get(job))
        .route("/settings", get(settings))
        .route("/status", get(status))
        .route("/partials/list", get(list))
        .route("/partials/health", get(health))
        .route("/partials/status", get(status_details))
}

fn missing(site: &Shared, detail: &str) -> Response {
    (StatusCode::NOT_FOUND, views::missing(site, "Not here", detail)).into_response()
}

/// The list, with the newest app next to it.
async fn start(State(site): State<Shared>) -> Markup {
    let apps = site.services.library.apps();
    let newest = apps.iter().map(|builds| &builds[0]).max_by(|a, b| a.created.total_cmp(&b.created));
    let content = match newest {
        Some(build) => views::build(&site, build),
        None => views::first_steps(&site),
    };
    views::shell(&site, "Apps", Place::Start, content)
}

async fn build(State(site): State<Shared>, Path(id): Path<String>) -> Response {
    let Some(build) = site.services.library.get(&id) else {
        return missing(&site, "This version does not exist or was deleted.");
    };
    views::shell(&site, &build.name, Place::App(&build.bundle_id), views::build(&site, &build)).into_response()
}

async fn activity(State(site): State<Shared>) -> Markup {
    views::shell(&site, "Activity", Place::Activity, views::activity(&site))
}

#[derive(Deserialize)]
struct JobQuery {
    #[serde(default)]
    log: u8,
}

async fn job(State(site): State<Shared>, Path(id): Path<String>, Query(query): Query<JobQuery>) -> Response {
    let Some(handle) = site.services.store.get(&id) else {
        return missing(&site, "This entry does not exist or was deleted.");
    };
    // Read first: a change after this is fetched by the page.
    let revision = *handle.watch().borrow();
    let job = handle.lock().clone();
    let content = job_view::page(&site, &job, revision, query.log != 0);
    let build = site.services.library.get(&job.build_id);
    let place = build.as_ref().map_or(Place::Job(&id), |build| Place::App(&build.bundle_id));
    views::shell(&site, &job_view::page_title(&job), place, content).into_response()
}

#[derive(Deserialize)]
struct SettingsQuery {
    #[serde(default)]
    saved: u8,
}

async fn settings(State(site): State<Shared>, Query(query): Query<SettingsQuery>) -> Markup {
    views::shell(&site, "Settings", Place::Settings, views::settings(&site, query.saved != 0))
}

#[derive(Deserialize)]
struct Refresh {
    #[serde(default)]
    refresh: u8,
}

async fn status(State(site): State<Shared>, Query(query): Query<Refresh>) -> Markup {
    views::shell(&site, "Status", Place::Status, views::status(query.refresh != 0))
}

#[derive(Deserialize)]
struct Showing {
    /// The path of the open page, to mark its entry.
    #[serde(default)]
    at: String,
}

async fn list(State(site): State<Shared>, Query(query): Query<Showing>) -> Markup {
    let job = query.at.strip_prefix("/jobs/");
    let signed = job.and_then(|id| Some(site.services.store.get(id)?.lock().build_id.clone()));
    let build = query.at.strip_prefix("/builds/").or(signed.as_deref()).and_then(|id| site.services.library.get(id));
    let place = match (&build, job) {
        (Some(build), _) => Place::App(&build.bundle_id),
        (None, Some(job)) => Place::Job(job),
        _ => Place::Start,
    };
    views::list(&site, place)
}

/// Waits for Apple if nothing is known yet.
async fn health(State(site): State<Shared>) -> Markup {
    let services = site.services.clone();
    blocking(move || services.status(false)).await;
    views::health(&site)
}

async fn status_details(State(site): State<Shared>, Query(query): Query<Refresh>) -> Result<Response> {
    let services = site.services.clone();
    let status = blocking(move || services.status(query.refresh != 0)).await;
    Ok(([(header::CACHE_CONTROL, "no-store")], views::status_details(&site, &status)).into_response())
}
