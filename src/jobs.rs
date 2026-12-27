//! Jobs: one upload and everything that happens to it, watched by the web pages.
//!
//! A job's state is saved as JSON after every change (at most once a second while it runs), so the
//! history survives restarts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::watch;
use utoipa::ToSchema;

use crate::apple::provisioning::ProvisionedPart;
use crate::ipa::model::AppInfo;
use crate::signing::fixes::Fix;
use crate::signing::options::SigningOptions;
use crate::signing::verify::Verification;

const MAX_LOG_ENTRIES: usize = 5000;
const SAVE_INTERVAL: Duration = Duration::from_secs(1);

/// The steps of a job: key, name, and how long it usually takes compared with the others.
const STAGES: [(&str, &str, f64); 8] = [
    ("upload", "Upload", 3.0),
    ("extract", "Open the IPA", 0.5),
    ("inspect", "Read the app", 1.0),
    ("prepare", "Prepare", 0.5),
    ("provision", "Get permission from Apple", 5.0),
    ("sign", "Sign", 5.0),
    ("verify", "Double-check", 1.0),
    ("publish", "Ready to install", 0.5),
];

pub fn now() -> f64 {
    jiff::Timestamp::now().as_microsecond() as f64 / 1e6
}

/// Date, time and a few random characters: sortable and hard to guess.
pub fn new_id<const RANDOM: usize>() -> String {
    format!("{}-{}", jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S"), crate::random_hex::<RANDOM>())
}

/// `review` waits for its settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    #[default]
    Queued,
    Running,
    Review,
    Done,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn finished(self) -> bool {
        matches!(self, JobState::Done | JobState::Failed | JobState::Cancelled)
    }

    pub fn label(self) -> &'static str {
        match self {
            JobState::Queued => "Waiting",
            JobState::Running => "Working",
            JobState::Review => "Waiting for you",
            JobState::Done => "Ready to install",
            JobState::Failed => "Didn't work",
            JobState::Cancelled => "Cancelled",
        }
    }

    pub fn class(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Review => "review",
            JobState::Done => "done",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum StageState {
    #[default]
    Pending,
    Running,
    Done,
    Skipped,
    Failed,
}

/// One step of a job.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Stage {
    #[schema(required, example = "sign")]
    pub key: String,
    #[schema(required, example = "Sign")]
    pub label: String,
    #[schema(required)]
    pub state: StageState,
    #[schema(required)]
    pub started: Option<f64>,
    #[schema(required)]
    pub finished: Option<f64>,
    /// How long it took so far. Filled in when a job is shown.
    #[schema(required, example = 2.4)]
    pub seconds: Option<f64>,
    /// 0 to 1 when known.
    #[schema(required, example = 1.0)]
    pub progress: Option<f64>,
    #[schema(required)]
    pub detail: String,
}

