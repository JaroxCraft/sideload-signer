//! Settings of a running instance: saved from the settings page or set by environment variables.
//!
//! An environment variable always wins over the saved value and locks that setting in the page.
//! Secrets can be given directly (`NAME`) or as a path to a file (`NAME_FILE`).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::signing::options::HIGHEST_ZIP_LEVEL;

pub const MINIMUM_PASSWORD_LENGTH: usize = 8;
pub const KEEP_ALL_BUILDS: i64 = -1;
const SETTINGS_FILE: &str = "settings.json";

/// Every environment variable that is read. A set one overrides the saved setting.
const ENV_KEYS: [&str; 18] = [
    "PUBLIC_URL",
    "DATA_DIR",
    "CERT_P12",
    "CERT_P12_PASSWORD",
    "CERT_P12_PASSWORD_FILE",
    "ASC_KEY_ID",
    "ASC_ISSUER_ID",
    "ASC_KEY_FILE",
    "APP_PASSWORD",
    "APP_PASSWORD_FILE",
    "KEEP_BUILDS",
    "MAX_UPLOAD_MB",
    "ZIP_LEVEL",
    "LOG_LEVEL",
    "LOG_FORMAT",
    "COOKIE_SECURE",
    "SESSION_DAYS",
    "TRUSTED_PROXIES",
];

pub type Values = BTreeMap<String, String>;

/// A range of addresses such as `10.0.0.0/8` or a single one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    address: u128,
    prefix: u32,
}

fn as_v6(address: std::net::IpAddr) -> u128 {
    match address {
        std::net::IpAddr::V4(address) => address.to_ipv6_mapped().into(),
        std::net::IpAddr::V6(address) => address.into(),
    }
}

impl Network {
    fn parse(text: &str) -> Option<Network> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix.parse::<u32>().ok()?)),
            None => (text, None),
        };
        let address: std::net::IpAddr = address.parse().ok()?;
        let width = if address.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(width);
        (prefix <= width).then(|| Network { address: as_v6(address), prefix: prefix + 128 - width })
    }

    pub fn contains(&self, address: std::net::IpAddr) -> bool {
        self.prefix == 0 || (as_v6(address) ^ self.address) >> (128 - self.prefix) == 0
    }
}

#[derive(Clone)]
pub struct Settings {
    pub public_url: String,
    pub data_dir: PathBuf,
    pub cert_p12: Option<PathBuf>,
    pub cert_password: String,
    pub asc_key_id: String,
    pub asc_issuer_id: String,
    pub asc_key_file: Option<PathBuf>,
    /// The login password from the environment; empty when it is set in the page.
    pub app_password: String,
    /// The scrambled login password, when it was set in the page.
    pub password_hash: String,
    /// SHA-256 of the API token; empty without one.
    pub api_token: String,
    /// Signed builds kept per app; -1 keeps all.
    pub keep_builds: i64,
    pub max_upload_mb: u64,
    pub zip_level: u32,
    pub log_level: log::LevelFilter,
    pub log_json: bool,
    pub cookie_secure: bool,
    pub session_days: u32,
    /// Reverse proxies whose X-Forwarded headers are believed.
    pub trusted_proxies: Vec<Network>,
    overrides: Values,
    saved: Values,
}

fn read_secret(values: &Values, name: &str) -> Result<Option<String>, String> {
    let file_name = format!("{name}_FILE");
    if let Some(path) = values.get(&file_name) {
        let text =
            std::fs::read_to_string(path).map_err(|error| format!("Cannot read {file_name} ({path}): {error}"))?;
        return Ok(Some(text.trim().to_owned()));
    }
    Ok(values.get(name).map(|value| value.trim().to_owned()))
}

fn read_number(values: &Values, name: &str, default: i64, minimum: i64) -> Result<i64, String> {
    let Some(text) = values.get(name).filter(|text| !text.is_empty()) else { return Ok(default) };
    let number: i64 = text.parse().map_err(|_| format!("{name} must be a whole number, got {text:?}"))?;
    if number < minimum { Err(format!("{name} must be at least {minimum}")) } else { Ok(number) }
}

fn read_flag(values: &Values, name: &str, default: bool) -> Result<bool, String> {
    match values.get(name).map(|text| text.to_lowercase()).as_deref() {
        None | Some("") => Ok(default),
        Some("1" | "true" | "yes" | "on") => Ok(true),
        Some("0" | "false" | "no" | "off") => Ok(false),
        Some(other) => Err(format!("{name} must be true or false, got {other:?}")),
    }
}

/// A plain web address: scheme, host, optional port and path, nothing else.
fn check_public_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or("PUBLIC_URL must start with https:// (iOS only installs over trusted HTTPS)")?;
    let authority = rest.split('/').next().unwrap_or_default();
    let harmless = |character: char| {
        character.is_ascii_graphic() && !matches!(character, '\\' | '?' | '#' | '@' | '"' | '<' | '>')
    };
    let parsed: Option<ureq::http::Uri> = url.parse().ok();
    let valid_port = match authority.rsplit_once(':') {
        Some((_, port)) if !authority.ends_with(']') => port.parse::<u16>().is_ok(),
        _ => true,
    };
    let has_host = parsed.and_then(|uri| uri.host().map(|host| !host.is_empty())).unwrap_or(false);
    if !has_host || !valid_port || !rest.chars().all(harmless) {
        return Err("Enter a public URL without credentials, query or fragment".into());
    }
    Ok(())
}

