//! Resumable uploads (tus 1.0). Only a complete IPA becomes a job.
//!
//! `POST /api/uploads?filename=x.ipa` with `Upload-Length` opens a session, `PATCH` appends, `HEAD` tells
//! how much arrived, `DELETE` cancels, and `POST …/finish` hands the file to the signer.

use std::collections::HashSet;
use std::path::{Path as FilePath, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use axum::Json;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::api::Queued;
use super::error::{Error, ErrorBody, Result};
use super::openapi::Binary;
use super::{Shared, blocking, result_of};
use crate::config::Settings;
use crate::jobs::{Job, StageState, Upload, new_id, now};
use crate::signing::options::SigningOptions;

const TUS_VERSION: &str = "1.0.0";
const LIFETIME: Duration = Duration::from_secs(86400);
const SWEEP_INTERVAL: Duration = Duration::from_secs(3600);
/// A connection that sends nothing for this long is given up, which frees its session.
const STALLED: Duration = Duration::from_secs(60);
/// Our page sends 8 MiB at a time.
const LARGEST_PIECE: usize = 16 * 1024 * 1024;
/// Open sessions; more would only fill the disk with abandoned pieces.
const MOST_SESSIONS: usize = 20;

pub struct Uploads {
    root: PathBuf,
    /// Sessions in use. Never let a second writer, a hand-over or the clean-up touch one of them.
    busy: Mutex<HashSet<String>>,
}

#[derive(Serialize, Deserialize)]
struct Details {
    filename: String,
    length: u64,
    started: f64,
}

/// Exclusive use of a session, released when dropped.
struct Session<'a> {
    uploads: &'a Uploads,
    id: String,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        self.uploads.busy.lock().unwrap().remove(&self.id);
    }
}

impl Session<'_> {
    fn folder(&self) -> PathBuf {
        self.uploads.root.join(&self.id)
    }

    fn file(&self) -> PathBuf {
        self.folder().join("file")
    }

    fn received(&self) -> Result<u64> {
        Ok(std::fs::metadata(self.file())?.len())
    }

    fn details(&self) -> Result<Details> {
        let data = std::fs::read(self.folder().join("meta.json"))?;
        serde_json::from_slice(&data).map_err(|_| Error::new(StatusCode::GONE, "Upload expired."))
    }
}

/// `YYYYMMDD-HHMMSS-` and six hexadecimal digits.
fn is_upload_id(id: &str) -> bool {
    let digits = |part: &str, length| part.len() == length && part.bytes().all(|byte| byte.is_ascii_digit());
    let parts: Vec<&str> = id.split('-').collect();
    let [date, time, random] = parts[..] else { return false };
    let is_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    digits(date, 8) && digits(time, 6) && random.len() == 6 && random.bytes().all(is_hex)
}

fn is_expired(file: &FilePath) -> bool {
    let changed = std::fs::metadata(file).and_then(|data| data.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    changed.elapsed().is_ok_and(|age| age > LIFETIME)
}

impl Uploads {
    pub fn new(root: PathBuf) -> Uploads {
        Uploads { root, busy: Mutex::default() }
    }

    fn session(&self, id: &str) -> Result<Session<'_>> {
        if !is_upload_id(id) {
            return Err(Error::not_found("Unknown upload"));
        }
        if !self.busy.lock().unwrap().insert(id.to_owned()) {
            return Err(Error::new(StatusCode::LOCKED, "Upload busy."));
        }
        let session = Session { uploads: self, id: id.to_owned() };
        if !session.file().is_file() {
            return Err(Error::not_found("Unknown upload"));
        }
        if is_expired(&session.file()) {
            std::fs::remove_dir_all(session.folder())?;
            return Err(Error::new(StatusCode::GONE, "Upload expired."));
        }
        Ok(session)
    }

    /// Open a new session. One at a time, so the limit holds.
    fn create(&self, details: &Details) -> Result<String> {
        let _busy = self.busy.lock().unwrap();
        if std::fs::read_dir(&self.root)?.count() >= MOST_SESSIONS {
            return Err(Error::conflict("Too many unfinished uploads. Cancel some or wait a day."));
        }
        let id = new_id::<3>();
        let folder = self.root.join(&id);
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("meta.json"), serde_json::to_vec(details).expect("plain data"))?;
        std::fs::File::create(folder.join("file"))?;
        Ok(id)
    }

    fn sweep(&self) {
        for folder in std::fs::read_dir(&self.root).into_iter().flatten().flatten() {
            let id = folder.file_name().to_string_lossy().into_owned();
            // Only expired ones are opened, which deletes them; opening locks others out for a moment.
            if is_upload_id(&id) && is_expired(&folder.path().join("file")) {
                let _ = self.session(&id);
            }
        }
    }
}

