//! The signing pipeline and the background worker that runs it.
//!
//! Jobs run one after another: signing uses every core, and the developer account is shared. Problems
//! with a single extension remove that extension (with a warning) instead of failing the job; only
//! problems with the app itself are fatal.
//!
//! upload → open → read → (the user reviews the options) → prepare → provision → sign → verify → publish

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Instant;

use serde_json::{Map, Value};

use crate::apple::provisioning::{ProvisionedBundle, Provisioner};
use crate::archive::Archive;
use crate::config::Settings;
use crate::count;
use crate::ipa::model::{AppInfo, Bundle, file_name, stem};
use crate::ipa::profile::ProfileInfo;
use crate::ipa::tree::Tree;
use crate::ipa::{icon, inspect, plists};
use crate::jobs::{Job, JobHandle, JobState, JobStore, StageState, new_id, now};
use crate::library::{Build, Library};
use crate::services::Active;
use crate::signing::fixes;
use crate::signing::options::SigningOptions;
use crate::signing::prepare::prepare;
use crate::signing::sign::{SignError, SignJob, sign};
use crate::signing::tweaks::{TweakFile, prepare_tweaks};
use crate::signing::verify::{VerifyReport, verify};

const MAX_SIGN_ATTEMPTS: usize = 3;
/// Bundles set up with Apple at the same time.
const PARALLEL_PROVISIONING: usize = 4;
/// Compression above this level shrinks files that already are compressed.
const LEVEL_WORTH_RECOMPRESSING: u32 = 7;

/// Why a job stopped early.
enum Stop {
    Cancelled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Stop::Failed(message)
    }
}

impl From<&str> for Stop {
    fn from(message: &str) -> Self {
        Stop::Failed(message.into())
    }
}

/// What the worker needs for one job. Kept in memory only.
#[derive(Default)]
struct Context {
    options: Mutex<SigningOptions>,
    cancelled: AtomicBool,
}

impl Context {
    fn check(&self) -> Result<(), Stop> {
        if self.cancelled.load(Ordering::Relaxed) { Err(Stop::Cancelled) } else { Ok(()) }
    }
}

pub struct Runner {
    active: Arc<RwLock<Arc<Active>>>,
    store: Arc<JobStore>,
    library: Arc<Library>,
    work: PathBuf,
    queue: Mutex<VecDeque<String>>,
    wake: Condvar,
    contexts: Mutex<HashMap<String, Arc<Context>>>,
    busy: Mutex<Option<String>>,
}

fn megabytes(bytes: u64) -> String {
    if bytes < 10_000_000 { format!("{:.1} MB", bytes as f64 / 1e6) } else { format!("{} MB", bytes / 1_000_000) }
}

/// Pick the app group every bundle should list first.
///
/// Tweaks such as zxPluginsInject redirect all shared data into the first group of each process, so app
/// and extensions only share data when that group is the same everywhere. Prefer the group most bundles
/// have, then `group.<bundle id>.*`, then the app's own order.
pub fn choose_primary_app_group(main: &[String], per_bundle: &[Vec<String>], main_bundle_id: &str) -> String {
    let own = format!("group.{main_bundle_id}");
    let preference = |(position, group): &(usize, &String)| {
        let bundles = per_bundle.iter().filter(|groups| groups.contains(group)).count();
        let is_own = **group == own || group.starts_with(&format!("{own}."));
        (std::cmp::Reverse(bundles), !is_own, *position)
    };
    main.iter().enumerate().min_by_key(preference).map(|(_, group)| group.clone()).unwrap_or_default()
}

impl Runner {
    pub fn new(active: Arc<RwLock<Arc<Active>>>, store: Arc<JobStore>, library: Arc<Library>, work: PathBuf) -> Runner {
        Runner {
            active,
            store,
            library,
            work,
            queue: Mutex::default(),
            wake: Condvar::new(),
            contexts: Mutex::default(),
            busy: Mutex::default(),
        }
    }

    pub fn start(self: &Arc<Self>) {
        let runner = self.clone();
        std::thread::Builder::new().name("signer".into()).spawn(move || runner.work_forever()).expect("threads start");
    }

    pub fn work_dir(&self, job: &str) -> PathBuf {
        self.work.join(job)
    }