impl Stage {
    pub fn duration(&self) -> Option<f64> {
        self.started.map(|started| self.finished.unwrap_or_else(now) - started)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LogEntry {
    /// When, as Unix time.
    pub t: f64,
    /// `debug`, `info`, `warning` or `error`.
    #[schema(example = "info")]
    pub level: String,
    pub message: String,
    /// Key of the stage it belongs to.
    #[serde(default)]
    #[schema(required)]
    pub stage: String,
}

/// How the file arrived.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Upload {
    #[schema(required = false)]
    pub bytes: u64,
    #[schema(required = false)]
    pub seconds: f64,
    #[schema(required = false)]
    pub mb_per_s: Option<f64>,
    /// The stored original of an earlier build was used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reused: Option<bool>,
}

impl Upload {
    pub fn to_map(&self) -> Map<String, Value> {
        let Ok(Value::Object(map)) = serde_json::to_value(self) else { unreachable!("a struct becomes an object") };
        map
    }
}

/// One upload and everything that happens to it.
// `upload`, `app`, `provisioning`, `verify` and `fixes` hold the results of their steps as plain data.
// Fields other versions saved and this one does not know are ignored.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Job {
    #[schema(example = "20261223-101500-a1b2c3")]
    pub id: String,
    #[schema(example = "app.ipa")]
    pub filename: String,
    /// Unix time in seconds, like every moment here.
    #[schema(example = 1798020900.5)]
    pub created: f64,
    pub state: JobState,
    /// Whether the job stops to ask for its settings.
    pub review_requested: bool,
    pub stages: Vec<Stage>,
    pub log: Vec<LogEntry>,
    pub warnings: Vec<String>,
    /// Why it failed.
    pub error: String,
    #[schema(value_type = Upload)]
    pub upload: Map<String, Value>,
    #[schema(value_type = AppInfo)]
    pub app: Map<String, Value>,
    #[schema(value_type = SigningOptions)]
    pub options: Map<String, Value>,
    /// What was changed in the app.
    pub changes: Vec<String>,
    #[schema(value_type = Vec<ProvisionedPart>)]
    pub provisioning: Vec<Value>,
    #[schema(value_type = Verification)]
    pub verify: Map<String, Value>,
    /// Empty until the app is signed.
    #[schema(example = "20261223-101504-9f3c")]
    pub build_id: String,
    #[schema(example = 1798020904.7)]
    pub finished: Option<f64>,
    /// Names of the tweaks and icons that were added.
    pub attachments: Vec<String>,
    #[schema(value_type = Vec<Fix>)]
    pub fixes: Vec<Value>,
    /// The build that is signed again.
    pub source_build: String,
    pub has_icon: bool,
    /// Log lines dropped from the front, so positions stay valid for open pages.
    #[serde(skip)]
    dropped: usize,
}

impl Job {
    pub fn new(id: String, filename: String, review: bool) -> Job {
        let stage = |(key, label, _): &(&str, &str, f64)| Stage {
            key: (*key).into(),
            label: (*label).into(),
            ..Stage::default()
        };
        Job {
            id,
            filename,
            created: now(),
            review_requested: review,
            stages: STAGES.iter().map(stage).collect(),
            ..Job::default()
        }
    }

    pub fn stage(&mut self, key: &str) -> &mut Stage {
        let index = self.stages.iter().position(|stage| stage.key == key).unwrap_or_else(|| {
            self.stages.push(Stage { key: key.into(), label: key.into(), ..Stage::default() });
            self.stages.len() - 1
        });
        &mut self.stages[index]
    }

    pub fn running_stage(&self) -> Option<&Stage> {
        self.stages.iter().find(|stage| stage.state == StageState::Running)
    }

    /// Overall progress from 0 to 1.
    pub fn progress(&self) -> f64 {
        let share = |stage: &Stage| match stage.state {
            StageState::Done | StageState::Skipped => 1.0,
            StageState::Running => stage.progress.unwrap_or(0.0),
            _ => 0.0,
        };
        let weight =
            |stage: &Stage| STAGES.iter().find(|(key, ..)| *key == stage.key).map_or(1.0, |(.., weight)| *weight);
        let total: f64 = self.stages.iter().map(weight).sum();
        let done: f64 = self.stages.iter().map(|stage| weight(stage) * share(stage)).sum();
        if total > 0.0 { (done / total).min(1.0) } else { 0.0 }
    }

    pub fn app_text(&self, key: &str) -> &str {
        self.app.get(key).and_then(Value::as_str).unwrap_or_default()
    }

    /// The app's name, or the file's while it is not known.
    pub fn title(&self) -> &str {
        Some(self.app_text("name")).filter(|name| !name.is_empty()).unwrap_or(&self.filename)
    }

    /// How many log lines were ever written.
    pub fn log_total(&self) -> usize {
        self.dropped + self.log.len()
    }

    pub fn log_since(&self, since: usize) -> &[LogEntry] {
        &self.log[since.saturating_sub(self.dropped).min(self.log.len())..]
    }

    /// The job as saved and as the API shows it. Only log lines from `since` on are included.
    pub fn view(&self, since: usize) -> JobView {
        let mut job = Job { log: self.log_since(since).to_vec(), ..self.without_log() };
        for stage in &mut job.stages {
            stage.seconds = stage.duration();
        }
        JobView { job, log_total: self.log_total(), progress: (self.progress() * 1e4).round() / 1e4 }
    }

