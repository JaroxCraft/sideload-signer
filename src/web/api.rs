//! The JSON API behind the pages. What each handler says about itself becomes the documentation.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State};
use axum::http::{Extensions, HeaderMap, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouterExt};
use utoipa_axum::routes;

use super::error::{Error, ErrorBody, Result};
use super::install::{install_url, page_url, send_file};
use super::openapi::Binary;
use super::uploads::safe_file_name;
use super::{Shared, auth, blocking, client, settings};
use crate::config::Values;
use crate::jobs::{Job, JobHandle, JobState, JobView, StageState, Upload, new_id, now};
use crate::library::Build;
use crate::limits;
use crate::logging::one_line;
use crate::services::ServiceStatus;
use crate::signing::options::{SigningOptions, has_ending};

/// The longest `wait` of a request; proxies give up on longer ones.
const LONGEST_WAIT: u64 = 50;
const MOST_ATTACHMENTS: usize = 32;
const LARGEST_OPTIONS: usize = 256 * 1024;

pub fn routes() -> OpenApiRouter<Shared> {
    let attachment_limit = limits::TWEAK_FILE_BYTES as usize + 64 * 1024;
    OpenApiRouter::new()
        .routes(routes!(list_jobs))
        .routes(routes!(get_job, delete_job))
        .routes(routes!(sign_job).layer(DefaultBodyLimit::max(LARGEST_OPTIONS)))
        .routes(routes!(attach_file).layer(DefaultBodyLimit::max(attachment_limit)))
        .routes(routes!(cancel_job))
        .routes(routes!(job_log))
        .routes(routes!(job_icon))
        .routes(routes!(list_builds))
        .routes(routes!(get_build, delete_build))
        .routes(routes!(sign_again))
        .routes(routes!(get_status))
        // Only for our own pages, so they are not in the documentation.
        .route("/api/settings", post(update_settings).layer(DefaultBodyLimit::max(settings::LARGEST_FORM)))
        .route("/api/token", post(create_token).delete(delete_token))
}

fn find_job(site: &Shared, id: &str) -> Result<Arc<JobHandle>> {
    site.services.store.get(id).ok_or_else(|| Error::not_found("Unknown job"))
}

fn find_build(site: &Shared, id: &str) -> Result<Arc<Build>> {
    site.services.library.get(id).ok_or_else(|| Error::not_found("Unknown build"))
}

#[derive(Serialize, ToSchema)]
struct Done {
    #[schema(example = true)]
    ok: bool,
}

fn done() -> Json<Done> {
    Json(Done { ok: true })
}

/// A new job.
#[derive(Serialize, ToSchema)]
pub struct Queued {
    /// Its id.
    #[schema(example = "20261223-101500-a1b2c3")]
    pub job: String,
    /// Path of its page.
    #[schema(example = "/jobs/20261223-101500-a1b2c3")]
    pub url: String,
    /// Whether this request made it. An earlier one may have.
    pub created: bool,
}

impl Queued {
    pub fn new(id: String, created: bool) -> Json<Queued> {
        Json(Queued { url: format!("/jobs/{id}"), job: id, created })
    }
}

async fn update_settings(
    State(site): State<Shared>, headers: HeaderMap, extensions: Extensions, form: Multipart,
) -> Result<Response> {
    let (changes, files) = settings::read(form).await?;
    let auth = auth::save_settings(&site, &headers, changes, files).await?;
    // Stay logged in, even with a new password.
    let https = client(&site, &headers, super::peer(&extensions)).https;
    Ok(([(header::SET_COOKIE, auth.cookie(https))], done()).into_response())
}

/// Make a token, which replaces the previous one. It is shown this once; only its hash is kept.
async fn create_token(State(site): State<Shared>, headers: HeaderMap) -> Result<Json<Value>> {
    let (token, hash) = auth::new_token();
    auth::save_settings(&site, &headers, Values::from([("api_token".into(), hash)]), BTreeMap::new()).await?;
    Ok(Json(json!({"token": token})))
}

async fn delete_token(State(site): State<Shared>, headers: HeaderMap) -> Result<Json<Done>> {
    let nothing = Values::from([("api_token".into(), String::new())]);
    auth::save_settings(&site, &headers, nothing, BTreeMap::new()).await?;
    Ok(done())
}