pub fn sweep_regularly(site: Shared) {
    tokio::spawn(async move {
        loop {
            let swept = site.clone();
            blocking(move || swept.uploads.sweep()).await;
            tokio::time::sleep(SWEEP_INTERVAL).await;
        }
    });
}

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new()
        .routes(routes!(open_upload, describe_uploads))
        .routes(routes!(upload_offset, send_piece, cancel_upload))
        .routes(routes!(finish_upload))
}

/// Every answer of the protocol carries its version, errors included.
fn tus(result: Result<Response>) -> Response {
    let mut response = result.unwrap_or_else(IntoResponse::into_response);
    response.headers_mut().insert("tus-resumable", HeaderValue::from_static(TUS_VERSION));
    if response.status() == StatusCode::PRECONDITION_FAILED {
        response.headers_mut().insert("tus-version", HeaderValue::from_static(TUS_VERSION));
    }
    response
}

fn check_version(headers: &HeaderMap) -> Result<()> {
    let matches = headers.get("tus-resumable").is_some_and(|value| value == TUS_VERSION);
    if matches { Ok(()) } else { Err(Error::new(StatusCode::PRECONDITION_FAILED, "Expected tus 1.0.0.")) }
}

fn number(headers: &HeaderMap, name: &str) -> Result<u64> {
    let text = headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let valid = !text.is_empty() && text.len() <= 18 && text.bytes().all(|byte| byte.is_ascii_digit());
    text.parse().ok().filter(|_| valid).ok_or_else(|| Error::bad_request(format!("Invalid {name}.")))
}

fn check_size(settings: &Settings, size: u64) -> Result<()> {
    if size > settings.max_upload_bytes() {
        let limit = settings.max_upload_mb;
        return Err(Error::too_large(format!("The file is larger than the limit of {limit} MB")));
    }
    Ok(())
}

/// Only harmless characters, and only the last part of a path.
pub fn safe_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut safe = String::new();
    for character in last.chars().take(120) {
        if character.is_ascii_alphanumeric() || "._ ()+-".contains(character) {
            safe.push(character);
        } else if !safe.ends_with('_') {
            safe.push('_');
        }
    }
    safe.trim_start_matches('.').to_owned()
}

fn header_pair(name: &'static str, value: impl ToString) -> (HeaderName, HeaderValue) {
    (HeaderName::from_static(name), HeaderValue::from_str(&value.to_string()).expect("plain text"))
}

/// The next bytes of a request, None at its end.
async fn next_piece(body: &mut Body) -> Option<std::result::Result<Bytes, axum::Error>> {
    loop {
        let frame = std::future::poll_fn(|context| Pin::new(&mut *body).poll_frame(context)).await?;
        match frame.map(|frame| frame.into_data()) {
            Ok(Ok(data)) => return Some(Ok(data)),
            Ok(Err(_)) => {} // headers after the content, which nobody needs
            Err(error) => return Some(Err(error)),
        }
    }
}

/// What the server supports
#[utoipa::path(options, path = "/api/uploads", tag = "Uploads", responses((status = 204, description = "In the headers `Tus-Version`, `Tus-Extension` and `Tus-Max-Size`")))]
async fn describe_uploads(State(site): State<Shared>) -> Response {
    let limit = site.services.active().settings.max_upload_bytes();
    let headers = [
        header_pair("tus-version", TUS_VERSION),
        header_pair("tus-extension", "creation,termination"),
        header_pair("tus-max-size", limit),
    ];
    tus(Ok((StatusCode::NO_CONTENT, headers).into_response()))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct NewUpload {
    /// Must end in `.ipa`.
    #[param(required, example = "app.ipa")]
    filename: Option<String>,
}

/// Open an upload
///
/// The body stays empty. The `Location` header of the answer is the address of the upload.
#[utoipa::path(post, path = "/api/uploads", tag = "Uploads", params(NewUpload, ("Tus-Resumable" = String, Header, description = "Version of the protocol", example = "1.0.0"), ("Upload-Length" = u64, Header, description = "Size of the file in bytes")), responses((status = 201, description = "Opened. It expires 24 hours after the last piece"), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn open_upload(State(site): State<Shared>, Query(query): Query<NewUpload>, request: Request) -> Response {
    tus(open_session(&site, query.filename.as_deref().unwrap_or("upload.ipa"), request).await)
}

