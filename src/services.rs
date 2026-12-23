//! Every long-lived part of the service, created once at start.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::apple::api::{API_ROOT, AppStoreConnect};
use crate::apple::identity::SigningIdentity;
use crate::apple::ocsp;
use crate::apple::provisioning::Provisioner;
use crate::config::{Settings, Values};
use crate::jobs::JobStore;
use crate::library::Library;
use crate::pipeline::Runner;

/// Asking Apple takes seconds, so the answer is reused for a while.
const STATUS_LIFETIME: Duration = Duration::from_secs(300);

/// The settings in effect with what was built from them. Replaced as a whole when settings change.
pub struct Active {
    pub settings: Settings,
    pub identity: Option<Arc<SigningIdentity>>,
    /// None until the certificate and Apple's key are set up.
    pub provisioner: Option<Arc<Provisioner>>,
}

#[derive(Default)]
struct Status {
    value: Option<Value>,
    collected: Option<Instant>,
}

pub struct Services {
    active: Arc<RwLock<Arc<Active>>>,
    pub store: Arc<JobStore>,
    pub library: Arc<Library>,
    pub runner: Arc<Runner>,
    api_root: String,
    status: Mutex<Status>,
    refreshing: AtomicBool,
    /// Held for writing while settings change, and for reading while a job is handed over.
    gate: RwLock<()>,
}

impl Services {
    pub fn build(settings: Settings) -> Result<Arc<Services>, String> {
        Services::with_api_root(settings, API_ROOT)
    }

    /// Like [`Self::build`], talking to another server than Apple's. Used by tests.
    pub fn with_api_root(settings: Settings, api_root: &str) -> Result<Arc<Services>, String> {
        let failed =
            |error: std::io::Error| format!("Cannot use the data folder {}: {error}", settings.data_dir.display());
        settings.create_folders().map_err(failed)?;
        let store = Arc::new(JobStore::open(settings.jobs_dir()).map_err(failed)?);
        let library = Arc::new(Library::open(settings.builds_dir(), settings.keep_builds).map_err(failed)?);
        remove_leftovers(&settings, &store);
        let work = settings.work_dir();
        let (identity, provisioner) = signing_services(&settings, api_root).unwrap_or_else(|error| {
            log::warn!("Signing disabled until credentials are corrected in Settings: {error}");
            (None, None)
        });
        let active = Arc::new(RwLock::new(Arc::new(Active { settings, identity, provisioner })));
        let runner = Arc::new(Runner::new(active.clone(), store.clone(), library.clone(), work));
        Ok(Arc::new(Services {
            active,
            store,
            library,
            runner,
            api_root: api_root.to_owned(),
            status: Mutex::default(),
            refreshing: AtomicBool::new(false),
            gate: RwLock::new(()),
        }))
    }

    pub fn active(&self) -> Arc<Active> {
        self.active.read().unwrap().clone()
    }

    pub fn ready(&self) -> bool {
        self.active().provisioner.is_some()
    }

    /// Hand a job to the runner; settings cannot change in between.
    pub fn while_settings_stay<T>(&self, work: impl FnOnce() -> T) -> T {
        let _gate = self.gate.read().unwrap();
        work()
    }

    /// Check new settings and switch to them only when they work.
    pub fn configure(&self, changes: Values, uploads: BTreeMap<String, Vec<u8>>) -> Result<(), String> {
        let is_access = |name: &String| matches!(name.as_str(), "password_hash" | "api_token");
        let only_access = uploads.is_empty() && changes.keys().all(is_access);
        let before = self.active();
        let pending = before.settings.change(changes, uploads)?;
        // Reading a certificate can take a moment, so nothing is locked yet.
        let (identity, provisioner) = if only_access {
            (before.identity.clone(), before.provisioner.clone())
        } else {
            signing_services(&pending.settings, &self.api_root)?
        };

        let _gate = self.gate.write().unwrap();
        if !Arc::ptr_eq(&before, &self.active()) {
            return Err("The settings were changed somewhere else. Reload the page and try again.".into());
        }
        if !only_access && self.store.all().iter().any(|job| !job.state().finished()) {
            return Err("Finish or cancel pending jobs before changing settings.".into());
        }
        let settings = pending.commit()?;
        self.library.set_keep_per_app(settings.keep_builds);
        *self.active.write().unwrap() = Arc::new(Active { settings, identity, provisioner });
        *self.status.lock().unwrap() = Status::default();
        Ok(())
    }

