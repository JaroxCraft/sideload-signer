//! Makes sure every bundle of an app has an explicit App ID and a usable Ad Hoc profile.
//!
//! App IDs follow Sideloadly's scheme, so ones it created earlier are reused:
//!
//! * app: `<bundle id>.<TEAMID>`
//! * extension: `<app bundle id>.<TEAMID>.<extension suffix>`
//!
//! The original bundle identifiers stay in Info.plist, because the vendor's push server addresses
//! those; only the signature carries the App ID.

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use base64::Engine;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;

use super::api::{ApiError, AppStoreConnect};
use super::identity::SigningIdentity;
use crate::ipa::model::Bundle;
use crate::ipa::profile::ProfileInfo;

pub const PROFILE_TYPE: &str = "IOS_APP_ADHOC";
/// Profiles whose name starts with this were made by us.
pub const MANAGED_PROFILE_PREFIX: &str = "sideload-signer";
/// From here on apps are said to end soon, and signing one again gets it a new profile.
pub const ENDS_SOON_DAYS: i64 = 30;
const LONGEST_APP_ID_NAME: usize = 50;
pub const LONGEST_PROFILE_NAME: usize = 100;

#[derive(Debug, Clone)]
pub struct ProvisioningError {
    pub message: String,
    /// The app as a whole cannot be signed, not just one part of it.
    pub fatal: bool,
}

impl fmt::Display for ProvisioningError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl ProvisioningError {
    fn fatal(message: impl Into<String>) -> Self {
        ProvisioningError { message: message.into(), fatal: true }
    }
}

/// A bundle with its App ID and a provisioning profile, ready to be signed.
#[derive(Clone)]
pub struct ProvisionedBundle {
    pub relpath: String,
    pub bundle_id: String,
    pub app_id: String,
    /// Apple's own reference number for the App ID.
    pub record_id: String,
    pub profile: ProfileInfo,
    pub created_app_id: bool,
    pub created_profile: bool,
    pub enabled_capabilities: Vec<String>,
}

/// A part of the app with what Apple has for it.
#[derive(Serialize, ToSchema)]
pub struct ProvisionedPart {
    /// Empty for the app itself.
    pub relpath: String,
    pub bundle_id: String,
    pub app_id: String,
    /// Name of the Ad Hoc profile.
    pub profile: String,
    /// In UTC.
    pub profile_expires: String,
    pub app_groups: Vec<String>,
    /// Made for this job, not found.
    pub created_app_id: bool,
    pub created_profile: bool,
    pub enabled_capabilities: Vec<String>,
}

impl ProvisionedBundle {
    pub fn to_json(&self) -> Value {
        let part = ProvisionedPart {
            relpath: self.relpath.clone(),
            bundle_id: self.bundle_id.clone(),
            app_id: self.app_id.clone(),
            profile: self.profile.name.clone(),
            profile_expires: self.profile.expires_text(),
            app_groups: self.profile.app_groups(),
            created_app_id: self.created_app_id,
            created_profile: self.created_profile,
            enabled_capabilities: self.enabled_capabilities.clone(),
        };
        serde_json::to_value(part).expect("parts are plain data")
    }
}

/// The App ID Apple should know a bundle by. Examples use the team TEAM and the main app com.x.app.
pub fn app_id_identifier(team: &str, main_id: &str, bundle_id: &str) -> String {
    let suffix = bundle_id.strip_prefix(main_id).and_then(|rest| rest.strip_prefix('.'));
    if main_id.ends_with(&format!(".{team}")) {
        // The bundle IDs already are App IDs: com.x.app.TEAM and com.x.app.TEAM.share stay as they are.
        if bundle_id == main_id || suffix.is_some() {
            return bundle_id.to_owned();
        }
    } else if let Some(suffix) = suffix {
        return format!("{main_id}.{team}.{suffix}"); // com.x.app.share -> com.x.app.TEAM.share
    }
    format!("{bundle_id}.{team}") // com.x.app -> com.x.app.TEAM, com.other -> com.other.TEAM
}

fn normalized_serial(serial: &str) -> String {
    serial.trim_start_matches('0').to_uppercase()
}

fn attribute<'a>(item: &'a Value, name: &str) -> &'a str {
    item["attributes"][name].as_str().unwrap_or_default()
}

fn id_of(item: &Value) -> &str {
    item["id"].as_str().unwrap_or_default()
}

/// Whether a new profile would last longer than one that ends at `end`. None outlives the certificate.
pub fn can_be_extended(end: Timestamp, certificate_end: Timestamp) -> bool {
    certificate_end.duration_since(end) > SignedDuration::from_hours(24)
}

pub struct Provisioner {
    client: AppStoreConnect,
    identity: Arc<SigningIdentity>,
    cache_dir: PathBuf,
    certificate_id: OnceLock<String>,
}

pub type Say<'a> = &'a (dyn Fn(String) + Sync);