    pub fn upload_path(&self, job: &str) -> PathBuf {
        self.work_dir(job).join("upload.ipa")
    }

    pub fn attachments_dir(&self, job: &str) -> PathBuf {
        self.work_dir(job).join("attachments")
    }

    pub fn is_busy(&self) -> bool {
        self.busy.lock().unwrap().is_some()
    }

    // What the web pages call

    /// Save a new job and queue it. The upload must already be at [`Self::upload_path`].
    pub fn submit(&self, mut job: Job, options: SigningOptions) -> std::io::Result<Arc<JobHandle>> {
        self.show_app_while_waiting(&mut job);
        if options != SigningOptions::default() {
            job.options = as_map(options.to_json());
        }
        // First, because the job can be cancelled as soon as it is in the store.
        let context = Context { options: Mutex::new(options), ..Context::default() };
        let id = job.id.clone();
        self.contexts.lock().unwrap().insert(id.clone(), Arc::new(context));
        let handle = self.store.add(job).inspect_err(|_| drop(self.contexts.lock().unwrap().remove(&id)))?;
        self.enqueue(&id);
        Ok(handle)
    }

    /// Name, version and icon straight from the archive, for the pages while the job waits.
    /// Any problem is ignored here; reading the app reports it properly.
    fn show_app_while_waiting(&self, job: &mut Job) {
        let mut peek = || -> Option<()> {
            let mut tree = Tree::new(Archive::open(&self.upload_path(&job.id)).ok()?).ok()?;
            let app = inspect::find_app(&mut tree, &mut Vec::new()).ok()?;
            let info = inspect::read_info(&tree, &app).ok()?;
            for (name, keys) in [
                ("name", &["CFBundleDisplayName", "CFBundleName"][..]),
                ("bundle_id", &["CFBundleIdentifier"]),
                ("version", &["CFBundleShortVersionString"]),
                ("build", &["CFBundleVersion"]),
            ] {
                job.app.insert(name.into(), plists::text(&info, keys).into());
            }
            let icon = icon::find(&tree, &app, &info).ok()??;
            job.has_icon = std::fs::write(self.store.icon_path(&job.id), icon).is_ok();
            Some(())
        };
        peek();
    }

    /// Go on with a job that waited for the user's options.
    pub fn continue_with(&self, job: &JobHandle, options: SigningOptions) -> Result<(), String> {
        job.update(|job| {
            if job.state != JobState::Review {
                return Err("This job is not waiting for options.".to_owned());
            }
            job.options = as_map(options.to_json());
            job.review_requested = false;
            job.state = JobState::Queued;
            *self.context(&job.id).options.lock().unwrap() = options;
            Ok(())
        })
        .map_err(|error| format!("Could not save the job: {error}"))??;
        self.enqueue(&job.id);
        Ok(())
    }

    /// A running job stops at its next check, a waiting one right away.
    pub fn cancel(&self, job: &JobHandle) {
        let mut queue = self.queue.lock().unwrap();
        let mut details = job.lock();
        if details.state.finished() {
            return;
        }
        // Set while the job is held, so it cannot start to wait for options without noticing.
        self.context(&job.id).cancelled.store(true, Ordering::Relaxed);
        if !matches!(details.state, JobState::Queued | JobState::Review) {
            return;
        }
        // From here on nobody else can continue it, cancel it or attach files while it is taken down.
        details.state = JobState::Running;
        drop(details);
        queue.retain(|id| *id != job.id);
        drop(queue);
        self.finish(job, JobState::Cancelled, "Cancelled.");
    }

    /// 1 for the next job in line, 0 when the job is not waiting.
    pub fn queue_position(&self, job: &str) -> usize {
        self.queue.lock().unwrap().iter().position(|id| id == job).map_or(0, |index| index + 1)
    }

    fn enqueue(&self, job: &str) {
        self.queue.lock().unwrap().push_back(job.to_owned());
        self.wake.notify_one();
    }

    // The worker thread

    /// A job's context, set up again if the service restarted while it waited for options.
    fn context(&self, job: &str) -> Arc<Context> {
        self.contexts.lock().unwrap().entry(job.to_owned()).or_default().clone()
    }