    fn without_log(&self) -> Job {
        // The log can be long, so it is not cloned only to be thrown away.
        Job {
            id: self.id.clone(),
            filename: self.filename.clone(),
            created: self.created,
            state: self.state,
            review_requested: self.review_requested,
            stages: self.stages.clone(),
            log: Vec::new(),
            warnings: self.warnings.clone(),
            error: self.error.clone(),
            upload: self.upload.clone(),
            app: self.app.clone(),
            options: self.options.clone(),
            changes: self.changes.clone(),
            provisioning: self.provisioning.clone(),
            verify: self.verify.clone(),
            build_id: self.build_id.clone(),
            finished: self.finished,
            attachments: self.attachments.clone(),
            fixes: self.fixes.clone(),
            source_build: self.source_build.clone(),
            has_icon: self.has_icon,
            dropped: self.dropped,
        }
    }
}

/// A job with what is worked out from it.
#[derive(Debug, Serialize, ToSchema)]
pub struct JobView {
    #[serde(flatten)]
    pub job: Job,
    /// Pass it as `since` to get only new lines.
    #[schema(example = 42)]
    pub log_total: usize,
    /// 0 to 1.
    #[schema(example = 1.0)]
    pub progress: f64,
}

/// A job that several threads can use, with a counter that goes up on every change.
pub struct JobHandle {
    pub id: String,
    job: Mutex<Job>,
    path: PathBuf,
    changes: watch::Sender<u64>,
    file: Mutex<SavedFile>,
}

/// Held while the file of a job is written or deleted.
#[derive(Default)]
struct SavedFile {
    last_save: Option<Instant>,
    /// Whoever still uses the job must not bring its file back.
    deleted: bool,
}

