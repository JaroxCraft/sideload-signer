//! Reading the settings form: a few short fields and two small credential files.

use std::collections::BTreeMap;

use axum::extract::Multipart;

use super::error::{Error, Result};
use super::{blocking, hash_password};
use crate::config::{MINIMUM_PASSWORD_LENGTH, Values};

const FIELDS: [&str; 7] =
    ["PUBLIC_URL", "ASC_KEY_ID", "ASC_ISSUER_ID", "KEEP_BUILDS", "MAX_UPLOAD_MB", "ZIP_LEVEL", "SESSION_DAYS"];
const FILES: [&str; 2] = ["CERT_P12", "ASC_KEY_FILE"];
const LONGEST_VALUE: usize = 2048;
const MOST_FIELDS: usize = 24;
/// The whole request.
pub const LARGEST_FORM: usize = 1024 * 1024;

pub type Changes = (Values, BTreeMap<String, Vec<u8>>);

pub async fn read(mut form: Multipart) -> Result<Changes> {
    let mut fields = Values::new();
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let too_large = |_| Error::bad_request("Settings uploads must total less than 1 MiB.");
    let mut count = 0;
    while let Some(field) = form.next_field().await.map_err(too_large)? {
        count += 1;
        let name = field.name().unwrap_or_default().to_owned();
        if count > MOST_FIELDS {
            return Err(Error::bad_request("Too many fields."));
        }
        if FILES.contains(&name.as_str()) {
            let chosen = field.file_name().is_some_and(|file| !file.is_empty());
            let content = field.bytes().await.map_err(too_large)?;
            if chosen {
                files.insert(name, content.to_vec());
            }
        } else {
            let value = field.text().await.map_err(too_large)?;
            if value.len() > LONGEST_VALUE {
                return Err(Error::bad_request(format!("Invalid value for {name}")));
            }
            fields.insert(name, value);
        }
    }

    let filled = |name: &str| fields.get(name).filter(|value| !value.is_empty());
    let mut changes: Values =
        FIELDS.iter().filter_map(|name| Some(((*name).to_owned(), fields.get(*name)?.trim().to_owned()))).collect();
    let in_range = |name: &str, low: u32, high: u32| {
        changes.get(name).is_none_or(|value| value.parse().is_ok_and(|number: u32| (low..=high).contains(&number)))
    };
    if !in_range("ZIP_LEVEL", 0, 9) {
        return Err(Error::bad_request("Compression must be between 0 and 9."));
    }
    if !in_range("SESSION_DAYS", 1, 3650) {
        return Err(Error::bad_request("Login lifetime must be between 1 and 3650 days."));
    }
    if let Some(password) = filled("APP_PASSWORD").cloned() {
        if password.chars().count() < MINIMUM_PASSWORD_LENGTH {
            return Err(Error::bad_request("Choose a login password with at least 8 characters."));
        }
        changes.insert("password_hash".into(), blocking(move || hash_password(&password)).await);
    }
    if let Some(password) = filled("CERT_P12_PASSWORD") {
        changes.insert("CERT_P12_PASSWORD".into(), password.clone());
    } else if filled("clear_password").is_some() {
        changes.insert("CERT_P12_PASSWORD".into(), String::new());
    }
    for name in FILES {
        let remove = filled(&format!("remove_{name}")).is_some();
        match files.get(name) {
            Some(content) if content.is_empty() || remove => {
                return Err(Error::bad_request("Choose a non-empty file or remove the existing one."));
            }
            None if remove => drop(files.insert(name.into(), Vec::new())),
            _ => {}
        }
    }
    Ok((changes, files))
}