/// A signed app with its addresses.
#[derive(Serialize, ToSchema)]
#[schema(as = SignedApp)]
struct BuildAnswer {
    #[serde(flatten)]
    build: Build,
    /// Opened on an iPhone, it offers to install the app.
    #[schema(example = "itms-services://?action=download-manifest&url=…")]
    install_url: String,
    /// Public page with the install button. Anyone who knows it can install.
    #[schema(example = "https://sign.example.com/i/K7wqN2…")]
    page_url: String,
    /// Path of the icon, or empty.
    icon_url: String,
}

fn build_answer(site: &Shared, build: &Build) -> BuildAnswer {
    BuildAnswer {
        install_url: install_url(site, build),
        page_url: page_url(site, build),
        icon_url: if build.has_icon { format!("/i/{}/icon.png", build.token) } else { String::new() },
        build: build.clone(),
    }
}

/// A job, its place in the queue and the app it signed.
#[derive(Serialize, ToSchema)]
struct JobAnswer {
    #[serde(flatten)]
    job: JobView,
    /// 1 for the next in line, 0 when not waiting.
    #[schema(example = 0)]
    queue_position: usize,
    /// There once the app is signed, until it is deleted.
    #[schema(required)]
    build: Option<BuildAnswer>,
}

/// The job with its log lines from `since` on.
fn job_answer(site: &Shared, handle: &JobHandle, since: usize) -> JobAnswer {
    let job = handle.lock().view(since);
    let build = site.services.library.get(&job.job.build_id).map(|build| build_answer(site, &build));
    JobAnswer { queue_position: site.services.runner.queue_position(&handle.id), build, job }
}

/// List jobs
///
/// Newest first, without their logs.
#[utoipa::path(get, path = "/api/jobs", tag = "Jobs", responses((status = 200, description = "All jobs", body = Vec<JobAnswer>), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn list_jobs(State(site): State<Shared>) -> Json<Vec<JobAnswer>> {
    Json(site.services.store.all().iter().map(|job| job_answer(&site, job, usize::MAX)).collect())
}

#[derive(Deserialize, IntoParams, Default)]
#[serde(default)]
#[into_params(parameter_in = Query)]
struct JobQuery {
    /// Leave out this many log lines from the start.
    #[param(required = false)]
    since: usize,
    /// Answer only once the job is finished or needs its settings, after this many seconds at the latest.
    #[param(required = false, maximum = 50, example = 50)]
    wait: u64,
}

/// Get a job
#[utoipa::path(get, path = "/api/jobs/{id}", tag = "Jobs", params(("id" = String, Path, description = "Id of the job"), JobQuery), responses((status = 200, description = "The job", body = JobAnswer), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn get_job(
    State(site): State<Shared>, Path(id): Path<String>, Query(query): Query<JobQuery>,
) -> Result<Json<JobAnswer>> {
    let job = find_job(&site, &id)?;
    let settled = |state: JobState| state.finished() || state == JobState::Review;
    let limit = Duration::from_secs(query.wait.min(LONGEST_WAIT));
    let _ = tokio::time::timeout(limit, job.watch().wait_for(|_| settled(job.state()))).await;
    Ok(Json(job_answer(&site, &job, query.since)))
}

/// List signed apps
///
/// Every version, newest first.
#[utoipa::path(get, path = "/api/builds", tag = "Signed apps", responses((status = 200, description = "All signed apps", body = Vec<BuildAnswer>), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn list_builds(State(site): State<Shared>) -> Json<Vec<BuildAnswer>> {
    let mut builds = site.services.library.apps().concat();
    builds.sort_by(|a, b| b.created.total_cmp(&a.created));
    Json(builds.iter().map(|build| build_answer(&site, build)).collect())
}

/// Get a signed app
#[utoipa::path(get, path = "/api/builds/{id}", tag = "Signed apps", params(("id" = String, Path, description = "Id of the build")), responses((status = 200, description = "The signed app", body = BuildAnswer), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn get_build(State(site): State<Shared>, Path(id): Path<String>) -> Result<Json<BuildAnswer>> {
    Ok(Json(build_answer(&site, &*find_build(&site, &id)?)))
}

