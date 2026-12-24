//! Signed builds and how they are stored.
//!
//! Layout: `apps/<bundle id>/<build id>/{app.ipa, meta.json, icon.png}`; the newest build of an app
//! also keeps `source.ipa`. The install token in `meta.json` is the only secret needed to install a
//! build, because iOS fetches the app without logging in.

use std::cmp::Reverse;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use utoipa::ToSchema;

use crate::apple::provisioning::ProvisionedPart;
use crate::config::KEEP_ALL_BUILDS;
use crate::ipa::inspect::is_bundle_id;
use crate::signing::fixes::Fix;
use crate::signing::options::SigningOptions;
use crate::signing::verify::Verification;

const SCHEMA: u32 = 2;

/// A signed app, ready to install.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Build {
    /// The `id` in addresses.
    #[schema(example = "20261223-101504-9f3c")]
    pub build_id: String,
    #[schema(example = "com.example.app")]
    pub bundle_id: String,
    #[schema(example = "My App")]
    pub name: String,
    #[schema(example = "1.2.3")]
    pub version: String,
    #[schema(example = "45")]
    pub build: String,
    #[schema(example = 1798020904.7)]
    pub created: f64,
    /// The secret in the public addresses.
    #[schema(example = "K7wqN2…")]
    pub token: String,
    /// Bytes.
    #[schema(example = 84213760)]
    pub size: u64,
    pub job_id: String,
    /// Name of the uploaded file.
    #[schema(example = "app.ipa")]
    pub source: String,
    pub original_bundle_id: String,
    #[schema(example = "15.0")]
    pub minimum_os: String,
    /// The settings that differ from the defaults, for people.
    pub options: Vec<String>,
    pub warnings: Vec<String>,
    pub changes: Vec<String>,
    #[schema(value_type = Vec<ProvisionedPart>)]
    pub provisioning: Vec<Value>,
    #[schema(value_type = Verification)]
    pub verify: Map<String, Value>,
    /// Until when the app opens, in UTC.
    #[schema(example = "2027-12-05T12:58:22")]
    pub profile_expires: String,
    #[schema(example = 4.1)]
    pub signing_seconds: f64,
    pub has_icon: bool,
    /// Whether it can be signed again.
    pub has_source: bool,
    #[schema(value_type = Vec<Fix>)]
    pub fixes: Vec<Value>,
    #[schema(value_type = SigningOptions)]
    pub signing_options: Map<String, Value>,
    /// Version of the stored format.
    #[schema(example = 2)]
    pub schema: u32,
}

impl Default for Build {
    fn default() -> Self {
        Build {
            build_id: String::new(),
            bundle_id: String::new(),
            name: "?".into(),
            version: String::new(),
            build: String::new(),
            created: crate::jobs::now(),
            token: URL_SAFE_NO_PAD.encode(crate::random_bytes::<24>()),
            size: 0,
            job_id: String::new(),
            source: String::new(),
            original_bundle_id: String::new(),
            minimum_os: String::new(),
            options: Vec::new(),
            warnings: Vec::new(),
            changes: Vec::new(),
            provisioning: Vec::new(),
            verify: Map::new(),
            profile_expires: String::new(),
            signing_seconds: 0.0,
            has_icon: false,
            has_source: false,
            fixes: Vec::new(),
            signing_options: Map::new(),
            schema: SCHEMA,
        }
    }
}

impl Build {
    fn load(path: &Path) -> Result<Build, String> {
        let data = fs::read(path).map_err(|error| error.to_string())?;
        let mut data: Value = serde_json::from_slice(&data).map_err(|error| error.to_string())?;
        if data["schema"] != SCHEMA {
            // Version 1 stored `verify` as a list of text lines.
            let lines = data["verify"].take();
            data["verify"] = json!({"ok": true, "legacy_lines": if lines.is_array() { lines } else { json!([]) }});
            data["schema"] = SCHEMA.into();
        }
        let mut build: Build = serde_json::from_value(data).map_err(|error| error.to_string())?;
        if build.build_id.is_empty()
            && let Some(name) = path.parent().and_then(Path::file_name)
        {
            build.build_id = name.to_string_lossy().into_owned();
        }
        Ok(build)
    }

    /// When the app stops opening.
    pub fn expires(&self) -> Option<jiff::Timestamp> {
        let moment: jiff::civil::DateTime = self.profile_expires.parse().ok()?;
        moment.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok().map(|moment| moment.timestamp())
    }

    pub fn days_left(&self) -> Option<i64> {
        Some((self.expires()?.as_second() - jiff::Timestamp::now().as_second()).div_euclid(86400))
    }
}

/// The finished apps. The list is kept in memory; the folders are the truth it is loaded from.
pub struct Library {
    root: PathBuf,
    state: Mutex<State>,
}

struct State {
    keep_per_app: i64,
    builds: Vec<Arc<Build>>,
}

impl Library {
    pub fn open(root: PathBuf, keep_per_app: i64) -> io::Result<Library> {
        let mut builds = Vec::new();
        for app in fs::read_dir(&root)?.filter_map(Result::ok).filter(|entry| entry.path().is_dir()) {
            for build in fs::read_dir(app.path())?.filter_map(Result::ok) {
                let path = build.path().join("meta.json");
                if !path.is_file() {
                    continue;
                }
                match Build::load(&path) {
                    // Paths are built from these two, so they must name the folder they came from.
                    Ok(loaded) if build.path() == root.join(&loaded.bundle_id).join(&loaded.build_id) => {
                        builds.push(Arc::new(loaded));
                    }
                    Ok(_) => log::warn!("Skipping build {} that names another folder", path.display()),
                    Err(error) => log::warn!("Skipping unreadable build {}: {error}", path.display()),
                }
            }
        }
        Ok(Library { root, state: Mutex::new(State { keep_per_app, builds }) })
    }

