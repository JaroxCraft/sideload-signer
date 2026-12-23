//! The JSON API behind the pages.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State};
use axum::http::{Extensions, HeaderMap, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt;

use super::error::{Error, Result};
use super::install::{install_url, page_url, send_file};
use super::uploads::safe_file_name;
use super::{Shared, auth, blocking, client, settings};
use crate::config::Values;
use crate::jobs::{Job, JobHandle, JobState, StageState, new_id, now};
use crate::library::Build;
use crate::limits;
use crate::logging::one_line;
use crate::signing::options::{SigningOptions, has_ending};

/// The longest `wait` of a request; proxies give up on longer ones.
const LONGEST_WAIT: u64 = 50;
const MOST_ATTACHMENTS: usize = 32;
const LARGEST_OPTIONS: usize = 256 * 1024;

pub fn routes() -> Router<Shared> {
    let attachment_limit = limits::TWEAK_FILE_BYTES as usize + 64 * 1024;
    Router::new()
        .route("/api/settings", post(update_settings).layer(DefaultBodyLimit::max(settings::LARGEST_FORM)))
        .route("/api/openapi.json", get(|| async { Json(&*super::openapi::SPEC) }))
        .route("/api/token", post(create_token).delete(delete_token))
        .route("/api/jobs", get(jobs))
        .route("/api/jobs/{id}", get(job).delete(delete_job))
        .route("/api/jobs/{id}/icon.png", get(job_icon))
        .route("/api/jobs/{id}/log.txt", get(job_log))
        .route("/api/jobs/{id}/options", post(options).layer(DefaultBodyLimit::max(LARGEST_OPTIONS)))
        .route("/api/jobs/{id}/attachments", post(attach).layer(DefaultBodyLimit::max(attachment_limit)))
        .route("/api/jobs/{id}/cancel", post(cancel))
        .route("/api/builds", get(builds))
        .route("/api/builds/{id}", get(build).delete(delete_build))
        .route("/api/builds/{id}/resign", post(resign))
        .route("/api/status", get(status))
}

fn find_job(site: &Shared, id: &str) -> Result<Arc<JobHandle>> {
    site.services.store.get(id).ok_or_else(|| Error::not_found("Unknown job"))
}

fn find_build(site: &Shared, id: &str) -> Result<Arc<Build>> {
    site.services.library.get(id).ok_or_else(|| Error::not_found("Unknown build"))
}

fn done() -> Json<Value> {
    Json(json!({"ok": true}))
}

async fn update_settings(
    State(site): State<Shared>, headers: HeaderMap, extensions: Extensions, form: Multipart,
) -> Result<Response> {
    let (changes, files) = settings::read(form).await?;
    auth::save_settings(&site, changes, files).await?;
    // Stay logged in, even with a new password.
    let https = client(&site, &headers, super::peer(&extensions)).https;
    Ok(([(header::SET_COOKIE, site.auth().cookie(https))], done()).into_response())
}

/// Make a token, which replaces the previous one. It is shown this once; only its hash is kept.
async fn create_token(State(site): State<Shared>) -> Result<Json<Value>> {
    let (token, hash) = auth::new_token();
    auth::save_settings(&site, Values::from([("api_token".into(), hash)]), BTreeMap::new()).await?;
    Ok(Json(json!({"token": token})))
}

async fn delete_token(State(site): State<Shared>) -> Result<Json<Value>> {
    auth::save_settings(&site, Values::from([("api_token".into(), String::new())]), BTreeMap::new()).await?;
    Ok(done())
}

fn build_json(site: &Shared, build: &Build) -> Value {
    let mut data = serde_json::to_value(build).expect("builds are plain data");
    data["install_url"] = install_url(site, build).into();
    data["page_url"] = page_url(site, build).into();
    data["icon_url"] = if build.has_icon { format!("/i/{}/icon.png", build.token) } else { String::new() }.into();
    data
}

/// The job with its log lines from `since` on.
fn job_json(site: &Shared, job: &JobHandle, since: usize) -> Value {
    let mut data = job.lock().to_json(since);
    data["queue_position"] = site.services.runner.queue_position(&job.id).into();
    let build = data["build_id"].as_str().and_then(|id| site.services.library.get(id));
    data["build"] = build.map_or(Value::Null, |build| build_json(site, &build));
    data
}

/// Every job, newest first, without the logs.
async fn jobs(State(site): State<Shared>) -> Json<Value> {
    Json(site.services.store.all().iter().map(|job| job_json(&site, job, usize::MAX)).collect())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct JobQuery {
    since: usize,
    /// Seconds to wait for the job to finish or to need its settings.
    wait: u64,
}

async fn job(State(site): State<Shared>, Path(id): Path<String>, Query(query): Query<JobQuery>) -> Result<Json<Value>> {
    let job = find_job(&site, &id)?;
    let settled = |state: JobState| state.finished() || state == JobState::Review;
    let limit = Duration::from_secs(query.wait.min(LONGEST_WAIT));
    let _ = tokio::time::timeout(limit, job.watch().wait_for(|_| settled(job.state()))).await;
    Ok(Json(job_json(&site, &job, query.since)))
}

/// Every signed app, newest first.
async fn builds(State(site): State<Shared>) -> Json<Value> {
    let mut builds = site.services.library.apps().concat();
    builds.sort_by(|a, b| b.created.total_cmp(&a.created));
    Json(builds.iter().map(|build| build_json(&site, build)).collect())
}

async fn build(State(site): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>> {
    Ok(Json(build_json(&site, &*find_build(&site, &id)?)))
}

async fn job_icon(State(site): State<Shared>, Path(id): Path<String>, request: Request) -> Result<Response> {
    let path = site.services.store.icon_path(&find_job(&site, &id)?.id);
    let mut response = send_file(&path, "image/png", request).await?;
    response.headers_mut().insert(header::CACHE_CONTROL, "private, max-age=86400".parse().expect("plain text"));
    Ok(response)
}

async fn job_log(State(site): State<Shared>, Path(id): Path<String>) -> Result<Response> {
    let job = find_job(&site, &id)?;
    let zone = jiff::tz::TimeZone::system();
    let mut text = String::new();
    for entry in &job.lock().log {
        let moment = jiff::Timestamp::from_microsecond((entry.t * 1e6) as i64)
            .unwrap_or_default()
            .to_zoned_datetime(zone.clone());
        let time = moment.strftime("%Y-%m-%d %H:%M:%S");
        let level = entry.level.to_uppercase();
        text.push_str(&format!("{time} {level:7} {:9} {}\n", entry.stage, one_line(&entry.message)));
    }
    let name = format!("attachment; filename=\"{}.log\"", job.id);
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8".to_owned()), (header::CONTENT_DISPOSITION, name)], text)
        .into_response())
}

/// The settings the user chose; signing goes on with them.
async fn options(
    State(site): State<Shared>, Path(id): Path<String>, Json(data): Json<Map<String, Value>>,
) -> Result<Json<Value>> {
    let job = find_job(&site, &id)?;
    site.require_signing()?;
    let options = SigningOptions::from_json(&data).map_err(Error::bad_request)?;
    let folder = site.services.runner.attachments_dir(&job.id);
    let attached = options.inject.iter().chain(Some(&options.icon).filter(|icon| !icon.is_empty()));
    if let Some(missing) = attached.into_iter().find(|name| !folder.join(name).is_file()) {
        return Err(Error::bad_request(format!("{missing} was not uploaded")));
    }
    blocking(move || {
        let runner = &site.services.runner;
        site.services.while_settings_stay(|| runner.continue_with(&job, options)).map_err(Error::bad_request)
    })
    .await?;
    Ok(done())
}

/// A tweak or icon added while reviewing the settings.
async fn attach(State(site): State<Shared>, Path(id): Path<String>, mut form: Multipart) -> Result<Json<Value>> {
    let job = find_job(&site, &id)?;
    let unreadable = |_| Error::bad_request("The file could not be received. It may be larger than 256 MB.");
    let mut file = loop {
        match form.next_field().await.map_err(unreadable)? {
            Some(field) if field.file_name().is_some() => break field,
            Some(_) => {}
            None => return Err(Error::bad_request("Choose a file.")),
        }
    };
    let name = safe_file_name(file.file_name().unwrap_or_default());
    if !has_ending(&name, &[".dylib", ".deb", ".png"]) {
        return Err(Error::bad_request("Supported files: .dylib, .deb, .png"));
    }
    {
        let job = job.lock();
        if job.state != JobState::Review {
            return Err(Error::conflict("Files can only be added while the job waits for options"));
        }
        if job.attachments.len() >= MOST_ATTACHMENTS && !job.attachments.contains(&name) {
            return Err(Error::conflict("Too many files for one app"));
        }
    }
    let folder = site.services.runner.attachments_dir(&job.id);
    tokio::fs::create_dir_all(&folder).await?;
    let temporary = folder.join(format!(".{}", crate::random_hex(8)));
    let received = async {
        let mut output = tokio::fs::File::create(&temporary).await?;
        while let Some(chunk) = file.chunk().await.map_err(unreadable)? {
            output.write_all(&chunk).await?;
        }
        output.flush().await?;
        tokio::fs::rename(&temporary, folder.join(&name)).await?;
        Ok::<_, Error>(())
    };
    if let Err(error) = received.await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(error);
    }
    {
        let mut job = job.lock();
        if !job.attachments.contains(&name) {
            job.attachments.push(name.clone());
        }
    }
    job.info(format!("Attached {name}"));
    Ok(Json(json!({"name": name})))
}

async fn cancel(State(site): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>> {
    let job = find_job(&site, &id)?;
    blocking(move || site.services.runner.cancel(&job)).await;
    Ok(done())
}

/// Delete a finished job and its log. The signed app stays.
async fn delete_job(State(site): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>> {
    if !find_job(&site, &id)?.state().finished() {
        return Err(Error::conflict("Cancel the job first"));
    }
    site.services.store.delete(&id);
    Ok(done())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Review {
    review: u8,
}

/// Sign the kept original of a build again, with its settings or after reviewing them.
async fn resign(
    State(site): State<Shared>, Path(id): Path<String>, Query(query): Query<Review>,
) -> Result<Json<Value>> {
    site.require_signing()?;
    let build = find_build(&site, &id)?;
    let source = site.services.library.source_path(&build);
    if !build.has_source || !source.is_file() {
        return Err(Error::conflict("The original IPA of this build is no longer stored; please upload it again"));
    }
    let job = blocking(move || -> Result<String> {
        let filename = if build.source.is_empty() { "source.ipa".into() } else { build.source.clone() };
        let mut job = Job::new(new_id(3), filename, query.review != 0);
        let id = job.id.clone();
        job.source_build = build.build_id.clone();
        let runner = &site.services.runner;
        std::fs::create_dir_all(runner.work_dir(&id))?;
        let target = runner.upload_path(&id);
        // A second name for the same file needs no time and no space; copying is the fallback.
        std::fs::hard_link(&source, &target).or_else(|_| std::fs::copy(&source, &target).map(drop))?;
        let size = std::fs::metadata(&target)?.len();
        let upload = json!({"bytes": size, "seconds": 0, "mb_per_s": null, "reused": true});
        job.upload = upload.as_object().cloned().unwrap_or_default();
        let stage = job.stage("upload");
        stage.state = StageState::Done;
        (stage.started, stage.finished, stage.progress) = (Some(now()), Some(now()), Some(1.0));
        stage.detail = "reused the stored IPA".into();
        // Builds from other versions may carry options this one does not know.
        let options = SigningOptions::from_json(&build.signing_options).unwrap_or_default().without_attachments();
        let submitted = site.services.while_settings_stay(|| runner.submit(job, options));
        if let Err(error) = submitted {
            let _ = std::fs::remove_dir_all(runner.work_dir(&id));
            return Err(error.into());
        }
        Ok(id)
    })
    .await?;
    Ok(Json(json!({"job": job, "url": format!("/jobs/{job}")})))
}

async fn delete_build(State(site): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>> {
    if blocking(move || site.services.library.delete(&id)).await {
        Ok(done())
    } else {
        Err(Error::not_found("Unknown build"))
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Refresh {
    refresh: u8,
}

async fn status(State(site): State<Shared>, Query(query): Query<Refresh>) -> Json<Value> {
    Json(blocking(move || site.services.status(query.refresh != 0)).await)
}