    fn work_forever(&self) {
        loop {
            let handle = {
                let mut queue = self.queue.lock().unwrap();
                loop {
                    // The state changes while the queue is held, so a job is never both cancelled and started.
                    if let Some(id) = queue.pop_front() {
                        let handle = self.store.get(&id).filter(|job| job.state() == JobState::Queued);
                        if let Some(handle) = handle {
                            handle.lock().state = JobState::Running;
                            *self.busy.lock().unwrap() = Some(id);
                            break handle;
                        }
                    } else {
                        queue = self.wake.wait(queue).unwrap();
                    }
                }
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(&handle)));
            match result {
                Ok(Ok(())) => {}
                Ok(Err(Stop::Cancelled)) => self.finish(&handle, JobState::Cancelled, "Cancelled."),
                Ok(Err(Stop::Failed(message))) => self.finish(&handle, JobState::Failed, &message),
                Err(_) => {
                    log::error!(job = handle.id.as_str(); "Unexpected error");
                    self.finish(&handle, JobState::Failed, "Unexpected internal error; see the service log.");
                }
            }
            *self.busy.lock().unwrap() = None;
        }
    }

    fn run(&self, job: &JobHandle) -> Result<(), Stop> {
        let context = self.context(&job.id);
        let (tree, app) = self.read_app(job)?;
        context.check()?;
        if job.lock().review_requested {
            job.info("Waiting for your options.");
            {
                let mut job = job.lock();
                context.check()?; // see `cancel`
                job.state = JobState::Review;
            }
            let _ = job.update(|_| ());
            return Ok(());
        }
        self.sign_app(job, &context, tree, app)
    }

    /// End a job, record why, and delete its working files.
    fn finish(&self, job: &JobHandle, state: JobState, message: &str) {
        job.write(if state == JobState::Failed { "error" } else { "info" }, message);
        // Working files go first: once a page shows the job as finished, nothing of it is left.
        let _ = std::fs::remove_dir_all(self.work_dir(&job.id));
        let saved = job.update(|job| {
            job.state = state;
            job.finished = Some(now());
            if state == JobState::Done {
                return;
            }
            job.error = message.to_owned();
            for stage in job.stages.iter_mut().filter(|stage| stage.state == StageState::Running) {
                stage.state = if state == JobState::Failed { StageState::Failed } else { StageState::Skipped };
                stage.finished = Some(now());
            }
        });
        if let Err(error) = saved {
            log::error!(job = job.id.as_str(); "Could not save the job: {error}");
        }
        self.contexts.lock().unwrap().remove(&job.id);
    }

    fn read_app(&self, job: &JobHandle) -> Result<(Tree, AppInfo), Stop> {
        job.start_stage("extract");
        let archive = Archive::open(&self.upload_path(&job.id))
            .map_err(|error| format!("The upload is not a usable IPA ({error})."))?;
        let mut tree = Tree::new(archive).map_err(|error| format!("The upload is not a usable IPA ({error})."))?;
        let summary = format!("{} unpacked, {}", megabytes(tree.unpacked_size()), count(tree.file_count(), "file"));
        job.finish_stage("extract", summary, StageState::Done);

        job.start_stage("inspect");
        let mut warnings = Vec::new();
        let app = inspect::inspect(&mut tree, &mut warnings)?;
        warnings.into_iter().for_each(|warning| job.warn(warning));
        if app.main().encrypted {
            return Err(
                "The app is still FairPlay-encrypted (downloaded from the App Store). Use a decrypted IPA.".into()
            );
        }
        if !job.lock().has_icon {
            let info = inspect::read_info(&tree, &app.folder).unwrap_or_default();
            match icon::find(&tree, &app.folder, &info) {
                Ok(Some(icon)) => job.lock().has_icon = std::fs::write(self.store.icon_path(&job.id), icon).is_ok(),
                Ok(None) => {}
                Err(warning) => job.warn(warning),
            }
        }
        job.lock().app = as_map(serde_json::to_value(&app).expect("app details are plain data"));
        log_summary(job, &app);
        job.finish_stage("inspect", describe_nested(app.nested()), StageState::Done);
        Ok((tree, app))
    }

    /// Sign the app; when a part of it cannot be signed, start over without that part.
    fn sign_app(&self, job: &JobHandle, context: &Context, tree: Tree, app: AppInfo) -> Result<(), Stop> {
        let active = self.active.read().unwrap().clone();
        let provisioner = active.provisioner.clone().ok_or("Configure signing in Settings first.")?;
        let options = context.options.lock().unwrap().clone();
        let mut left_out: BTreeSet<String> = BTreeSet::new();
        for attempt in 1..=MAX_SIGN_ATTEMPTS {
            if attempt > 1 {
                let parts: Vec<&str> = left_out.iter().map(String::as_str).collect();
                job.info(format!("Retrying without: {}", parts.join(", ")));
            }
            let mut options = options.clone();
            options.remove_extensions.extend(left_out.iter().cloned());
            // The list of files is cheap to copy, so every attempt starts from the untouched upload.
            let attempt = Attempt {
                runner: self,
                job,
                context,
                settings: &active.settings,
                provisioner: &provisioner,
                options,
                app: app.clone(),
            };
            let failed = attempt.run(tree.clone())?;
            if failed.is_empty() {
                return Ok(());
            }
            left_out.extend(failed);
        }
        Err("Signing kept failing for some extensions; see the log.".into())
    }
}