/// Get the app's icon
#[utoipa::path(get, path = "/api/jobs/{id}/icon.png", tag = "Jobs", params(("id" = String, Path, description = "Id of the job")), responses((status = 200, description = "The icon", body = Binary, content_type = "image/png"), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn job_icon(State(site): State<Shared>, Path(id): Path<String>, request: Request) -> Result<Response> {
    let path = site.services.store.icon_path(&find_job(&site, &id)?.id);
    let mut response = send_file(&path, "image/png", request).await?;
    response.headers_mut().insert(header::CACHE_CONTROL, "private, max-age=86400".parse().expect("plain text"));
    Ok(response)
}

/// Download the log
///
/// One line per event.
#[utoipa::path(get, path = "/api/jobs/{id}/log.txt", tag = "Jobs", params(("id" = String, Path, description = "Id of the job")), responses((status = 200, description = "The log", body = String, content_type = "text/plain"), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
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

/// Sign with these settings
///
/// For a job in state `review`.
#[utoipa::path(post, path = "/api/jobs/{id}/options", tag = "Jobs", params(("id" = String, Path, description = "Id of the job")), request_body(content = SigningOptions, example = json!({"display_name": "My App"})), responses((status = 200, description = "It is being signed", body = Done), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn sign_job(
    State(site): State<Shared>, Path(id): Path<String>, Json(data): Json<Map<String, Value>>,
) -> Result<Json<Done>> {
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

#[derive(ToSchema)]
#[allow(dead_code)] // only describes the form
struct AttachedFile {
    /// A .dylib, .deb or .png file, at most 256 MB.
    #[schema(value_type = String, format = Binary)]
    file: Vec<u8>,
}

#[derive(Serialize, ToSchema)]
struct Attached {
    /// The name it is stored under.
    #[schema(example = "Tweak.dylib")]
    name: String,
}

/// Add a tweak or an icon
///
/// Only while the job waits for its settings. Name the file in `inject` or `icon` when you sign.
#[utoipa::path(post, path = "/api/jobs/{id}/attachments", tag = "Jobs", params(("id" = String, Path, description = "Id of the job")), request_body(content = AttachedFile, content_type = "multipart/form-data"), responses((status = 200, description = "Stored", body = Attached), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn attach_file(
    State(site): State<Shared>, Path(id): Path<String>, mut form: Multipart,
) -> Result<Json<Attached>> {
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
    let check = |job: &Job| -> Result<()> {
        if job.state != JobState::Review {
            return Err(Error::conflict("Files can only be added while the job waits for options"));
        }
        if job.attachments.len() >= MOST_ATTACHMENTS && !job.attachments.contains(&name) {
            return Err(Error::conflict("Too many files for one app"));
        }
        Ok(())
    };
    check(&job.lock())?;
    let folder = site.services.runner.attachments_dir(&job.id);
    let temporary = folder.join(format!(".{}", crate::random_hex::<8>()));
    let received = async {
        // Only this one folder: cancelling the job deletes those around it, and they must not come back.
        match tokio::fs::create_dir(&folder).await {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error.into()),
            _ => {}
        }
        let mut output = tokio::fs::File::create(&temporary).await?;
        while let Some(chunk) = file.chunk().await.map_err(unreadable)? {
            output.write_all(&chunk).await?;
        }
        output.flush().await?;
        drop(output);
        // Receiving takes a while. The job is held, so signing cannot start between the check and the file.
        let mut job = job.lock();
        check(&job)?;
        std::fs::rename(&temporary, folder.join(&name))?;
        if !job.attachments.contains(&name) {
            job.attachments.push(name.clone());
        }
        Ok::<_, Error>(())
    };
    if let Err(error) = received.await {
        let _ = tokio::fs::remove_file(&temporary).await;
        check(&job.lock())?; // explains a missing folder better
        return Err(error);
    }
    job.info(format!("Attached {name}"));
    Ok(Json(Attached { name }))
}