impl Settings {
    /// Saved settings combined with the environment, which wins.
    pub fn load(
        env: impl IntoIterator<Item = (String, String)>, default_url: Option<&str>,
    ) -> Result<Settings, String> {
        let overrides: Values =
            env.into_iter().filter(|(key, value)| ENV_KEYS.contains(&key.as_str()) && !value.is_empty()).collect();
        let data_dir = overrides.get("DATA_DIR").map_or("/data", String::as_str);
        let path = Path::new(data_dir).join("private").join(SETTINGS_FILE);
        let mut saved: Values = match std::fs::read(&path) {
            Ok(data) => {
                serde_json::from_slice(&data).map_err(|error| format!("Cannot read {}: {error}", path.display()))?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Values::new(),
            Err(error) => return Err(format!("Cannot read {}: {error}", path.display())),
        };
        if let Some(url) = default_url
            && !overrides.contains_key("PUBLIC_URL")
        {
            saved.entry("PUBLIC_URL".into()).or_insert_with(|| url.to_owned());
        }
        Settings::resolve(overrides, saved)
    }

    fn resolve(overrides: Values, saved: Values) -> Result<Settings, String> {
        let mut values = saved.clone();
        values.extend(overrides.clone());
        let text = |name: &str| values.get(name).cloned().unwrap_or_default();
        let path = |name: &str| values.get(name).filter(|path| !path.is_empty()).map(PathBuf::from);
        let public_url = values.get("PUBLIC_URL").map_or("http://localhost:8000", String::as_str);
        let public_url = public_url.trim_end_matches('/').to_owned();
        check_public_url(&public_url)?;
        let keep_builds = read_number(&values, "KEEP_BUILDS", KEEP_ALL_BUILDS, KEEP_ALL_BUILDS)?;
        if keep_builds == 0 {
            return Err("KEEP_BUILDS must be -1 (keep all) or at least 1".into());
        }
        let log_json = match values.get("LOG_FORMAT").map(|format| format.to_lowercase()).as_deref() {
            None | Some("" | "text") => false,
            Some("json") => true,
            _ => return Err("LOG_FORMAT must be 'text' or 'json'".into()),
        };
        let log_level = match values.get("LOG_LEVEL").map(|level| level.to_uppercase()).as_deref() {
            None | Some("INFO") => log::LevelFilter::Info,
            Some("DEBUG") => log::LevelFilter::Debug,
            Some("WARNING" | "WARN") => log::LevelFilter::Warn,
            Some("ERROR" | "CRITICAL") => log::LevelFilter::Error,
            Some(other) => return Err(format!("LOG_LEVEL must be DEBUG, INFO, WARNING or ERROR, got {other:?}")),
        };
        let trusted_proxies = text("TRUSTED_PROXIES")
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| {
                Network::parse(part)
                    .ok_or_else(|| format!("TRUSTED_PROXIES: {part:?} is not an address or range like 10.0.0.0/8"))
            })
            .collect::<Result<_, _>>()?;
        let settings = Settings {
            cookie_secure: read_flag(&values, "COOKIE_SECURE", public_url.starts_with("https://"))?,
            public_url,
            data_dir: PathBuf::from(values.get("DATA_DIR").map_or("/data", String::as_str)),
            cert_p12: path("CERT_P12"),
            cert_password: match read_secret(&overrides, "CERT_P12_PASSWORD")? {
                Some(password) => password,
                None => saved.get("CERT_P12_PASSWORD").cloned().unwrap_or_default(),
            },
            asc_key_id: text("ASC_KEY_ID"),
            asc_issuer_id: text("ASC_ISSUER_ID"),
            asc_key_file: path("ASC_KEY_FILE"),
            app_password: read_secret(&values, "APP_PASSWORD")?.unwrap_or_default(),
            password_hash: text("password_hash"),
            api_token: text("api_token"),
            keep_builds,
            max_upload_mb: read_number(&values, "MAX_UPLOAD_MB", 4000, 1)? as u64,
            zip_level: read_number(&values, "ZIP_LEVEL", 6, 0)?.min(HIGHEST_ZIP_LEVEL as i64) as u32,
            log_level,
            log_json,
            session_days: read_number(&values, "SESSION_DAYS", 30, 1)?.min(3650) as u32,
            trusted_proxies,
            overrides,
            saved,
        };
        settings.check_environment()?;
        Ok(settings)
    }

