//! Checking a signed IPA before it is offered for installation.
//!
//! The finished file is opened again and read like iOS would: signature, embedded profile and bundle
//! ID of every part must belong together, and every hash in the signature must match the program.

use std::collections::BTreeSet;
use std::path::Path;

use rayon::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::archive::Archive;
use crate::ipa::inspect::{find_app, read_info};
use crate::ipa::macho::{self, Program};
use crate::ipa::plists;
use crate::ipa::profile::{ProfileInfo, app_groups};
use crate::ipa::tree::Tree;
use crate::limits;

#[derive(Debug, Default, Clone, Serialize)]
pub struct BundleCheck {
    pub relpath: String,
    pub bundle_id: String,
    pub app_id: String,
    pub profile_app_id: String,
    pub aps_environment: Option<String>,
    pub first_app_group: String,
    /// The app's first group, set only when this extension's differs and a tweak makes that matter.
    #[serde(rename = "app_group_differs_from")]
    pub main_group_if_different: String,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl BundleCheck {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

pub struct VerifyReport {
    pub bundles: Vec<BundleCheck>,
}

impl VerifyReport {
    pub fn ok(&self) -> bool {
        !self.bundles.is_empty() && self.bundles.iter().all(BundleCheck::ok)
    }

    pub fn to_json(&self) -> Value {
        let bundles = self.bundles.iter().map(|check| {
            let mut saved = serde_json::to_value(check).expect("checks are plain data");
            saved["ok"] = check.ok().into();
            saved
        });
        json!({"ok": self.ok(), "bundles": bundles.collect::<Vec<_>>()})
    }
}

/// A bundle fails when iOS would refuse it. Differing first app groups are only a warning, because
/// they matter only for tweaks that redirect app groups.
pub fn verify(ipa: &Path, redirects_app_groups: bool) -> Result<VerifyReport, String> {
    let unreadable = |error: std::io::Error| format!("The signed IPA is unreadable: {error}");
    let mut tree = Tree::new(Archive::open(ipa).map_err(unreadable)?).map_err(unreadable)?;
    let app = find_app(&mut tree)?;
    let prefix = format!("{app}/");
    let nested = tree.folders().filter_map(|folder| folder.strip_prefix(&prefix)).filter(|relpath| {
        let (parents, name) = relpath.rsplit_once('/').unwrap_or(("", relpath));
        (name.ends_with(".appex") || name.ends_with(".app")) && !parents.split('/').any(|part| part == "Frameworks")
    });
    let mut bundles = Vec::new();
    let mut main_group = String::new();
    for relpath in std::iter::once("").chain(nested) {
        let folder = if relpath.is_empty() { app.clone() } else { format!("{prefix}{relpath}") };
        let Ok(info) = read_info(&tree, &folder) else { continue };
        let mut check = BundleCheck {
            relpath: relpath.to_owned(),
            bundle_id: plists::text(&info, &["CFBundleIdentifier"]),
            ..Default::default()
        };
        let path = format!("{folder}/{}", plists::text(&info, &["CFBundleExecutable"]));
        match tree.read(&path, limits::PROGRAM_BYTES + (64 << 20)) {
            Ok(data) if !macho::slices(&data).is_empty() => {
                let program = macho::inspect(&data);
                if !hashes_match(&data) {
                    check.errors.push("the signature does not match the program".into());
                }
                let profile = tree.read(&format!("{folder}/embedded.mobileprovision"), limits::PLIST_BYTES);
                check_signature(&mut check, &program, profile.ok().map(|data| data.into_owned()));
                check_push_and_groups(&mut check, &program, &main_group, redirects_app_groups);
                if relpath.is_empty() {
                    main_group = check.first_app_group.clone();
                }
            }
            _ => check.errors.push("executable missing".into()),
        }
        bundles.push(check);
    }
    Ok(VerifyReport { bundles })
}

/// Signature, embedded profile and bundle ID must all name the same App ID.
fn check_signature(check: &mut BundleCheck, program: &Program, profile: Option<Vec<u8>>) {
    let app_ids: BTreeSet<String> = program
        .entitlements_per_slice
        .iter()
        .map(|entitlements| plists::text(entitlements, &["application-identifier"]))
        .collect();
    check.app_id = app_ids.first().cloned().unwrap_or_default();
    if app_ids.len() != 1 || check.app_id.is_empty() {
        check.errors.push("not signed with an App ID (or the slices disagree)".into());
    }
    match profile.map(ProfileInfo::parse) {
        Some(Ok(profile)) => check.profile_app_id = profile.application_identifier,
        _ => check.errors.push("no provisioning profile embedded".into()),
    }
    let (app_id, profile_id) = (&check.app_id, &check.profile_app_id);
    if !profile_id.is_empty() && app_id != profile_id {
        check.errors.push(format!("signature ({app_id}) and profile ({profile_id}) disagree"));
    }
    if !app_id.is_empty() && !belongs_to(app_id, &check.bundle_id) {
        check.errors.push(format!("App ID {app_id} does not belong to {}", check.bundle_id));
    }
}

/// `TEAM.com.vendor.app` belongs to `com.vendor.app`, and so does the form with the team inserted,
/// `TEAM.com.vendor.app.TEAM`.
fn belongs_to(app_id: &str, bundle_id: &str) -> bool {
    let (team, rest) = app_id.split_once('.').unwrap_or((app_id, ""));
    rest == bundle_id || rest.replace(&format!(".{team}"), "") == bundle_id
}

fn check_push_and_groups(check: &mut BundleCheck, program: &Program, main_group: &str, redirects: bool) {
    let entitlements = program.entitlements().cloned().unwrap_or_default();
    check.aps_environment = Some(plists::text(&entitlements, &["aps-environment"])).filter(|value| !value.is_empty());
    check.first_app_group = app_groups(&entitlements).into_iter().next().unwrap_or_default();
    if check.relpath.is_empty() {
        if check.aps_environment.as_deref() != Some("production") {
            check
                .warnings
                .push("The app is not signed for production push; vendor notifications will not arrive.".into());
        }
    } else if redirects
        && !check.first_app_group.is_empty()
        && !main_group.is_empty()
        && check.first_app_group != main_group
    {
        check.main_group_if_different = main_group.to_owned();
    }
}

/// Recompute the page hashes and compare them with both code directories.
fn hashes_match(data: &[u8]) -> bool {
    let check = |slice: &[u8]| -> Option<bool> {
        let (_, commands) = macho::commands(slice)?;
        let command = commands.iter().find(|command| command.kind == macho::LC_CODE_SIGNATURE)?;
        let start = macho::u32_le(slice, command.at + 8)? as usize;
        let parts = macho::signature_parts(slice.get(start..)?)?;
        let number = |part: &[u8], at: usize| Some(macho::u32_le(part, at)?.swap_bytes() as usize);
        let mut directories = 0;
        for (_, part) in parts.iter().filter(|(kind, _)| matches!(kind, 0 | 0x1000)) {
            let (hashes_at, count, limit) = (number(part, 16)?, number(part, 28)?, number(part, 32)?);
            let (size, kind) = (*part.get(36)? as usize, *part.get(37)?);
            let hashes = part.get(hashes_at..hashes_at.checked_add(count.checked_mul(size)?)?)?;
            let code = slice.get(..limit)?;
            if limit != start || code.len().div_ceil(4096) != count {
                return Some(false);
            }
            let good = code.par_chunks(4096).zip(hashes.par_chunks(size.max(1))).all(|(page, hash)| match kind {
                1 => Sha1::digest(page).as_slice() == hash,
                2 => Sha256::digest(page).as_slice() == hash,
                _ => false,
            });
            if !good {
                return Some(false);
            }
            directories += 1;
        }
        Some(directories > 0)
    };
    let slices = macho::slices(data);
    !slices.is_empty() && slices.into_iter().all(|range| check(&data[range]) == Some(true))
}