impl Provisioner {
    pub fn new(client: AppStoreConnect, identity: Arc<SigningIdentity>, cache_dir: PathBuf) -> Self {
        Provisioner { client, identity, cache_dir, certificate_id: OnceLock::new() }
    }

    pub fn identity(&self) -> &Arc<SigningIdentity> {
        &self.identity
    }

    pub fn team_id(&self) -> &str {
        &self.identity.team_id
    }

    /// Apple's id for our signing certificate, looked up once.
    pub fn certificate_id(&self) -> Result<&str, ProvisioningError> {
        if let Some(id) = self.certificate_id.get() {
            return Ok(id);
        }
        let ours = normalized_serial(&self.identity.serial_hex);
        let certificates = self.client.certificates().map_err(|error| ProvisioningError::fatal(error.detail))?;
        let found = certificates
            .iter()
            .find(|certificate| normalized_serial(attribute(certificate, "serialNumber")) == ours)
            .ok_or_else(|| {
                ProvisioningError::fatal(
                    "The signing certificate is not in the developer account anymore (revoked or deleted). \
                     Create a new Apple Distribution certificate and replace the .p12.",
                )
            })?;
        Ok(self.certificate_id.get_or_init(|| id_of(found).to_owned()))
    }

    /// Enabled devices as (id, name).
    pub fn devices(&self) -> Result<Vec<(String, String)>, ProvisioningError> {
        let devices = self.client.devices().map_err(|error| ProvisioningError::fatal(error.detail))?;
        if devices.is_empty() {
            return Err(ProvisioningError::fatal("No device is registered in the developer account."));
        }
        let name = |device: &Value| match attribute(device, "name") {
            "" => id_of(device).to_owned(),
            name => name.to_owned(),
        };
        Ok(devices.iter().map(|device| (id_of(device).to_owned(), name(device))).collect())
    }

    /// Ensure App ID, capabilities and an active Ad Hoc profile. `say` and `warn` report progress for the job log.
    pub fn provision(
        &self, bundle: &Bundle, main_id: &str, app_name: &str, devices: &BTreeSet<String>, say: Say, warn: Say,
    ) -> Result<ProvisionedBundle, ProvisioningError> {
        let identifier = app_id_identifier(self.team_id(), main_id, &bundle.bundle_id);
        let certificate = self.certificate_id()?;
        let failed = |reason: &dyn fmt::Display| ProvisioningError {
            message: format!("{identifier}: {reason}"),
            fatal: bundle.is_main(),
        };
        let refused = |error: ApiError| failed(&error.detail);

        let (record_id, created_app_id) =
            self.find_or_create_app_id(bundle, &identifier, app_name, say).map_err(refused)?;
        let enabled_capabilities =
            self.enable_missing_capabilities(bundle, &record_id, &identifier, created_app_id, say).map_err(refused)?;
        let (profile, created_profile) =
            self.find_or_create_profile(&record_id, &identifier, certificate, devices, say, warn).map_err(refused)?;
        let content = self.profile_content(&profile).map_err(refused)?;
        let profile = ProfileInfo::parse(content).map_err(|error| failed(&error))?;
        self.keep_copy(&identifier, &profile.data, warn);
        Ok(ProvisionedBundle {
            relpath: bundle.relpath.clone(),
            bundle_id: bundle.bundle_id.clone(),
            app_id: identifier.clone(),
            record_id,
            profile,
            created_app_id,
            created_profile,
            enabled_capabilities,
        })
    }