    /// Fail early when something from the environment cannot work.
    fn check_environment(&self) -> Result<(), String> {
        for (name, path) in [("CERT_P12", &self.cert_p12), ("ASC_KEY_FILE", &self.asc_key_file)] {
            if let Some(path) = path.as_ref().filter(|path| self.is_locked(name) && !path.is_file()) {
                return Err(format!("{name} does not point to a readable file: {}", path.display()));
            }
        }
        if self.is_locked("APP_PASSWORD") && self.app_password.chars().count() < MINIMUM_PASSWORD_LENGTH {
            return Err(format!("APP_PASSWORD must be at least {MINIMUM_PASSWORD_LENGTH} characters"));
        }
        Ok(())
    }

    /// Whether an environment variable controls this setting, so the page may not change it.
    pub fn is_locked(&self, name: &str) -> bool {
        let name = if name == "password_hash" { "APP_PASSWORD" } else { name };
        self.overrides.contains_key(name) || self.overrides.contains_key(&format!("{name}_FILE"))
    }

    /// Neither a certificate nor an environment variable is in the way of a new certificate.
    pub fn can_create_certificate(&self) -> bool {
        self.cert_p12.is_none() && !self.is_locked("CERT_P12") && !self.is_locked("CERT_P12_PASSWORD")
    }

    /// The settings with `changes` applied. New files are written, but nothing is in effect until
    /// [`PendingSettings::commit`]; dropping the result deletes the new files again.
    /// An empty upload means "remove this file".
    pub fn change(&self, changes: Values, uploads: BTreeMap<String, Vec<u8>>) -> Result<PendingSettings, String> {
        if changes.keys().chain(uploads.keys()).any(|name| self.is_locked(name)) {
            return Err("An environment variable controls this setting.".into());
        }
        let folder = self.private_dir();
        let mut pending = PendingSettings { settings: self.clone(), new_files: Vec::new(), old_files: Vec::new() };
        let mut saved = self.saved.clone();
        saved.extend(changes);
        for (name, content) in uploads {
            let old = saved.remove(&name).map(PathBuf::from);
            // Only ever delete files we stored ourselves.
            pending.old_files.extend(old.filter(|path| path.parent() == Some(&folder)));
            if content.is_empty() {
                if name == "CERT_P12" {
                    saved.remove("CERT_P12_PASSWORD");
                }
                continue;
            }
            let ending = if name == "CERT_P12" { "p12" } else { "p8" };
            let path = folder.join(format!("{}.{ending}", crate::random_hex::<8>()));
            pending.new_files.push(path.clone());
            write_private(&path, &content).map_err(|error| format!("Cannot save settings: {error}"))?;
            saved.insert(name, path.to_string_lossy().into_owned());
        }
        pending.settings = Settings::resolve(self.overrides.clone(), saved)?;
        Ok(pending)
    }

    /// Nothing worth protecting is stored yet: no credentials, no token, and no app at any stage.
    pub fn is_fresh(&self) -> bool {
        let is_empty = |folder: PathBuf| std::fs::read_dir(folder).is_ok_and(|mut files| files.next().is_none());
        let no_apps = [self.builds_dir(), self.jobs_dir(), self.uploads_dir()].into_iter().all(is_empty);
        self.cert_p12.is_none() && self.asc_key_file.is_none() && self.api_token.is_empty() && no_apps
    }

    pub fn max_upload_bytes(&self) -> u64 {
        self.max_upload_mb * 1_000_000
    }

    /// Saved settings and uploaded keys, readable only by us.
    pub fn private_dir(&self) -> PathBuf {
        self.data_dir.join("private")
    }

    pub fn uploads_dir(&self) -> PathBuf {
        self.data_dir.join("uploads")
    }

    pub fn jobs_dir(&self) -> PathBuf {
        self.data_dir.join("jobs")
    }

    pub fn builds_dir(&self) -> PathBuf {
        self.data_dir.join("apps")
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.data_dir.join("profiles")
    }

    pub fn work_dir(&self) -> PathBuf {
        self.data_dir.join("work")
    }

    pub fn create_folders(&self) -> std::io::Result<()> {
        for folder in [self.uploads_dir(), self.jobs_dir(), self.builds_dir(), self.profiles_dir(), self.work_dir()] {
            std::fs::create_dir_all(folder)?;
        }
        let private = self.private_dir();
        if !private.is_dir() {
            std::fs::create_dir(&private)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(())
    }
}

pub struct PendingSettings {
    pub settings: Settings,
    new_files: Vec<PathBuf>,
    old_files: Vec<PathBuf>,
}

impl PendingSettings {
    /// Save the settings and delete the files they replace.
    pub fn commit(mut self) -> Result<Settings, String> {
        let path = self.settings.private_dir().join(SETTINGS_FILE);
        let data = serde_json::to_vec(&self.settings.saved).expect("settings are plain text");
        write_private(&path, &data).map_err(|error| format!("Cannot save settings: {error}"))?;
        self.new_files.clear();
        for old in &self.old_files {
            if let Err(error) = std::fs::remove_file(old) {
                log::warn!("Could not remove a replaced file from private storage: {error}");
            }
        }
        Ok(self.settings.clone())
    }
}

impl Drop for PendingSettings {
    fn drop(&mut self) {
        for path in &self.new_files {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Write a file only we can read, and swap it in when it is complete.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(data)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)
}