async fn open_session(site: &Shared, filename: &str, request: Request) -> Result<Response> {
    if !site.inspection_only() {
        site.require_signing()?;
    }
    check_version(request.headers())?;
    let filename = safe_file_name(filename);
    if !filename.to_ascii_lowercase().ends_with(".ipa") {
        return Err(Error::bad_request("Please upload an .ipa file."));
    }
    let length = number(request.headers(), "upload-length")?;
    let settings = &site.services.active().settings;
    check_size(settings, length)?;
    if length < 2 {
        return Err(Error::bad_request("The IPA must be at least two bytes long."));
    }
    // A proxy may turn an empty request into an empty chunked one; only real data is refused.
    let mut body = request.into_body();
    while let Some(Ok(data)) = next_piece(&mut body).await {
        if !data.is_empty() {
            return Err(Error::bad_request("Create the upload session without a request body."));
        }
    }
    let free = fs4::available_space(&settings.data_dir).unwrap_or(u64::MAX);
    if length > free {
        return Err(Error::new(StatusCode::INSUFFICIENT_STORAGE, "There is not enough free space for this file."));
    }
    let id = site.uploads.create(&Details { filename, length, started: now() })?;
    Ok((StatusCode::CREATED, [(header::LOCATION, format!("/api/uploads/{id}"))]).into_response())
}

/// How much has arrived
#[utoipa::path(head, path = "/api/uploads/{id}", tag = "Uploads", params(("id" = String, Path, description = "Id of the upload, from its address"), ("Tus-Resumable" = String, Header, description = "Version of the protocol", example = "1.0.0")), responses((status = 200, description = "In the headers `Upload-Offset` and `Upload-Length`"), (status = "4XX", description = "Unknown or expired")))]
async fn upload_offset(State(site): State<Shared>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let answer = || {
        check_version(&headers)?;
        let session = site.uploads.session(&id)?;
        let sizes = [
            header_pair("upload-length", session.details()?.length),
            header_pair("upload-offset", session.received()?),
        ];
        Ok(sizes.into_response())
    };
    tus(answer())
}

/// Send a piece
///
/// Any size up to the whole file. Proxies often limit requests; the web page sends 8 MiB at a time.
#[utoipa::path(patch, path = "/api/uploads/{id}", tag = "Uploads", params(("id" = String, Path, description = "Id of the upload, from its address"), ("Tus-Resumable" = String, Header, description = "Version of the protocol", example = "1.0.0"), ("Upload-Offset" = u64, Header, description = "Where the piece starts. Must be what the server has", example = 0)), request_body(content = Binary, content_type = "application/offset+octet-stream"), responses((status = 204, description = "Stored. `Upload-Offset` is the new position"), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn send_piece(State(site): State<Shared>, Path(id): Path<String>, request: Request) -> Response {
    // A lost connection drops the request, but the session must stay in use until everything is written.
    result_of(tokio::spawn(store_piece(site, id, request))).await
}