impl JobHandle {
    fn new(job: Job, folder: &Path) -> JobHandle {
        JobHandle {
            path: folder.join(format!("{}.json", job.id)),
            id: job.id.clone(),
            job: Mutex::new(job),
            changes: watch::Sender::new(1),
            file: Mutex::default(),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Job> {
        self.job.lock().unwrap()
    }

    pub fn state(&self) -> JobState {
        self.lock().state
    }

    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Change the job and save it right away.
    pub fn update<T>(&self, change: impl FnOnce(&mut Job) -> T) -> std::io::Result<T> {
        let result = change(&mut self.lock());
        self.changes.send_modify(|count| *count += 1);
        self.save()?;
        Ok(result)
    }

    /// Change the job; saved now or with one of the next changes. Used for frequent small updates.
    fn touch(&self, change: impl FnOnce(&mut Job)) {
        change(&mut self.lock());
        self.changes.send_modify(|count| *count += 1);
        let due = self.file.lock().unwrap().last_save.is_none_or(|last| last.elapsed() >= SAVE_INTERVAL);
        if due && let Err(error) = self.save() {
            log::error!(job = self.id.as_str(); "Could not save the job: {error}");
        }
    }

    /// Written to a temporary file first, so a crash never leaves half a job behind.
    fn save(&self) -> std::io::Result<()> {
        let mut file = self.file.lock().unwrap();
        if file.deleted {
            return Ok(());
        }
        let data = serde_json::to_vec(&self.lock().view(0)).expect("jobs are plain data");
        let temporary = self.path.with_extension("tmp");
        std::fs::write(&temporary, data)?;
        std::fs::rename(&temporary, &self.path)?;
        file.last_save = Some(Instant::now());
        Ok(())
    }

    fn delete_file(&self) {
        let mut file = self.file.lock().unwrap();
        file.deleted = true;
        let _ = std::fs::remove_file(&self.path);
    }

    fn save_or_log(&self, change: impl FnOnce(&mut Job)) {
        if let Err(error) = self.update(change) {
            log::error!(job = self.id.as_str(); "Could not save the job: {error}");
        }
    }

    pub fn write(&self, level: &str, message: impl Into<String>) {
        let message = message.into();
        let severity = level.parse().unwrap_or(log::Level::Warn);
        log::log!(severity, job = self.id.as_str(); "{message}");
        self.touch(|job| {
            let stage = job.running_stage().map(|stage| stage.key.clone()).unwrap_or_default();
            job.log.push(LogEntry { t: now(), level: level.into(), message, stage });
            if job.log.len() > MAX_LOG_ENTRIES {
                let extra = job.log.len() - MAX_LOG_ENTRIES;
                job.log.drain(..extra);
                job.dropped += extra;
            }
        });
    }

    pub fn info(&self, message: impl Into<String>) {
        self.write("info", message);
    }

    /// Log a warning and list it among the job's warnings.
    pub fn warn(&self, message: impl Into<String>) {
        let message = message.into();
        self.touch(|job| {
            if !job.warnings.contains(&message) {
                job.warnings.push(message.clone());
            }
        });
        self.write("warning", message);
    }

    pub fn start_stage(&self, key: &str) {
        self.save_or_log(|job| {
            let label = std::mem::take(&mut job.stage(key).label);
            *job.stage(key) =
                Stage { key: key.into(), label, state: StageState::Running, started: Some(now()), ..Stage::default() };
        });
    }

    pub fn finish_stage(&self, key: &str, detail: impl Into<String>, state: StageState) {
        self.save_or_log(|job| {
            let stage = job.stage(key);
            stage.state = state;
            stage.finished = Some(now());
            stage.started = stage.started.or(stage.finished);
            stage.detail = detail.into();
            if state == StageState::Done {
                stage.progress = Some(1.0);
            }
        });
    }

    pub fn progress(&self, key: &str, share: f64, detail: &str) {
        self.touch(|job| {
            let stage = job.stage(key);
            stage.progress = Some(share.clamp(0.0, 1.0));
            stage.detail = detail.into();
        });
    }
}

/// All jobs, in memory and on disk.
pub struct JobStore {
    folder: PathBuf,
    jobs: Mutex<HashMap<String, Arc<JobHandle>>>,
}

impl JobStore {
    /// Load the saved jobs. Ones that were busy when the service stopped are marked as failed.
    pub fn open(folder: PathBuf) -> std::io::Result<JobStore> {
        let mut jobs = HashMap::new();
        for file in std::fs::read_dir(&folder)? {
            let path = file?.path();
            if path.extension().is_none_or(|ending| ending != "json") {
                continue;
            }
            let loaded = std::fs::read(&path).map_err(|error| error.to_string());
            let mut job: Job =
                match loaded.and_then(|data| serde_json::from_slice(&data).map_err(|error| error.to_string())) {
                    Ok(job) => job,
                    Err(error) => {
                        log::warn!("Ignoring unreadable job file {}: {error}", path.display());
                        continue;
                    }
                };
            if path.file_stem().is_none_or(|stem| stem != job.id.as_str()) {
                log::warn!("Ignoring job file {} with another job's id", path.display());
                continue;
            }
            if !job.state.finished() && job.state != JobState::Review {
                job.state = JobState::Failed;
                job.error = "Interrupted by a restart of the service.".into();
                for stage in job.stages.iter_mut().filter(|stage| stage.state == StageState::Running) {
                    stage.state = StageState::Failed;
                }
            }
            jobs.insert(job.id.clone(), Arc::new(JobHandle::new(job, &folder)));
        }
        Ok(JobStore { folder, jobs: Mutex::new(jobs) })
    }

    pub fn add(&self, job: Job) -> std::io::Result<Arc<JobHandle>> {
        let handle = Arc::new(JobHandle::new(job, &self.folder));
        handle.save()?;
        self.jobs.lock().unwrap().insert(handle.id.clone(), handle.clone());
        Ok(handle)
    }

    pub fn get(&self, id: &str) -> Option<Arc<JobHandle>> {
        self.jobs.lock().unwrap().get(id).cloned()
    }

    /// Newest first.
    pub fn all(&self) -> Vec<Arc<JobHandle>> {
        let mut jobs: Vec<(f64, Arc<JobHandle>)> =
            self.jobs.lock().unwrap().values().map(|job| (job.lock().created, job.clone())).collect();
        jobs.sort_by(|a, b| b.0.total_cmp(&a.0));
        jobs.into_iter().map(|(_, job)| job).collect()
    }

    pub fn icon_path(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.png"))
    }

    pub fn delete(&self, id: &str) {
        let removed = self.jobs.lock().unwrap().remove(id);
        if let Some(job) = removed {
            job.delete_file();
            let _ = std::fs::remove_file(self.icon_path(id));
        }
    }
}
