//! Every long-lived part of the service, created once at start.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;

use crate::apple::api::{API_ROOT, ApiError, AppStoreConnect};
use crate::apple::identity::{SigningIdentity, new_certificate_request};
use crate::apple::provisioning::Provisioner;
use crate::apple::{ocsp, pkcs12};
use crate::config::{Settings, Values};
use crate::jobs::JobStore;
use crate::library::Library;
use crate::pipeline::Runner;

/// Asking Apple takes seconds, so the answer is reused for a while.
const STATUS_LIFETIME: Duration = Duration::from_secs(300);
const UNFINISHED_JOBS: &str = "Finish or cancel pending jobs before changing settings.";
const OTHER_ACCOUNT: &str = "Another team key is in use by now. Reload the page and try again.";

/// The settings in effect with what was built from them. Replaced as a whole when settings change.
pub struct Active {
    pub settings: Settings,
    pub identity: Option<Arc<SigningIdentity>>,
    /// None until the certificate and Apple's key are set up.
    pub provisioner: Option<Arc<Provisioner>>,
    /// Apple has named at least one device of this account. Asking takes too long for the start page.
    /// Another account gets a flag of its own, so a late answer about the old one changes nothing.
    has_devices: Arc<AtomicBool>,
}

/// A certificate that Apple was asked for and that is not saved yet.
struct Requested {
    key: Vec<u8>,
    request: String,
    /// None after an error. Apple may still have made it, so the next try looks for it first.
    certificate: Option<Vec<u8>>,
}

/// The certificate, the Apple account and this service. Without credentials only `configured` is there.
#[derive(Default, Serialize, ToSchema)]
#[schema(as = Status)]
pub struct ServiceStatus {
    configured: bool,
    #[serde(flatten)]
    #[schema(value_type = StatusDetails)]
    details: Option<StatusDetails>,
}

#[derive(Serialize, ToSchema)]
pub struct StatusDetails {
    #[schema(required = false, example = "3.0.0")]
    version: &'static str,
    #[schema(required = false)]
    certificate: CertificateStatus,
    /// Whether Apple answers.
    #[schema(required = false)]
    api: AppleStatus,
    /// Names of the registered devices.
    #[schema(required = false, example = json!(["iPhone 17 Pro"]))]
    devices: Vec<String>,
    #[schema(required = false)]
    storage: StorageStatus,
    /// When this was asked, as Unix time.
    #[schema(required = false)]
    checked: f64,
}

#[derive(Serialize, ToSchema)]
pub struct CertificateStatus {
    #[schema(example = "Apple Distribution: Jane Doe")]
    name: String,
    #[schema(example = "A1B2C3D4E5")]
    team: String,
    #[schema(example = "2027-12-05T12:58:22+00:00")]
    expires: String,
    #[schema(example = 347)]
    days_left: i64,
    /// `valid`, `revoked` or `unknown`.
    #[schema(example = "valid")]
    ocsp: String,
    revoked_at: String,
}

#[derive(Serialize, ToSchema)]
pub struct AppleStatus {
    ok: bool,
    error: String,
}

#[derive(Serialize, ToSchema)]
pub struct StorageStatus {
    library_bytes: u64,
    free_bytes: u64,
    total_bytes: u64,
}

impl ServiceStatus {
    fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("the status is plain data")
    }
}

struct Status {
    value: Option<Value>,
    /// When collecting `value` began, or the last change that made it outdated. What was asked before
    /// this is not kept.
    since: Instant,
}

impl Status {
    /// To be created after the change, so an answer that does not know about it is not kept.
    fn unknown() -> Status {
        Status { value: None, since: Instant::now() }
    }