fn as_map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn log_summary(job: &JobHandle, app: &AppInfo) {
    let minimum = if app.minimum_os.is_empty() { "?" } else { &app.minimum_os };
    let nested = count(app.nested().len(), "nested bundle");
    job.info(format!("{} {} ({}), minimum iOS {minimum}, {nested}", app.name, app.version, app.bundle_id));
    for bundle in app.nested() {
        let point =
            if bundle.extension_point.is_empty() { String::new() } else { format!(" [{}]", bundle.extension_point) };
        let problems =
            if bundle.problems.is_empty() { String::new() } else { format!(": {}", bundle.problems.join(", ")) };
        job.write("debug", format!("  {}: {}{point}{problems}", bundle.relpath, bundle.bundle_id));
    }
    if !app.injected_dylibs.is_empty() {
        let names: Vec<&str> = app.injected_dylibs.iter().map(|library| file_name(library)).collect();
        job.info(format!("Non-system libraries: {}", names.join(", ")));
    }
    if app.redirects_app_groups {
        job.info("This app redirects app groups (zxPluginsInject); shared groups will be aligned.");
    }
}

/// For example `3 extensions, 1 watch app`, or `no extensions`.
fn describe_nested(nested: &[Bundle]) -> String {
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for bundle in nested {
        match kinds.iter_mut().find(|(noun, _)| *noun == bundle.kind.noun()) {
            Some((_, number)) => *number += 1,
            None => kinds.push((bundle.kind.noun(), 1)),
        }
    }
    let parts: Vec<String> = kinds.into_iter().map(|(noun, number)| count(number, noun)).collect();
    if parts.is_empty() { "no extensions".into() } else { parts.join(", ") }
}

/// One try at prepare → provision → sign → verify → publish.
struct Attempt<'a> {
    runner: &'a Runner,
    job: &'a JobHandle,
    context: &'a Context,
    settings: &'a Settings,
    provisioner: &'a Provisioner,
    options: SigningOptions,
    app: AppInfo,
}

