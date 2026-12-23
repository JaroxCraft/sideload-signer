//! Changes made to the app before signing.
//!
//! * **Repairs** that always run, so odd IPAs still install (leftover copy protection, extensions
//!   whose bundle ID is not prefixed by the app's, parts that can never work with an Ad Hoc profile).
//! * **User options** from [`SigningOptions`].

use std::collections::BTreeMap;

use plist::Dictionary;

use super::options::{BundleIdMode, SigningOptions};
use crate::ipa::inspect::read_info;
use crate::ipa::model::{AppInfo, Bundle, BundleKind};
use crate::ipa::plists;
use crate::ipa::tree::Tree;
use crate::limits;

/// Leftovers from the App Store and packaging tools that must not be signed along.
const LEFTOVERS: [&str; 4] = ["SC_Info", "iTunesMetadata.plist", "iTunesArtwork", "META-INF"];

#[derive(Debug, Default)]
pub struct PrepareReport {
    /// Paths of the nested bundles that were removed.
    pub removed: Vec<String>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn prepare(
    tree: &mut Tree, app: &mut AppInfo, options: &SigningOptions, team_id: &str,
) -> Result<PrepareReport, String> {
    let mut report = PrepareReport::default();
    for name in LEFTOVERS {
        let path = app.path(name);
        tree.remove_folder(&path);
        tree.remove_file(&path);
    }
    remove_unwanted_bundles(tree, app, options, &mut report);
    update_bundle_ids(tree, app, options, team_id, &mut report)?;
    apply_other_options(tree, app, options)?;
    Ok(report)
}

/// Drop nested bundles that cannot or should not be signed, with everything inside them.
fn remove_unwanted_bundles(tree: &mut Tree, app: &mut AppInfo, options: &SigningOptions, report: &mut PrepareReport) {
    let mut gone: Vec<String> = Vec::new();
    for bundle in app.nested() {
        let relpath = &bundle.relpath;
        if gone.iter().any(|path| relpath.starts_with(&format!("{path}/"))) {
            gone.push(relpath.clone());
        } else if let Some(reason) = reason_to_remove(bundle, options, report) {
            tree.remove_folder(&app.path(relpath));
            report.removed.push(relpath.clone());
            report.notes.push(format!("Removed {relpath} ({reason})"));
            gone.push(relpath.clone());
        }
    }
    app.bundles.retain(|bundle| !gone.contains(&bundle.relpath));
}

/// Why a bundle has to go. Removals the user did not ask for add a warning.
fn reason_to_remove(bundle: &Bundle, options: &SigningOptions, report: &mut PrepareReport) -> Option<String> {
    let relpath = &bundle.relpath;
    match bundle.kind {
        BundleKind::WatchApp if options.remove_watch_apps => {
            return Some("watch apps need profiles for a paired Apple Watch".into());
        }
        BundleKind::AppClip if options.remove_app_clips => {
            return Some("App Clips cannot be installed with an Ad Hoc profile".into());
        }
        BundleKind::Extension if options.remove_all_extensions || options.remove_extensions.contains(relpath) => {
            return Some("removed on request".into());
        }
        _ => {}
    }
    if !bundle.problems.is_empty() {
        let problems = bundle.problems.join("; ");
        report.warnings.push(format!("{relpath} was removed because it is broken ({problems})."));
        return Some(format!("broken: {problems}"));
    }
    if bundle.encrypted {
        report.warnings.push(format!("{relpath} was removed because it is still encrypted and would crash."));
        return Some("still FairPlay-encrypted".into());
    }
    None
}

fn target_bundle_id(original: &str, options: &SigningOptions, team_id: &str) -> String {
    if !options.bundle_id.is_empty() {
        options.bundle_id.clone()
    } else if options.bundle_id_mode == BundleIdMode::AppId && !original.ends_with(&format!(".{team_id}")) {
        format!("{original}.{team_id}")
    } else {
        original.to_owned()
    }
}

fn update_bundle_ids(
    tree: &mut Tree, app: &mut AppInfo, options: &SigningOptions, team_id: &str, report: &mut PrepareReport,
) -> Result<(), String> {
    let old_main = app.main().bundle_id.clone();
    let new_main = target_bundle_id(&old_main, options, team_id);
    let mut renamed: BTreeMap<String, String> = BTreeMap::new();
    if new_main != old_main {
        if options.bundle_id.is_empty() {
            report.notes.push(format!(
                "Bundle ID set to the App ID {new_main} (lock screen and Handoff work, vendor push does not)"
            ));
        } else {
            report.warnings.push(
                "The bundle ID was changed. The app installs next to the original, but the vendor's push \
                 notifications will not reach it."
                    .into(),
            );
        }
    }
    let mut taken: BTreeMap<String, String> = BTreeMap::new();
    for index in 0..app.bundles.len() {
        let bundle = &app.bundles[index];
        let (relpath, old) = (bundle.relpath.clone(), bundle.bundle_id.clone());
        let mut new = if index == 0 { new_main.clone() } else { nested_id(bundle, &old_main, &new_main, report) };
        if let Some(other) = taken.get(&new) {
            // Apple needs one ID per part.
            let unique = (taken.len()..).map(|number| format!("{new}{number}")).find(|id| !taken.contains_key(id));
            let unique = unique.expect("numbers never run out");
            report.notes.push(format!("{relpath} had the same bundle ID as {other}; renamed to {unique}"));
            new = unique;
        }
        taken.insert(new.clone(), relpath.clone());
        if new != old {
            let companion = renamed.clone();
            edit_info(tree, &app.path(&relpath), |info| {
                info.insert("CFBundleIdentifier".into(), new.clone().into());
                // Watch apps point back to their companion app; keep that link intact.
                let link = info.get("WKCompanionAppBundleIdentifier").and_then(|id| id.as_string());
                if let Some(id) = link.and_then(|id| companion.get(id)) {
                    info.insert("WKCompanionAppBundleIdentifier".into(), id.clone().into());
                }
            })?;
            renamed.insert(old, new.clone());
            app.bundles[index].bundle_id = new;
        }
    }
    app.bundle_id = new_main;
    Ok(())
}

/// The bundle ID an extension needs so that it sits under the app's.
fn nested_id(bundle: &Bundle, old_main: &str, new_main: &str, report: &mut PrepareReport) -> String {
    let under = |parent: &str| bundle.bundle_id.strip_prefix(parent).filter(|rest| rest.starts_with('.'));
    if let Some(rest) = under(old_main) {
        return format!("{new_main}{rest}");
    }
    if under(new_main).is_some() {
        return bundle.bundle_id.clone();
    }
    // iOS refuses extensions whose identifier is not prefixed by the app's.
    let last = bundle.bundle_id.rsplit('.').next().filter(|part| !part.is_empty()).unwrap_or("extension");
    let new = format!("{new_main}.{last}");
    report.notes.push(format!("Renamed {} to {new} (must be prefixed by the app's bundle ID)", bundle.relpath));
    new
}

fn edit_info(tree: &mut Tree, bundle: &str, edit: impl FnOnce(&mut Dictionary)) -> Result<(), String> {
    let path = format!("{bundle}/Info.plist");
    let original = tree.read(&path, limits::PLIST_BYTES).map_err(|error| error.to_string())?.into_owned();
    let mut info = read_info(tree, bundle)?;
    edit(&mut info);
    tree.write(&path, plists::write_like(&original, &info));
    Ok(())
}

fn apply_other_options(tree: &mut Tree, app: &mut AppInfo, options: &SigningOptions) -> Result<(), String> {
    let untouched = options.display_name.is_empty()
        && options.version.is_empty()
        && options.minimum_os.is_empty()
        && !options.enable_file_sharing
        && !options.remove_device_restrictions;
    if untouched {
        return Ok(());
    }
    edit_info(tree, &app.folder, |info| {
        for (key, value) in [
            ("CFBundleDisplayName", &options.display_name),
            ("CFBundleShortVersionString", &options.version),
            ("MinimumOSVersion", &options.minimum_os),
        ] {
            if !value.is_empty() {
                info.insert(key.into(), value.clone().into());
            }
        }
        if options.enable_file_sharing {
            info.insert("UIFileSharingEnabled".into(), true.into());
            info.insert("UISupportsDocumentBrowser".into(), true.into());
        }
        if options.remove_device_restrictions {
            info.remove("UISupportedDevices");
        }
    })?;
    if !options.display_name.is_empty() {
        translate_display_name(tree, &app.folder, &options.display_name);
        app.name = options.display_name.clone();
    }
    if !options.version.is_empty() {
        app.version = options.version.clone();
    }
    if !options.minimum_os.is_empty() {
        app.minimum_os = options.minimum_os.clone();
    }
    Ok(())
}

/// Localised names win over Info.plist, so every InfoPlist.strings has to change too.
fn translate_display_name(tree: &mut Tree, folder: &str, name: &str) {
    let is_strings_file = |path: &&String| {
        let mut parts = path[folder.len() + 1..].split('/');
        parts.next().is_some_and(|part| part.ends_with(".lproj"))
            && parts.next() == Some("InfoPlist.strings")
            && parts.next().is_none()
    };
    let paths: Vec<String> = tree.below(folder).map(|(path, _)| path).filter(is_strings_file).cloned().collect();
    for path in paths {
        let changed = tree.read(&path, limits::PLIST_BYTES).ok().and_then(|data| with_display_name(&data, name));
        if let Some(changed) = changed {
            tree.write(&path, changed);
        }
    }
}

/// A .strings file is a binary property list or text (UTF-8 or UTF-16) with `"key" = "value";` lines.
fn with_display_name(data: &[u8], name: &str) -> Option<Vec<u8>> {
    if plists::is_binary(data) {
        let mut strings = plists::parse_dictionary(data).ok()?;
        if !strings.contains_key("CFBundleDisplayName") && !strings.contains_key("CFBundleName") {
            return None;
        }
        strings.insert("CFBundleDisplayName".into(), name.into());
        return Some(plists::write_like(data, &strings));
    }
    type Units = (fn([u8; 2]) -> u16, fn(u16) -> [u8; 2]);
    let wide: Option<Units> = match data {
        [0xff, 0xfe, ..] => Some((u16::from_le_bytes, u16::to_le_bytes)),
        [0xfe, 0xff, ..] => Some((u16::from_be_bytes, u16::to_be_bytes)),
        _ => None,
    };
    let text = match wide {
        Some((read, _)) => {
            let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|pair| read([pair[0], pair[1]])).collect();
            String::from_utf16_lossy(&units)
        }
        None => String::from_utf8_lossy(data).into_owned(),
    };
    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
    let changed = replace_value(&text, "CFBundleDisplayName", &escaped);
    (changed != text).then(|| match wide {
        Some((_, write)) => changed.encode_utf16().flat_map(write).collect(),
        None => changed.into_bytes(),
    })
}

/// Replace the value of every `key = "value"`, with or without quotes around the key.
fn replace_value(text: &str, key: &str, new: &str) -> String {
    let (mut output, mut rest) = (String::with_capacity(text.len() + new.len()), text);
    while let Some(at) = rest.find(key) {
        let after = &rest[at + key.len()..];
        let equals = after.strip_prefix('"').unwrap_or(after).trim_start().strip_prefix('=');
        let value = equals.and_then(|value| value.trim_start().strip_prefix('"'));
        let mut escaped = false;
        let end = value.and_then(|value| {
            value.find(|character| {
                let ends = character == '"' && !escaped;
                escaped = character == '\\' && !escaped;
                ends
            })
        });
        let (kept, next) = match (value, end) {
            (Some(value), Some(end)) => (rest.len() - value.len(), &value[end..]),
            _ => (at + key.len(), after),
        };
        output.push_str(&rest[..kept]);
        output.push_str(if end.is_some() { new } else { "" });
        rest = next;
    }
    output + rest
}