    fn find_or_create_app_id(
        &self, bundle: &Bundle, identifier: &str, app_name: &str, say: Say,
    ) -> Result<(String, bool), ApiError> {
        if let Some(found) = self.client.find_app_id(identifier)? {
            return Ok((found, false));
        }
        // Apple only accepts letters, digits and spaces in the display name.
        let last_part = bundle.bundle_id.rsplit('.').next().unwrap_or_default();
        let label: String = format!("{app_name} {last_part}")
            .split(|character: char| !character.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(LONGEST_APP_ID_NAME)
            .collect();
        say(format!("Creating App ID {identifier}"));
        let label = if label.is_empty() { "Sideload" } else { label.trim_end() };
        Ok((self.client.create_app_id(identifier, label)?, true))
    }

    /// Returns the capabilities that were switched on.
    fn enable_missing_capabilities(
        &self, bundle: &Bundle, record_id: &str, identifier: &str, created: bool, say: Say,
    ) -> Result<Vec<String>, ApiError> {
        // Push is the reason this tool exists, so the app always gets it. Anything else is only added
        // to App IDs created here: changing an existing one invalidates the profiles others use.
        let mut wanted = Vec::new();
        if created && !bundle.app_groups.is_empty() {
            wanted.push("APP_GROUPS");
        }
        if bundle.is_main() {
            wanted.push("PUSH_NOTIFICATIONS");
        }
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let existing = self.client.capabilities(record_id)?;
        wanted.retain(|capability| !existing.contains(*capability));
        for capability in &wanted {
            say(format!("Enabling {capability} on {identifier}"));
            self.client.enable_capability(record_id, capability)?;
        }
        Ok(wanted.into_iter().map(str::to_owned).collect())
    }

    /// An active profile for our certificate and every device, and whether it was just created. One that
    /// ends soon is replaced, so signing an app again makes it last longer.
    /// Older profiles made by this tool for the same App ID are deleted afterwards.
    fn find_or_create_profile(
        &self, record_id: &str, identifier: &str, certificate: &str, devices: &BTreeSet<String>, say: Say, warn: Say,
    ) -> Result<(Value, bool), ApiError> {
        let profiles = self.client.profiles(record_id)?;
        let mut usable: Option<&Value> = None;
        for profile in &profiles {
            if self.is_usable(profile, certificate, devices)?
                && usable.is_none_or(|best| attribute(profile, "expirationDate") > attribute(best, "expirationDate"))
            {
                usable = Some(profile);
            }
        }
        let create = || self.create_profile(record_id, identifier, certificate, devices, say);
        let (profile, created) = match usable {
            None => (create()?, true),
            Some(profile) if self.needs_renewal(profile) => match create() {
                Ok(renewed) => (renewed, true),
                Err(error) => {
                    warn(format!("The profile for {identifier} ends soon but could not be renewed: {error}"));
                    (profile.clone(), false)
                }
            },
            Some(profile) => {
                log::debug!("Reusing profile {} for {identifier}", attribute(profile, "name"));
                (profile.clone(), false)
            }
        };
        self.delete_stale(&profiles, id_of(&profile), say, warn);
        Ok((profile, created))
    }

    fn create_profile(
        &self, record_id: &str, identifier: &str, certificate: &str, devices: &BTreeSet<String>, say: Say,
    ) -> Result<Value, ApiError> {
        say(format!("Creating Ad Hoc profile for {identifier}"));
        let name: String =
            format!("{MANAGED_PROFILE_PREFIX} {identifier}").chars().take(LONGEST_PROFILE_NAME).collect();
        let create = |name: &str| self.client.create_profile(name, PROFILE_TYPE, record_id, certificate, devices);
        match create(&name) {
            Err(error) if error.detail.to_lowercase().contains("multiple profiles found with the name") => {
                // Keep the existing profiles until Apple accepts the replacement.
                let suffix = format!(" {}", crate::random_hex::<6>());
                let unique: String =
                    name.chars().take(LONGEST_PROFILE_NAME - suffix.len()).collect::<String>() + &suffix;
                say(format!("Apple found duplicate profile names. Retrying with {unique}"));
                create(&unique)
            }
            result => result,
        }
    }

    fn needs_renewal(&self, profile: &Value) -> bool {
        let Ok(end) = attribute(profile, "expirationDate").parse::<Timestamp>() else { return false };
        end.duration_since(Timestamp::now()) < SignedDuration::from_hours(24 * ENDS_SOON_DAYS)
            && can_be_extended(end, self.identity.expires)
    }

    /// Apple is only asked about certificates and devices when the cheaper checks pass.
    fn is_usable(&self, profile: &Value, certificate: &str, devices: &BTreeSet<String>) -> Result<bool, ApiError> {
        Ok(attribute(profile, "profileType") == PROFILE_TYPE
            && attribute(profile, "profileState") == "ACTIVE"
            && self.client.profile_certificates(id_of(profile))?.contains(certificate)
            && devices.is_subset(&self.client.profile_devices(id_of(profile))?))
    }

    fn profile_content(&self, profile: &Value) -> Result<Vec<u8>, ApiError> {
        let mut content = attribute(profile, "profileContent").to_owned();
        if content.is_empty() {
            content = attribute(&self.client.profile(id_of(profile))?, "profileContent").to_owned();
        }
        Ok(base64::engine::general_purpose::STANDARD.decode(content.trim()).unwrap_or_default())
    }

    /// The last profile of every App ID stays on disk for inspection; signing does not need the file.
    fn keep_copy(&self, identifier: &str, data: &[u8], warn: Say) {
        let path = self.cache_dir.join(format!("{identifier}.mobileprovision"));
        if let Err(error) = std::fs::write(&path, data) {
            warn(format!("Could not store the profile for {identifier}: {error}"));
        }
    }

    /// Remove older profiles this tool created for the same App ID (never touch others).
    fn delete_stale(&self, profiles: &[Value], keep: &str, say: Say, warn: Say) {
        for profile in profiles {
            let name = attribute(profile, "name");
            if id_of(profile) != keep && name.starts_with(MANAGED_PROFILE_PREFIX) {
                match self.client.delete_profile(id_of(profile)) {
                    Ok(()) => say(format!("Deleted outdated profile {name}")),
                    Err(error) => warn(format!("Could not delete outdated profile {name}: {error}")),
                }
            }
        }
    }
}