    fn recent(&self) -> Option<&Value> {
        self.value.as_ref().filter(|_| self.since.elapsed() < STATUS_LIFETIME)
    }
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
    /// Held while a certificate is made, so a second click does not make another one. Keeps those that could
    /// not be saved for the next try, by Issuer ID, as an account only has room for a few.
    unsaved_certificates: Mutex<BTreeMap<String, Requested>>,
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
        let active =
            Arc::new(RwLock::new(Arc::new(Active { settings, identity, provisioner, has_devices: Arc::default() })));
        let runner = Arc::new(Runner::new(active.clone(), store.clone(), library.clone(), work));
        Ok(Arc::new(Services {
            active,
            store,
            library,
            runner,
            api_root: api_root.to_owned(),
            status: Mutex::new(Status::unknown()),
            refreshing: AtomicBool::new(false),
            gate: RwLock::new(()),
            unsaved_certificates: Mutex::default(),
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
        self.change(&self.active(), changes, uploads)
    }

    /// Like [`Self::configure`], but only if the settings are still the ones from `before`.
    fn change(&self, before: &Arc<Active>, changes: Values, uploads: BTreeMap<String, Vec<u8>>) -> Result<(), String> {
        let is_access = |name: &String| matches!(name.as_str(), "password_hash" | "api_token");
        let only_access = uploads.is_empty() && changes.keys().all(is_access);
        let pending = before.settings.change(changes, uploads)?;
        // Reading a certificate can take a moment, so nothing is locked yet.
        let (identity, provisioner) = if only_access {
            (before.identity.clone(), before.provisioner.clone())
        } else {
            signing_services(&pending.settings, &self.api_root)?
        };

        let _gate = self.gate.write().unwrap();
        if !Arc::ptr_eq(before, &self.active()) {
            return Err("The settings were changed somewhere else. Reload the page and try again.".into());
        }
        if !only_access && self.has_unfinished_jobs() {
            return Err(UNFINISHED_JOBS.into());
        }
        let settings = pending.commit()?;
        self.library.set_keep_per_app(settings.keep_builds);
        let same_account = account(&settings) == account(&before.settings);
        let has_devices = if same_account { before.has_devices.clone() } else { Arc::default() };
        *self.active.write().unwrap() = Arc::new(Active { settings, identity, provisioner, has_devices });
        self.forget_status();
        Ok(())
    }

    /// Nothing is left to set up: credentials, a device and an address iPhones accept.
    pub fn is_set_up(&self) -> bool {
        let active = self.active();
        let has_address = active.settings.public_url.starts_with("https://");
        active.provisioner.is_some() && has_address && active.has_devices.load(Ordering::Acquire)
    }

    /// The devices in the account of this team key, possibly none. Takes a moment.
    /// None once another account is in use: the page that asks for these is outdated.
    pub fn devices(&self, key_id: &str) -> Option<Result<Vec<Value>, String>> {
        let active = self.active();
        if active.settings.asc_key_id != key_id {
            return None;
        }
        let devices = self.apple(&active).and_then(|apple| apple.devices().map_err(|error| error.detail));
        // An empty list says nothing: a device may have been added since Apple put it together.
        if devices.as_ref().is_ok_and(|devices| !devices.is_empty()) {
            active.has_devices.store(true, Ordering::Release);
        }
        let same_account = Arc::ptr_eq(&active.has_devices, &self.active().has_devices);
        same_account.then_some(devices)
    }

    fn has_unfinished_jobs(&self) -> bool {
        self.store.all().iter().any(|job| !job.state().finished())
    }

    /// Apple's server with the stored team key. Works before there is a certificate.
    fn apple(&self, active: &Active) -> Result<AppStoreConnect, String> {
        connect(&active.settings, &self.api_root)?.ok_or_else(|| "Add the team key first.".into())
    }

    /// Store a team key once Apple has accepted it.
    pub fn connect_apple(&self, changes: Values, uploads: BTreeMap<String, Vec<u8>>) -> Result<(), String> {
        let before = self.active();
        let trial = before.settings.change(changes.clone(), uploads.clone())?;
        let apple = connect(&trial.settings, &self.api_root)?;
        let apple = apple.ok_or("Choose the team key and enter both IDs.")?;
        apple.certificates().map_err(|error| match error.status {
            401 => {
                "Apple does not know this key. Check the Key ID and the Issuer ID, and that it is a team key.".into()
            }
            403 => "This key is not allowed to manage certificates. Create a team key with the Admin role.".into(),
            _ => error.detail,
        })?;
        drop(trial); // deletes its copy of the key
        self.change(&before, changes, uploads)
    }

    /// Have Apple make a certificate for a new key, and use it. Only in the account of the team key `key_id`,
    /// which is the one people saw when they asked for it.
    pub fn create_certificate(&self, key_id: &str) -> Result<(), String> {
        let mut unsaved = self.unsaved_certificates.lock().unwrap();
        let before = self.active();
        let settings = &before.settings;
        if settings.asc_key_id != key_id {
            return Err(OTHER_ACCOUNT.into());
        }
        if settings.cert_p12.is_some() {
            return Err("There already is a certificate. Remove it in Settings first.".into());
        }
        // Checked before Apple is asked: the number of certificates per account is small.
        if settings.is_locked("CERT_P12") || settings.is_locked("CERT_P12_PASSWORD") {
            return Err("An environment variable controls this setting.".into());
        }
        if self.has_unfinished_jobs() {
            return Err(UNFINISHED_JOBS.into());
        }
        let issuer = &settings.asc_issuer_id;
        let certificate = self.request_certificate(&before, &mut unsaved)?;
        let password = crate::random_hex::<16>();
        let p12 = pkcs12::write(&unsaved[issuer].key, &certificate, &password)?;
        let changes = Values::from([("CERT_P12_PASSWORD".into(), password)]);
        self.change(&before, changes, BTreeMap::from([("CERT_P12".into(), p12)]))?;
        unsaved.remove(issuer);
        Ok(())
    }

    /// The certificate for the key in `unsaved`, which gets a new key if there is none for this account.
    fn request_certificate(
        &self, active: &Active, unsaved: &mut BTreeMap<String, Requested>,
    ) -> Result<Vec<u8>, String> {
        let apple = self.apple(active)?;
        let issuer = &active.settings.asc_issuer_id;
        let mut found = None;
        if let Some(earlier) = unsaved.get(issuer) {
            found = match &earlier.certificate {
                None => apple.find_certificate(&earlier.key).map_err(|error| error.detail)?,
                known => known.clone(),
            };
        } else {
            let (key, request) = new_certificate_request()?;
            unsaved.insert(issuer.clone(), Requested { key, request, certificate: None });
        }
        let certificate = match found {
            Some(certificate) => certificate,
            None => apple.create_certificate(&unsaved[issuer].request).map_err(|error: ApiError| match error.status {
                0 | 500.. => format!("{}. Try again in a moment.", error.detail.trim_end_matches('.')),
                409 => format!(
                    "{} Revoke a certificate you no longer use in the developer portal, or add your existing one as .p12.",
                    error.detail
                ),
                _ => error.detail,
            })?,
        };
        unsaved.get_mut(issuer).expect("it was asked for").certificate = Some(certificate.clone());
        Ok(certificate)
    }

    /// Register a device in the account of the team key `key_id`. Its place there cannot be taken back.
    pub fn add_device(&self, key_id: &str, name: &str, udid: &str) -> Result<(), String> {
        let active = self.active();
        if active.settings.asc_key_id != key_id {
            return Err(OTHER_ACCOUNT.into());
        }
        self.apple(&active)?.add_device(name, udid).map_err(|error| error.detail)?;
        active.has_devices.store(true, Ordering::Release);
        self.forget_status();
        Ok(())
    }

    fn forget_status(&self) {
        let mut status = self.status.lock().unwrap();
        *status = Status::unknown();
    }

    /// The last known status, at once. An outdated one is renewed in the background.
    pub fn last_status(self: &Arc<Self>) -> Option<Value> {
        if !self.ready() {
            return Some(ServiceStatus::default().to_json());
        }
        let (value, fresh) = {
            let status = self.status.lock().unwrap();
            (status.value.clone(), status.recent().is_some())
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
        let known = if refresh { None } else { self.status.lock().unwrap().recent().cloned() };
        known.unwrap_or_else(|| self.collect_and_keep())
    }

    fn collect_and_keep(&self) -> Value {
        loop {
            let since = Instant::now();
            let value = self.collect(&self.active());
            let mut status = self.status.lock().unwrap();
            if since > status.since {
                *status = Status { value: Some(value.clone()), since };
                return value;
            }
            // Someone who asked later was faster. Without an answer something changed, so ask again.
            if let Some(newer) = &status.value {
                return newer.clone();
            }
        }
    }

    fn collect(&self, active: &Active) -> Value {
        let (Some(identity), Some(provisioner)) = (&active.identity, &active.provisioner) else {
            return ServiceStatus::default().to_json();
        };
        let (revocation, devices) = std::thread::scope(|scope| {
            let revocation = scope.spawn(|| ocsp::check(identity));
            let devices = provisioner.devices();
            (revocation.join().expect("the check does not panic"), devices)
        });
        let folder = &active.settings.data_dir;
        let details = StatusDetails {
            version: crate::VERSION,
            certificate: CertificateStatus {
                name: identity.common_name.clone(),
                team: identity.team_id.clone(),
                expires: identity.expires.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string(),
                days_left: (identity.expires.as_second() - jiff::Timestamp::now().as_second()).div_euclid(86400),
                ocsp: revocation.state.to_string(),
                revoked_at: revocation.revoked_at.to_string(),
            },
            api: AppleStatus {
                ok: devices.is_ok(),
                error: devices.as_ref().err().map(|error| error.message.clone()).unwrap_or_default(),
            },
            devices: devices.unwrap_or_default().into_iter().map(|(_, name)| name).collect(),
            storage: StorageStatus {
                library_bytes: self.library.disk_usage(),
                free_bytes: fs4::available_space(folder).unwrap_or(0),
                total_bytes: fs4::total_space(folder).unwrap_or(0),
            },
            checked: crate::jobs::now(),
        };
        ServiceStatus { configured: true, details: Some(details) }.to_json()
    }
}

fn read(path: &Option<std::path::PathBuf>) -> Option<Vec<u8>> {
    std::fs::read(path.as_ref()?).ok()
}

/// What decides which Apple account is asked. Every uploaded key gets a path of its own.
fn account(settings: &Settings) -> (&Option<std::path::PathBuf>, &str, &str) {
    (&settings.asc_key_file, &settings.asc_key_id, &settings.asc_issuer_id)
}

/// Apple's server, or None while the key or one of its IDs is missing.
fn connect(settings: &Settings, api_root: &str) -> Result<Option<AppStoreConnect>, String> {
    let Some(key) = read(&settings.asc_key_file) else { return Ok(None) };
    let client = AppStoreConnect::new(api_root, &settings.asc_key_id, &settings.asc_issuer_id, &key)
        .map_err(|_| "Upload an unencrypted App Store Connect P-256 private key (.p8).")?;
    let complete = !settings.asc_key_id.is_empty() && !settings.asc_issuer_id.is_empty();
    Ok(complete.then_some(client))
}

type Signing = (Option<Arc<SigningIdentity>>, Option<Arc<Provisioner>>);

/// The certificate and the Apple connection, as far as the settings allow. Either is None while setup
/// is incomplete; broken files are an error that says what to fix.
fn signing_services(settings: &Settings, api_root: &str) -> Result<Signing, String> {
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
    let client = connect(settings, api_root)?;
    let (Some(client), Some(identity)) = (client, identity.clone()) else { return Ok((identity, None)) };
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
