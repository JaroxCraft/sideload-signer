//! The choices a user can make before signing.
//!
//! Every option is optional. The defaults make any IPA sign and install: keep the original bundle
//! identifiers (needed for push), keep extensions, and drop only what can never work with a personal
//! Ad Hoc profile (watch apps, App Clips).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use utoipa::ToSchema;

use crate::ipa::inspect::is_bundle_id;

const LONGEST_DISPLAY_NAME: usize = 64;
pub const HIGHEST_ZIP_LEVEL: u32 = 9;

/// How the app is named towards iOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BundleIdMode {
    /// Keep the vendor's bundle IDs, so the vendor's push notifications arrive.
    #[default]
    Original,
    /// Use the App ID (`<bundle id>.<TEAMID>`), so features that look the app up by it work (lock
    /// screen player, Handoff), but the vendor's push notifications no longer reach it.
    AppId,
}

/// How to sign an app. Every field is optional, and the defaults are right for almost every app.
// Saved with each build, so it can be signed the same way again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(default)]
#[schema(default)]
pub struct SigningOptions {
    /// Name under the icon.
    #[schema(max_length = 64)]
    pub display_name: String,
    /// `original` keeps the vendor's push notifications. `app_id` makes lock screen controls and Handoff
    /// work instead.
    pub bundle_id_mode: BundleIdMode,
    /// Installs a second copy under this ID, extensions included. Push stops.
    pub bundle_id: String,
    /// Such as `1.2.3`.
    pub version: String,
    /// Such as `15.0`.
    pub minimum_os: String,
    /// Name of an attached PNG.
    pub icon: String,
    /// `relpath` of the extensions to leave out.
    pub remove_extensions: Vec<String>,
    /// Leave out every extension.
    pub remove_all_extensions: bool,
    /// Leave out Apple Watch apps, which cannot install with an Ad Hoc profile.
    pub remove_watch_apps: bool,
    /// Leave out App Clips, which cannot install with an Ad Hoc profile.
    pub remove_app_clips: bool,
    /// Names of attached .dylib and .deb files.
    pub inject: Vec<String>,
    /// Add the tweaks to the extensions too.
    pub inject_into_extensions: bool,
    /// Entries of `injected_dylibs` to remove.
    pub remove_dylibs: Vec<String>,
    /// Show the app's files in the Files app.
    pub enable_file_sharing: bool,
    /// Ignore which iPhones and iPads the app asks for.
    pub remove_device_restrictions: bool,
    /// Compression from 0 (none, fastest) to 9 (smallest). Follows the settings when left out.
    #[schema(maximum = 9)]
    pub zip_level: Option<u32>,
}

impl Default for SigningOptions {
    fn default() -> Self {
        SigningOptions {
            display_name: String::new(),
            bundle_id_mode: BundleIdMode::Original,
            bundle_id: String::new(),
            version: String::new(),
            minimum_os: String::new(),
            icon: String::new(),
            remove_extensions: Vec::new(),
            remove_all_extensions: false,
            remove_watch_apps: true,
            remove_app_clips: true,
            inject: Vec::new(),
            inject_into_extensions: false,
            remove_dylibs: Vec::new(),
            enable_file_sharing: false,
            remove_device_restrictions: false,
            zip_level: None,
        }
    }
}

/// One to four numbers separated by dots.
fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() <= 4 && parts.iter().all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

pub fn has_ending(name: &str, endings: &[&str]) -> bool {
    let name = name.to_ascii_lowercase();
    endings.iter().any(|ending| name.ends_with(ending))
}