async fn store_piece(site: Shared, id: String, request: Request) -> Response {
    let (head, mut body) = request.into_parts();
    let result = receive(&site, &id, &head.headers, &mut body).await;
    if result.is_err() {
        // Closing the connection while the browser still sends would lose the explanation.
        let rest = async {
            let mut left = LARGEST_PIECE;
            while let Some(Ok(data)) = next_piece(&mut body).await {
                left = left.saturating_sub(data.len());
                if left == 0 {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(10), rest).await;
    }
    tus(result)
}

async fn receive(site: &Shared, id: &str, headers: &HeaderMap, body: &mut Body) -> Result<Response> {
    check_version(headers)?;
    if headers.get(header::CONTENT_TYPE).is_none_or(|kind| kind != "application/offset+octet-stream") {
        return Err(Error::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Expected application/offset+octet-stream."));
    }
    let offset = number(headers, "upload-offset")?;
    let session = site.uploads.session(id)?;
    let length = session.details()?.length;
    check_size(&site.services.active().settings, length)?;
    let mut received = session.received()?;
    if offset != received {
        return Err(Error::conflict("Offset changed."));
    }
    let file = tokio::fs::OpenOptions::new().append(true).open(session.file()).await?;
    let mut file = tokio::io::BufWriter::with_capacity(1 << 20, file);
    let result = loop {
        // Pausing and network loss both end the connection. What arrived is kept for the next try.
        let data = match tokio::time::timeout(STALLED, next_piece(body)).await {
            Ok(Some(Ok(data))) => data,
            Ok(None) => break Ok(()),
            Ok(Some(Err(_))) | Err(_) => {
                break Err(Error::new(StatusCode::REQUEST_TIMEOUT, "The connection was lost."));
            }
        };
        if received + data.len() as u64 > length {
            break Err(Error::too_large("Upload exceeds its declared length."));
        }
        file.write_all(&data).await?;
        received += data.len() as u64;
    };
    file.flush().await?;
    drop(session);
    result?;
    Ok((StatusCode::NO_CONTENT, [header_pair("upload-offset", received)]).into_response())
}

/// Cancel an upload
#[utoipa::path(delete, path = "/api/uploads/{id}", tag = "Uploads", params(("id" = String, Path, description = "Id of the upload, from its address"), ("Tus-Resumable" = String, Header, description = "Version of the protocol", example = "1.0.0")), responses((status = 204, description = "Deleted"), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn cancel_upload(State(site): State<Shared>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let remove = || {
        check_version(&headers)?;
        std::fs::remove_dir_all(site.uploads.session(&id)?.folder())?;
        Ok(StatusCode::NO_CONTENT.into_response())
    };
    tus(remove())
}

/// Finish an upload
///
/// Turns it into a job. With settings in the body the app is signed right away; `{}` takes the standard ones. Without a body the
/// job reads the app and waits for its settings. The same request again names the same job.
#[utoipa::path(post, path = "/api/uploads/{id}/finish", tag = "Uploads", params(("id" = String, Path, description = "Id of the upload, from its address")), request_body(content = Option<SigningOptions>, example = json!({})), responses((status = 200, description = "The job", body = Queued), (status = "4XX", description = "Not possible; `detail` says why", body = ErrorBody)))]
async fn finish_upload(
    State(site): State<Shared>, Path(id): Path<String>, options: Option<Json<Map<String, Value>>>,
) -> Result<Json<Queued>> {
    let options = options.map(|Json(options)| SigningOptions::from_json(&options)).transpose();
    let options = options.map_err(Error::bad_request)?;
    if options.as_ref().is_some_and(|options| *options != options.clone().without_attachments()) {
        return Err(Error::bad_request("Tweaks and icons can only be added to a job that waits for its settings"));
    }
    let sign_now = options.is_some();
    if sign_now || !site.inspection_only() {
        site.require_signing()?;
    }
    // The hand-over moves the file away, so a job without one is already on its way. Asked again after a
    // failure, because another request may have done it at the same time.
    let handed_over = || site.services.store.get(&id).is_some() && !site.uploads.root.join(&id).join("file").exists();
    let mut created = false;
    if !handed_over() {
        match check_and_hand_over(site.clone(), id.clone(), options).await {
            Ok(()) => created = true,
            Err(error) if !handed_over() => return Err(error),
            Err(_) => {}
        }
    }
    // Handed over before, but without settings. Whoever wants it signed right away would wait forever.
    if sign_now && site.services.store.get(&id).is_some_and(|job| job.lock().review_requested) {
        return Err(Error::conflict(format!("This job waits for its settings. Send them to /api/jobs/{id}/options.")));
    }
    Ok(Queued::new(id, created))
}

async fn check_and_hand_over(site: Shared, id: String, options: Option<SigningOptions>) -> Result<()> {
    {
        let session = site.uploads.session(&id)?;
        let size = session.received()?;
        check_size(&site.services.active().settings, size)?;
        if size != session.details()?.length {
            return Err(Error::conflict("Upload is incomplete."));
        }
        let mut start = [0; 2];
        tokio::fs::File::open(session.file()).await?.read_exact(&mut start).await?;
        if start != *b"PK" {
            std::fs::remove_dir_all(session.folder())?;
            return Err(Error::bad_request("This is not an IPA (not a ZIP archive)"));
        }
    }
    blocking(move || {
        let session = site.uploads.session(&id)?;
        site.services.while_settings_stay(|| hand_over(&site, &session, options))
    })
    .await
}

fn hand_over(site: &Shared, session: &Session, options: Option<SigningOptions>) -> Result<()> {
    let details = session.details()?;
    let size = session.received()?;
    let seconds = (now() - details.started).max(0.001);
    let mut job = Job::new(session.id.clone(), details.filename, options.is_none());
    let speed = (size as f64 / 1e6 / seconds * 100.0).round() / 100.0;
    let seconds = (seconds * 100.0).round() / 100.0;
    job.upload = Upload { bytes: size, seconds, mb_per_s: Some(speed), reused: None }.to_map();
    let stage = job.stage("upload");
    (stage.state, stage.progress) = (StageState::Done, Some(1.0));
    (stage.started, stage.finished) = (Some(details.started), Some(now()));

    let runner = &site.services.runner;
    let target = runner.upload_path(&session.id);
    std::fs::create_dir_all(runner.work_dir(&session.id))?;
    std::fs::rename(session.file(), &target)?;
    if let Err(error) = runner.submit(job, options.unwrap_or_default()) {
        // Nothing was queued, so put the file back for another try.
        let _ = std::fs::rename(&target, session.file());
        site.services.store.delete(&session.id);
        log::error!("Could not queue an upload: {error}");
        return Err(Error::new(StatusCode::INTERNAL_SERVER_ERROR, "Could not queue the upload. Retry to finish."));
    }
    let _ = std::fs::remove_dir_all(session.folder());
    Ok(())
}