    /// The last known status, at once. An outdated one is renewed in the background.
    pub fn last_status(self: &Arc<Self>) -> Option<Value> {
        if !self.ready() {
            return Some(json!({"configured": false}));
        }
        let (value, fresh) = {
            let status = self.status.lock().unwrap();
            (status.value.clone(), status.collected.is_some_and(|at| at.elapsed() < STATUS_LIFETIME))
        };
        if !fresh && !self.refreshing.swap(true, Ordering::AcqRel) {
            let services = self.clone();
            std::thread::spawn(move || {
                services.collect_and_keep();
                services.refreshing.store(false, Ordering::Release);
            });
        }
        value
    }

    /// The status, asking Apple when there is no recent one or `refresh` is set. Takes seconds.
    pub fn status(&self, refresh: bool) -> Value {
        {
            let status = self.status.lock().unwrap();
            let fresh = status.collected.is_some_and(|at| at.elapsed() < STATUS_LIFETIME);
            if let Some(value) = status.value.as_ref().filter(|_| fresh && !refresh) {
                return value.clone();
            }
        }
        self.collect_and_keep()
    }

    fn collect_and_keep(&self) -> Value {
        let active = self.active();
        let value = self.collect(&active);
        if Arc::ptr_eq(&active, &self.active()) {
            *self.status.lock().unwrap() = Status { value: Some(value.clone()), collected: Some(Instant::now()) };
        }
        value
    }

    fn collect(&self, active: &Active) -> Value {
        let (Some(identity), Some(provisioner)) = (&active.identity, &active.provisioner) else {
            return json!({"configured": false});
        };
        let (revocation, devices) = std::thread::scope(|scope| {
            let revocation = scope.spawn(|| ocsp::check(identity));
            let devices = provisioner.devices();
            (revocation.join().expect("the check does not panic"), devices)
        });
        let folder = &active.settings.data_dir;
        json!({
            "configured": true,
            "version": crate::VERSION,
            "certificate": {
                "name": identity.common_name,
                "team": identity.team_id,
                "expires": identity.expires.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string(),
                "days_left": (identity.expires.as_second() - jiff::Timestamp::now().as_second()).div_euclid(86400),
                "ocsp": revocation.state,
                "revoked_at": revocation.revoked_at,
            },
            "api": {"ok": devices.is_ok(), "error": devices.as_ref().err().map(|error| error.message.clone()).unwrap_or_default()},
            "devices": devices.unwrap_or_default().into_iter().map(|(_, name)| name).collect::<Vec<_>>(),
            "storage": {
                "library_bytes": self.library.disk_usage(),
                "free_bytes": fs4::available_space(folder).unwrap_or(0),
                "total_bytes": fs4::total_space(folder).unwrap_or(0),
            },
            "checked": crate::jobs::now(),
        })
    }
}

type Signing = (Option<Arc<SigningIdentity>>, Option<Arc<Provisioner>>);

/// The certificate and the Apple connection, as far as the settings allow. Either is None while setup
/// is incomplete; broken files are an error that says what to fix.
fn signing_services(settings: &Settings, api_root: &str) -> Result<Signing, String> {
    let read = |path: &Option<std::path::PathBuf>| path.as_ref().and_then(|path| std::fs::read(path).ok());
    let identity = match read(&settings.cert_p12) {
        None => None,
        Some(data) => {
            let identity = SigningIdentity::from_p12(&data, &settings.cert_password);
            Some(Arc::new(
                identity
                    .map_err(|error| format!("Check the .p12 certificate, private key and export password. {error}"))?,
            ))
        }
    };
    let Some(key) = read(&settings.asc_key_file) else { return Ok((identity, None)) };
    let client = AppStoreConnect::new(api_root, &settings.asc_key_id, &settings.asc_issuer_id, &key)
        .map_err(|_| "Upload an unencrypted App Store Connect P-256 private key (.p8).")?;
    let Some(identity) = identity else { return Ok((None, None)) };
    if settings.asc_key_id.is_empty() || settings.asc_issuer_id.is_empty() {
        return Ok((Some(identity), None));
    }
    let provisioner = Provisioner::new(client, identity.clone(), settings.profiles_dir());
    Ok((Some(identity), Some(Arc::new(provisioner))))
}

/// Work folders of jobs that are no longer running (after a crash or restart) are garbage.
fn remove_leftovers(settings: &Settings, store: &JobStore) {
    for folder in std::fs::read_dir(settings.work_dir()).into_iter().flatten().flatten() {
        let open = store.get(&folder.file_name().to_string_lossy()).is_some_and(|job| !job.state().finished());
        if !open {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}