impl SigningOptions {
    /// Options from saved or submitted data; the error names the field at fault.
    pub fn from_json(data: &Map<String, Value>) -> Result<SigningOptions, String> {
        let mut options = SigningOptions::default();
        for (name, value) in data {
            if value.is_null() {
                continue;
            }
            let text = || {
                let text = value.as_str().ok_or_else(|| format!("{name} must be text"))?;
                Ok::<_, String>(text.trim().to_owned())
            };
            let flag = || value.as_bool().ok_or_else(|| format!("{name} must be true or false"));
            let list = || {
                let error = || format!("{name} must be a list of strings");
                let items = value.as_array().ok_or_else(error)?.iter();
                let items: Option<Vec<String>> = items.map(|item| Some(item.as_str()?.trim().to_owned())).collect();
                let mut items = items.ok_or_else(error)?;
                items.retain(|item| !item.is_empty());
                Ok::<_, String>(items)
            };
            match name.as_str() {
                "display_name" => options.display_name = text()?,
                "bundle_id_mode" => {
                    options.bundle_id_mode = serde_json::from_value(value.clone())
                        .map_err(|_| "bundle_id_mode must be one of: original, app_id")?;
                }
                "bundle_id" => options.bundle_id = text()?,
                "version" => options.version = text()?,
                "minimum_os" => options.minimum_os = text()?,
                "icon" => options.icon = text()?,
                "remove_extensions" => options.remove_extensions = list()?,
                "remove_all_extensions" => options.remove_all_extensions = flag()?,
                "remove_watch_apps" => options.remove_watch_apps = flag()?,
                "remove_app_clips" => options.remove_app_clips = flag()?,
                "inject" => options.inject = list()?,
                "inject_into_extensions" => options.inject_into_extensions = flag()?,
                "remove_dylibs" => options.remove_dylibs = list()?,
                "enable_file_sharing" => options.enable_file_sharing = flag()?,
                "remove_device_restrictions" => options.remove_device_restrictions = flag()?,
                "zip_level" => {
                    let level = value.as_u64().filter(|level| *level <= HIGHEST_ZIP_LEVEL as u64);
                    let level = level.ok_or_else(|| format!("zip_level must be between 0 and {HIGHEST_ZIP_LEVEL}"))?;
                    options.zip_level = Some(level as u32);
                }
                _ => return Err(format!("Unknown option: {name}")),
            }
        }
        options.validate()?;
        Ok(options)
    }

    fn validate(&self) -> Result<(), String> {
        if !self.bundle_id.is_empty() {
            if self.bundle_id_mode != BundleIdMode::Original {
                return Err("Choose either a custom bundle ID or the App ID mode, not both".into());
            }
            if !is_bundle_id(&self.bundle_id) || self.bundle_id.contains('_') || self.bundle_id.ends_with(['.', '-']) {
                return Err("bundle_id may only contain letters, digits, dots and hyphens".into());
            }
        }
        if !self.version.is_empty() && !is_version(&self.version) {
            return Err("version must look like 1.2.3".into());
        }
        if !self.minimum_os.is_empty() && !is_version(&self.minimum_os) {
            return Err("minimum_os must look like 15.0".into());
        }
        if self.display_name.chars().count() > LONGEST_DISPLAY_NAME {
            return Err(format!("display_name is too long (max. {LONGEST_DISPLAY_NAME} characters)"));
        }
        if self.display_name.chars().any(char::is_control) {
            return Err("display_name must be a single line".into());
        }
        if let Some(name) = self.inject.iter().find(|name| !has_ending(name, &[".dylib", ".deb"])) {
            return Err(format!("Unsupported tweak file {name:?} (use .dylib or .deb)"));
        }
        if !self.icon.is_empty() && !has_ending(&self.icon, &[".png"]) {
            return Err("The icon must be a PNG file".into());
        }
        // Attachments are single files in the job's own folder.
        let attachments = self.inject.iter().chain(std::iter::once(&self.icon));
        if let Some(name) = attachments.into_iter().find(|name| name.contains(['/', '\\']) || name.starts_with('.')) {
            return Err(format!("Invalid file name {name:?}"));
        }
        Ok(())
    }

    /// For signing the same IPA again: attachments belong to one job and are not carried over.
    pub fn without_attachments(mut self) -> SigningOptions {
        self.inject.clear();
        self.icon.clear();
        self
    }

    /// The choices that differ from the defaults, for people.
    pub fn summary(&self) -> Vec<String> {
        const LABELS: [(&str, &str); 16] = [
            ("display_name", "Display name"),
            ("bundle_id_mode", "Bundle ID mode"),
            ("bundle_id", "Bundle ID"),
            ("version", "Version"),
            ("minimum_os", "Minimum iOS"),
            ("icon", "Custom icon"),
            ("remove_extensions", "Removed extensions"),
            ("remove_all_extensions", "Removed all extensions"),
            ("remove_watch_apps", "Remove watch apps"),
            ("remove_app_clips", "Remove App Clips"),
            ("inject", "Injected tweaks"),
            ("inject_into_extensions", "Inject into extensions"),
            ("remove_dylibs", "Removed libraries"),
            ("enable_file_sharing", "File sharing"),
            ("remove_device_restrictions", "Removed device restrictions"),
            ("zip_level", "Compression level"),
        ];
        let (ours, defaults) = (self.to_json(), SigningOptions::default().to_json());
        let describe = |value: &Value| match value {
            Value::Bool(on) => (if *on { "on" } else { "off" }).to_owned(),
            Value::String(text) => text.clone(),
            Value::Array(items) => items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            other => other.to_string(),
        };
        LABELS
            .iter()
            .filter(|(key, _)| ours[*key] != defaults[*key])
            .map(|(key, label)| format!("{label}: {}", describe(&ours[*key])))
            .collect()
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("options are plain data")
    }
}