/// Cancel a job
#[utoipa::path(post, path = "/api/jobs/{id}/cancel", tag = "Jobs", params(("id" = String, Path, description = "Id of the job")), responses((status = 200, description = "Cancelled", body = Done), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn cancel_job(State(site): State<Shared>, Path(id): Path<String>) -> Result<Json<Done>> {
    let job = find_job(&site, &id)?;
    blocking(move || site.services.runner.cancel(&job)).await;
    Ok(done())
}

/// Delete a job
///
/// It must be finished. Its log goes too, the signed app stays.
#[utoipa::path(delete, path = "/api/jobs/{id}", tag = "Jobs", params(("id" = String, Path, description = "Id of the job")), responses((status = 200, description = "Deleted", body = Done), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn delete_job(State(site): State<Shared>, Path(id): Path<String>) -> Result<Json<Done>> {
    if !find_job(&site, &id)?.state().finished() {
        return Err(Error::conflict("Cancel the job first"));
    }
    site.services.store.delete(&id);
    Ok(done())
}

#[derive(Deserialize, IntoParams, Default)]
#[serde(default)]
#[into_params(parameter_in = Query)]
struct Review {
    /// 1 waits for new settings first.
    #[param(required = false, maximum = 1)]
    review: u8,
}

/// Sign again
///
/// Uses the stored original of the newest version and the settings of this one.
#[utoipa::path(post, path = "/api/builds/{id}/resign", tag = "Signed apps", params(("id" = String, Path, description = "Id of the build"), Review), responses((status = 200, description = "The new job", body = Queued), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn sign_again(
    State(site): State<Shared>, Path(id): Path<String>, Query(query): Query<Review>,
) -> Result<Json<Queued>> {
    site.require_signing()?;
    let build = find_build(&site, &id)?;
    let source = site.services.library.source_path(&build);
    let gone = || Error::conflict("The original IPA of this build is no longer stored; please upload it again");
    if !build.has_source || !source.is_file() {
        return Err(gone());
    }
    let job = blocking(move || -> Result<String> {
        let filename = if build.source.is_empty() { "source.ipa".into() } else { build.source.clone() };
        let mut job = Job::new(new_id::<3>(), filename, query.review != 0);
        let id = job.id.clone();
        job.source_build = build.build_id.clone();
        let runner = &site.services.runner;
        std::fs::create_dir_all(runner.work_dir(&id))?;
        let target = runner.upload_path(&id);
        // A second name for the same file needs no time and no space; copying is the fallback.
        let linked = std::fs::hard_link(&source, &target).or_else(|_| std::fs::copy(&source, &target).map(drop));
        if let Err(error) = linked {
            let _ = std::fs::remove_dir_all(runner.work_dir(&id));
            // A newer version may have been finished or this one deleted since the check above.
            return Err(if source.is_file() { error.into() } else { gone() });
        }
        let size = std::fs::metadata(&target)?.len();
        job.upload = Upload { bytes: size, seconds: 0.0, mb_per_s: None, reused: Some(true) }.to_map();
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
    Ok(Queued::new(job, true))
}

/// Delete a signed app
///
/// Its install link stops working. Phones that have the app keep it.
#[utoipa::path(delete, path = "/api/builds/{id}", tag = "Signed apps", params(("id" = String, Path, description = "Id of the build")), responses((status = 200, description = "Deleted", body = Done), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn delete_build(State(site): State<Shared>, Path(id): Path<String>) -> Result<Json<Done>> {
    if blocking(move || site.services.library.delete(&id)).await {
        Ok(done())
    } else {
        Err(Error::not_found("Unknown build"))
    }
}

#[derive(Deserialize, IntoParams, Default)]
#[serde(default)]
#[into_params(parameter_in = Query)]
struct Refresh {
    /// 1 asks Apple again instead of using an answer of the last five minutes.
    #[param(required = false, maximum = 1)]
    refresh: u8,
}

/// Certificate, devices and storage
#[utoipa::path(get, path = "/api/status", tag = "Service", params(Refresh), responses((status = 200, description = "The status", body = ServiceStatus), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn get_status(State(site): State<Shared>, Query(query): Query<Refresh>) -> Json<Value> {
    Json(blocking(move || site.services.status(query.refresh != 0)).await)
}