impl Attempt<'_> {
    /// Returns the extensions to leave out on the next try; an empty list means the job is done.
    fn run(mut self, mut tree: Tree) -> Result<Vec<String>, Stop> {
        self.job.lock().fixes.clear();
        let libraries = self.prepare(&mut tree)?;
        self.context.check()?;

        let (provisioned, group, failed) = self.provision()?;
        if !failed.is_empty() {
            return Ok(failed);
        }
        self.context.check()?;

        let signed_ipa = self.runner.work_dir(&self.job.id).join("signed.ipa");
        let seconds = self.sign(tree, &provisioned, group, libraries, &signed_ipa)?;
        let failed = self.verify(&signed_ipa, &provisioned)?;
        if !failed.is_empty() {
            return Ok(failed);
        }
        self.context.check()?;
        self.publish(&signed_ipa, &provisioned, seconds)?;
        Ok(Vec::new())
    }

    fn attachment(&self, name: &str) -> Result<Vec<u8>, Stop> {
        let path = self.runner.attachments_dir(&self.job.id).join(name);
        std::fs::read(path).map_err(|_| Stop::Failed(format!("{name} was not uploaded")))
    }

    fn add_fix(&self, fix: Value) {
        let mut job = self.job.lock();
        if job.fixes.iter().all(|existing| existing["key"] != fix["key"]) {
            job.fixes.push(fix);
        }
    }

    fn prepare(&mut self, tree: &mut Tree) -> Result<Vec<(String, Vec<u8>)>, Stop> {
        let job = self.job;
        job.start_stage("prepare");
        let report = prepare(tree, &mut self.app, &self.options, self.provisioner.team_id())?;
        report.notes.iter().for_each(|note| job.info(note.clone()));
        report.warnings.into_iter().for_each(|warning| job.warn(warning));
        job.lock().changes = report.notes;

        let mut libraries = Vec::new();
        if !self.options.inject.is_empty() {
            let files = self.options.inject.iter();
            let files: Result<Vec<TweakFile>, Stop> =
                files.map(|name| Ok(TweakFile { name: name.clone(), data: self.attachment(name)? })).collect();
            let tweaks = prepare_tweaks(files?, tree, &self.app.folder)?;
            tweaks.copied.iter().for_each(|item| job.info(format!("Added {item}")));
            tweaks.notes.iter().for_each(|note| job.info(note.clone()));
            tweaks.warnings.into_iter().for_each(|warning| job.warn(warning));
            libraries = tweaks.dylibs;
            let names: Vec<&str> = libraries.iter().map(|(name, _)| name.as_str()).collect();
            job.info(format!("Injecting {}", names.join(", ")));
        }
        job.finish_stage("prepare", format!("{} to sign", count(self.app.bundles.len(), "bundle")), StageState::Done);
        Ok(libraries)
    }

    /// Get an App ID and a profile from Apple for every bundle, several at a time.
    ///
    /// Returns the provisioned bundles, the app group they should all list first, and the extensions
    /// that could not be provisioned.
    fn provision(&self) -> Result<(Vec<ProvisionedBundle>, String, Vec<String>), Stop> {
        let job = self.job;
        job.start_stage("provision");
        let (devices, certificate) = std::thread::scope(|scope| {
            let certificate = scope.spawn(|| self.provisioner.certificate_id().map(drop));
            (self.provisioner.devices(), certificate.join().expect("the lookup does not panic"))
        });
        let devices = devices.map_err(|error| error.message)?;
        certificate.map_err(|error| error.message)?;
        let names: Vec<&str> = devices.iter().map(|(_, name)| name.as_str()).collect();
        job.info(format!("Devices: {}", names.join(", ")));
        let devices: BTreeSet<String> = devices.iter().map(|(id, _)| id.clone()).collect();

        let bundles = &self.app.bundles;
        let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let results: Vec<Mutex<Option<_>>> = bundles.iter().map(|_| Mutex::new(None)).collect();
        let say = |message: String| job.info(message);
        let warn = |message: String| job.warn(message);
        std::thread::scope(|scope| {
            for _ in 0..PARALLEL_PROVISIONING.min(bundles.len()) {
                scope.spawn(|| {
                    while self.context.check().is_ok() {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(bundle) = bundles.get(index) else { return };
                        let result = self.provisioner.provision(
                            bundle,
                            &self.app.bundle_id,
                            &self.app.name,
                            &devices,
                            &say,
                            &warn,
                        );
                        let fatal = result.as_ref().is_err_and(|error| error.fatal);
                        *results[index].lock().unwrap() = Some(result);
                        let finished = done.fetch_add(1, Ordering::Relaxed) + 1;
                        let share = finished as f64 / bundles.len() as f64;
                        job.progress("provision", share, &format!("{finished} of {}", bundles.len()));
                        if fatal {
                            next.store(bundles.len(), Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        self.context.check()?;

        let (mut provisioned, mut failed) = (Vec::new(), Vec::new());
        for (bundle, result) in bundles.iter().zip(results) {
            match result.into_inner().unwrap() {
                Some(Ok(result)) => provisioned.push(result),
                Some(Err(error)) if error.fatal => return Err(Stop::Failed(error.message)),
                Some(Err(error)) => {
                    job.warn(format!("{} could not be provisioned and was removed: {error}", bundle.relpath));
                    failed.push(bundle.relpath.clone());
                }
                None => {} // another bundle's fatal error stopped the work
            }
        }
        job.lock().provisioning = provisioned.iter().map(ProvisionedBundle::to_json).collect();
        let groups: Vec<Vec<String>> = provisioned.iter().map(|bundle| bundle.profile.app_groups()).collect();
        let main_groups = groups.first().cloned().unwrap_or_default();
        let group = choose_primary_app_group(&main_groups, &groups, &self.app.bundle_id);
        self.flag_missing_groups(&provisioned, &group);
        if !failed.is_empty() {
            job.finish_stage("provision", format!("{} failed", count(failed.len(), "extension")), StageState::Failed);
            return Ok((provisioned, group, failed));
        }
        let reused = provisioned.iter().filter(|bundle| !bundle.created_profile).count();
        let summary = format!("{}, {reused} reused", count(provisioned.len(), "profile"));
        job.finish_stage("provision", summary, StageState::Done);
        Ok((provisioned, group, failed))
    }

    /// Bundles that want an app group but whose App ID has none need a change only the user can make.
    fn flag_missing_groups(&self, provisioned: &[ProvisionedBundle], group: &str) {
        for result in provisioned {
            let original = self.app.bundles.iter().find(|bundle| bundle.relpath == result.relpath);
            if original.is_none_or(|bundle| bundle.app_groups.is_empty()) || !result.profile.app_groups().is_empty() {
                continue;
            }
            let name = if result.relpath.is_empty() { &self.app.name } else { stem(&result.relpath) };
            self.job.warn(format!("{name} has no app group yet. See \"Give {name} an app group\" for how to fix it."));
            self.add_fix(fixes::group_missing(
                &self.app.name,
                &result.relpath,
                &result.app_id,
                &result.record_id,
                group,
            ));
        }
    }

    /// Returns the seconds it took.
    fn sign(
        &self, tree: Tree, provisioned: &[ProvisionedBundle], group: String, libraries: Vec<(String, Vec<u8>)>,
        output: &Path,
    ) -> Result<f64, Stop> {
        let job = self.job;
        job.start_stage("sign");
        if !group.is_empty() {
            job.info(format!("Shared app group: {group}"));
        }
        let icon = match self.options.icon.as_str() {
            "" => None,
            name => Some(
                icon::standard_png(&self.attachment(name)?)
                    .ok_or("The custom icon is not a PNG picture of at most 4096 pixels.")?,
            ),
        };
        let started = Instant::now();
        let level = self.options.zip_level.unwrap_or(self.settings.zip_level);
        let profiles: BTreeMap<String, ProfileInfo> =
            provisioned.iter().map(|bundle| (bundle.relpath.clone(), bundle.profile.clone())).collect();
        let request = SignJob {
            tree,
            app: &self.app,
            identity: self.provisioner.identity(),
            profiles,
            primary_group: group,
            add_libraries: libraries,
            add_to_extensions: self.options.inject_into_extensions,
            remove_libraries: self.options.remove_dylibs.clone(),
            icon,
            zip_level: level,
            recompress: level >= LEVEL_WORTH_RECOMPRESSING,
        };
        let signed = sign(request, output, &|share, label| {
            job.progress("sign", share, label);
            self.context.check().is_ok()
        });
        let signed = signed.map_err(|error| match error {
            SignError::Cancelled => Stop::Cancelled,
            SignError::Failed(message) => Stop::Failed(format!("Signing failed: {message}")),
        })?;
        let seconds = started.elapsed().as_secs_f64();
        let size = std::fs::metadata(output).map_or(0, |data| data.len());
        job.finish_stage(
            "sign",
            format!("{} in {seconds:.1} s, {}", count(signed, "item"), megabytes(size)),
            StageState::Done,
        );
        Ok(seconds)
    }

    /// Returns the extensions that failed; fails the job if the app itself did.
    fn verify(&self, ipa: &Path, provisioned: &[ProvisionedBundle]) -> Result<Vec<String>, Stop> {
        let job = self.job;
        job.start_stage("verify");
        let report = verify(ipa, self.app.redirects_app_groups)?;
        job.lock().verify = as_map(report.to_json());
        for check in &report.bundles {
            let label = if check.relpath.is_empty() { "app" } else { &check.relpath };
            let status = if check.ok() { "ok".into() } else { format!("FAILED: {}", check.errors.join("; ")) };
            let push = if check.relpath.is_empty() {
                format!(", push {}", check.aps_environment.as_deref().unwrap_or("off"))
            } else {
                String::new()
            };
            job.write(if check.ok() { "info" } else { "error" }, format!("{label}: {}{push}: {status}", check.app_id));
            check.warnings.iter().for_each(|warning| job.warn(warning.clone()));
        }
        self.flag_unshared_groups(&report, provisioned);
        let failed: Vec<String> =
            report.bundles.iter().filter(|check| !check.ok()).map(|check| check.relpath.clone()).collect();
        if report.bundles.is_empty() || failed.iter().any(String::is_empty) {
            job.finish_stage("verify", "the app itself failed", StageState::Failed);
            return Err("The signed app failed verification; see the log.".into());
        }
        if failed.is_empty() {
            job.finish_stage("verify", format!("{} ok", count(report.bundles.len(), "bundle")), StageState::Done);
        } else {
            job.finish_stage("verify", format!("{} failed", count(failed.len(), "extension")), StageState::Failed);
        }
        Ok(failed)
    }

    /// Extensions whose first app group differs from the app's cannot see its data; only the user can fix that.
    fn flag_unshared_groups(&self, report: &VerifyReport, provisioned: &[ProvisionedBundle]) {
        for check in report.bundles.iter().filter(|check| !check.main_group_if_different.is_empty()) {
            let Some(bundle) = provisioned.iter().find(|bundle| bundle.relpath == check.relpath) else { continue };
            let (app, name) = (&self.app.name, stem(&check.relpath));
            self.job.warn(format!("{name} cannot see {app}'s data yet. See \"Let {name} see {app}'s data\"."));
            self.add_fix(fixes::group_not_shared(
                app,
                &check.relpath,
                &bundle.app_id,
                &bundle.record_id,
                &check.first_app_group,
                &check.main_group_if_different,
            ));
        }
    }

    /// Move the signed IPA into the library, where it can be installed.
    fn publish(&self, ipa: &Path, provisioned: &[ProvisionedBundle], seconds: f64) -> Result<(), Stop> {
        let (job, app, runner) = (self.job, &self.app, self.runner);
        job.start_stage("publish");
        let expires = provisioned.iter().filter(|bundle| bundle.profile.expires.is_some());
        let expires = expires.min_by_key(|bundle| bundle.profile.expires).map(|bundle| bundle.profile.expires_text());
        let build = {
            let job = job.lock();
            Build {
                build_id: new_id::<2>(),
                bundle_id: app.bundle_id.clone(),
                name: app.name.clone(),
                version: app.version.clone(),
                build: app.build.clone(),
                job_id: job.id.clone(),
                source: job.filename.clone(),
                original_bundle_id: job.app_text("bundle_id").to_owned(),
                minimum_os: app.minimum_os.clone(),
                options: self.options.summary(),
                warnings: job.warnings.clone(),
                changes: job.changes.clone(),
                provisioning: job.provisioning.clone(),
                verify: job.verify.clone(),
                profile_expires: expires.unwrap_or_default(),
                signing_seconds: (seconds * 10.0).round() / 10.0,
                fixes: job.fixes.clone(),
                signing_options: as_map(self.options.to_json()),
                ..Build::default()
            }
        };
        let icon = runner.store.icon_path(&job.id);
        let upload = runner.upload_path(&job.id);
        let build = runner
            .library
            .add(build, ipa, Some(&icon), Some(&upload))
            .map_err(|error| format!("Could not store the signed app: {error}"))?;
        job.lock().build_id = build.build_id.clone();
        job.finish_stage("publish", "", StageState::Done);
        runner.finish(job, JobState::Done, &format!("Done: {} {} is ready to install.", app.name, app.version));
        Ok(())
    }
}