    pub fn set_keep_per_app(&self, keep: i64) {
        self.state.lock().unwrap().keep_per_app = keep;
    }

    fn folder(&self, build: &Build) -> PathBuf {
        self.root.join(&build.bundle_id).join(&build.build_id)
    }

    pub fn ipa_path(&self, build: &Build) -> PathBuf {
        self.folder(build).join("app.ipa")
    }

    pub fn icon_path(&self, build: &Build) -> PathBuf {
        self.folder(build).join("icon.png")
    }

    pub fn source_path(&self, build: &Build) -> PathBuf {
        self.folder(build).join("source.ipa")
    }

    /// Move a newly signed app into the library, then delete builds beyond the keep limit.
    pub fn add(
        &self, mut build: Build, ipa: &Path, icon: Option<&Path>, source: Option<&Path>,
    ) -> io::Result<Arc<Build>> {
        let plain =
            |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        if !is_bundle_id(&build.bundle_id) || !plain(&build.build_id) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid bundle ID"));
        }
        let folder = self.folder(&build);
        {
            // Deleting the last build of an app also deletes the folder around it.
            let _state = self.state.lock().unwrap();
            fs::create_dir_all(self.root.join(&build.bundle_id))?;
            fs::create_dir(&folder)?;
        }
        move_file(ipa, &folder.join("app.ipa"))?;
        build.size = fs::metadata(folder.join("app.ipa"))?.len();
        if let Some(icon) = icon.filter(|icon| icon.is_file()) {
            fs::copy(icon, folder.join("icon.png"))?;
            build.has_icon = true;
        }
        if let Some(source) = source.filter(|source| source.is_file()) {
            move_file(source, &folder.join("source.ipa"))?;
            build.has_source = true;
        }
        self.write(&build)?;
        let build = Arc::new(build);
        let mut state = self.state.lock().unwrap();
        if build.has_source {
            // Only the newest build of an app keeps its original IPA, to save space.
            for older in state.builds.iter_mut().filter(|older| older.bundle_id == build.bundle_id && older.has_source)
            {
                let _ = fs::remove_file(self.source_path(older));
                let changed = Build { has_source: false, ..older.as_ref().clone() };
                self.write(&changed)?;
                *older = Arc::new(changed);
            }
        }
        state.builds.push(build.clone());
        if state.keep_per_app != KEEP_ALL_BUILDS {
            let mut same: Vec<Arc<Build>> =
                state.builds.iter().filter(|other| other.bundle_id == build.bundle_id).cloned().collect();
            same.sort_by(|a, b| b.created.total_cmp(&a.created));
            for old in same.iter().skip(state.keep_per_app.max(1) as usize) {
                self.remove(&mut state, old);
            }
        }
        Ok(build)
    }

    fn write(&self, build: &Build) -> io::Result<()> {
        let path = self.folder(build).join("meta.json");
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(build).expect("builds are plain data"))?;
        fs::rename(&temporary, &path)
    }

    /// Every app as its builds, newest first; apps by name.
    pub fn apps(&self) -> Vec<Vec<Arc<Build>>> {
        let mut builds = self.state.lock().unwrap().builds.clone();
        builds.sort_by(|a, b| a.bundle_id.cmp(&b.bundle_id).then(b.created.total_cmp(&a.created)));
        let mut apps: Vec<Vec<Arc<Build>>> =
            builds.chunk_by(|a, b| a.bundle_id == b.bundle_id).map(<[_]>::to_vec).collect();
        apps.sort_by_cached_key(|builds| builds[0].name.to_lowercase());
        apps
    }

    /// The builds of one app, newest first.
    pub fn builds_of(&self, bundle_id: &str) -> Vec<Arc<Build>> {
        let mut builds: Vec<Arc<Build>> =
            self.state.lock().unwrap().builds.iter().filter(|build| build.bundle_id == bundle_id).cloned().collect();
        builds.sort_by_key(|build| Reverse((build.created * 1000.0) as i64));
        builds
    }

    pub fn get(&self, build_id: &str) -> Option<Arc<Build>> {
        self.state.lock().unwrap().builds.iter().find(|build| build.build_id == build_id).cloned()
    }

    /// The build an install token belongs to. Every token is compared in full, so timing says nothing.
    pub fn by_token(&self, token: &str) -> Option<Arc<Build>> {
        let state = self.state.lock().unwrap();
        let mut found = None;
        for build in &state.builds {
            if crate::same_secret(build.token.as_bytes(), token.as_bytes()) {
                found = Some(build.clone());
            }
        }
        found
    }

    pub fn delete(&self, build_id: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let build = state.builds.iter().find(|build| build.build_id == build_id).cloned();
        build.map(|build| self.remove(&mut state, &build)).is_some()
    }

    fn remove(&self, state: &mut State, build: &Arc<Build>) {
        state.builds.retain(|other| !Arc::ptr_eq(other, build));
        let folder = self.folder(build);
        if let Err(error) = fs::remove_dir_all(&folder) {
            log::warn!("Could not delete {}: {error}", folder.display());
        }
        let _ = fs::remove_dir(self.root.join(&build.bundle_id)); // only works once it is empty
        log::info!("Deleted build {}", build.build_id);
    }

    pub fn disk_usage(&self) -> u64 {
        self.state.lock().unwrap().builds.iter().map(|build| build.size).sum()
    }
}

/// Rename where possible; copy when the target is on another disk.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to).or_else(|_| fs::copy(from, to).and_then(|_| fs::remove_file(from)))
}
