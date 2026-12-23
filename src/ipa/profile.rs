//! Provisioning profiles: Apple's permission slip naming the App ID, team, devices and entitlements.
//!
//! A `.mobileprovision` is a signed wrapper around a plain XML property list, so the list can be
//! found directly in its bytes. Apple's signature is not checked here: profiles come from Apple's API
//! or from the app being inspected.

use std::sync::Arc;

use jiff::Timestamp;
use plist::Dictionary;

use super::plists;
use crate::limits;

#[derive(Clone)]
pub struct ProfileInfo {
    pub data: Arc<Vec<u8>>,
    pub name: String,
    pub application_identifier: String,
    pub team_id: String,
    pub expires: Option<Timestamp>,
    pub entitlements: Dictionary,
}

fn find(data: &[u8], text: &[u8]) -> Option<usize> {
    data.windows(text.len()).position(|window| window == text)
}

impl ProfileInfo {
    pub fn parse(data: Vec<u8>) -> Result<ProfileInfo, String> {
        const END: &[u8] = b"</plist>";
        let start = find(&data, b"<?xml").ok_or("not a provisioning profile")?;
        let length = find(&data[start..], END).ok_or("not a provisioning profile")? + END.len();
        let info = plists::parse_dictionary(&data[start..start + length])
            .map_err(|error| format!("unreadable provisioning profile: {error}"))?;
        let entitlements =
            info.get("Entitlements").and_then(|value| value.as_dictionary()).cloned().unwrap_or_default();
        let expires = info.get("ExpirationDate").and_then(|value| value.as_date());
        Ok(ProfileInfo {
            name: plists::text(&info, &["Name"]),
            application_identifier: plists::text(&entitlements, &["application-identifier"]),
            team_id: plists::texts(info.get("TeamIdentifier"), 1).pop().unwrap_or_default(),
            expires: expires.and_then(|date| Timestamp::try_from(std::time::SystemTime::from(date)).ok()),
            entitlements,
            data: Arc::new(data),
        })
    }

    pub fn app_groups(&self) -> Vec<String> {
        app_groups(&self.entitlements)
    }

    /// `2027-12-19T10:00:00`, in UTC.
    pub fn expires_text(&self) -> String {
        self.expires.map(|moment| moment.strftime("%Y-%m-%dT%H:%M:%S").to_string()).unwrap_or_default()
    }
}

pub fn app_groups(entitlements: &Dictionary) -> Vec<String> {
    plists::texts(entitlements.get("com.apple.security.application-groups"), limits::APP_GROUPS)
}
