//! Finding the app inside an IPA and describing its parts.
//!
//! Real-world IPAs are messy: wrong name encodings, leftover copy protection, missing programs. All of
//! that is tolerated and noted on the model; only an IPA that is unusable as a whole is an error.

use plist::{Dictionary, Value};
use rayon::prelude::*;

use super::model::{AppInfo, Bundle, BundleKind, file_name, stem};
use super::tree::Tree;
use super::{macho, plists, profile};
use crate::limits;

/// Tweak libraries that merge all shared app data into the first app group of each bundle.
const APP_GROUP_REDIRECTORS: [&str; 2] = ["zxPluginsInject", "NoPluginsPatch"];
const SYSTEM_LIBRARIES: [&str; 2] = ["/System/", "/usr/lib/"];
pub const MISSING_EXECUTABLE: &str = "executable missing";

/// Letters, digits, dots, hyphens and underscores. Bundle IDs become file and folder names here.
pub fn is_bundle_id(text: &str) -> bool {
    let harmless = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_');
    !text.starts_with('.') && !text.contains("..") && !text.is_empty() && text.bytes().all(harmless)
}

/// The app's folder. Archives without a Payload folder are brought into the usual layout.
pub fn find_app(tree: &mut Tree, warnings: &mut Vec<String>) -> Result<String, String> {
    let apps_in = |tree: &Tree, parent: &str| -> Vec<String> {
        let is_app = |path: &&String| {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            folder == parent && name.ends_with(".app")
        };
        tree.folders().filter(is_app).cloned().collect()
    };
    let mut apps = apps_in(tree, "Payload");
    if apps.is_empty()
        && let Some(loose) = apps_in(tree, "").into_iter().next()
    {
        let moved = format!("Payload/{loose}");
        tree.rename_folder(&loose, &moved);
        apps.push(moved);
    }
    apps.retain(|app| tree.has_file(&format!("{app}/Info.plist")));
    if apps.len() > 1 {
        warnings.push(format!("The IPA contains {} apps, using {}", apps.len(), apps[0]));
    }
    apps.into_iter()
        .next()
        .ok_or_else(|| "No app found: the IPA has no Payload/<Name>.app with an Info.plist.".to_owned())
}

pub fn read_info(tree: &Tree, bundle: &str) -> Result<Dictionary, String> {
    let data = tree.read(&format!("{bundle}/Info.plist"), limits::PLIST_BYTES).map_err(|error| error.to_string())?;
    plists::parse_dictionary(&data).map_err(|error| format!("unreadable Info.plist: {error}"))
}

fn kind_of(relpath: &str) -> BundleKind {
    if relpath.is_empty() {
        BundleKind::App
    } else if relpath.ends_with(".appex") {
        BundleKind::Extension
    } else if relpath.starts_with("Watch/") {
        BundleKind::WatchApp
    } else if relpath.starts_with("AppClips/") {
        BundleKind::AppClip
    } else {
        BundleKind::Extension
    }
}

/// Every .appex and nested .app at any depth, except helpers inside Frameworks, which are not signed
/// with a profile of their own.
pub fn nested_bundles(tree: &Tree, app: &str) -> Vec<String> {
    let prefix = format!("{app}/");
    let nested = tree.folders().filter_map(|path| path.strip_prefix(&prefix)).filter(|relpath| {
        let (parents, name) = relpath.rsplit_once('/').unwrap_or(("", relpath));
        (name.ends_with(".appex") || name.ends_with(".app")) && !parents.split('/').any(|part| part == "Frameworks")
    });
    nested.map(str::to_owned).collect()
}

fn read_bundle(tree: &Tree, app: &str, relpath: &str, info: Result<Dictionary, String>) -> Bundle {
    let folder = if relpath.is_empty() { app.to_owned() } else { format!("{app}/{relpath}") };
    let mut problems = Vec::new();
    let info = info.unwrap_or_else(|error| {
        problems.push(format!("Info.plist missing or unreadable ({error})"));
        Dictionary::new()
    });
    let mut bundle_id = plists::text(&info, &["CFBundleIdentifier"]);
    if !is_bundle_id(&bundle_id) {
        problems.push(if bundle_id.is_empty() { "no CFBundleIdentifier" } else { "invalid CFBundleIdentifier" }.into());
        bundle_id.clear();
    }
    let mut name = plists::text(&info, &["CFBundleDisplayName", "CFBundleName"]);
    if name.is_empty() {
        name = stem(&folder).to_owned();
    }
    let inner = |outer: &str, key: &str| {
        let outer = info.get(outer).and_then(Value::as_dictionary);
        outer.map(|dictionary| plists::text(dictionary, &[key])).filter(|text| !text.is_empty())
    };
    let extension_point = inner("NSExtension", "NSExtensionPointIdentifier")
        .or_else(|| inner("EXAppExtensionAttributes", "EXExtensionPointIdentifier"))
        .unwrap_or_default();

    let executable = plists::text(&info, &["CFBundleExecutable"]);
    let mut program = macho::Program::default();
    let path = format!("{folder}/{executable}");
    if executable.is_empty() || !tree.has_file(&path) {
        problems.push(MISSING_EXECUTABLE.into());
    } else {
        match tree.read(&path, limits::PROGRAM_BYTES) {
            Ok(data) => {
                program = macho::inspect(&data);
                if !program.is_64_bit {
                    problems.push("executable is not a 64-bit Mach-O".into());
                }
            }
            Err(error) => problems.push(format!("executable unreadable ({error})")),
        }
    }
    let entitlements = program.entitlements().cloned().unwrap_or_default();
    let mut entitlement_keys: Vec<String> =
        entitlements.keys().filter(|key| key.len() <= limits::TEXT_FIELD_CHARS).take(256).cloned().collect();
    entitlement_keys.sort();
    Bundle {
        relpath: relpath.to_owned(),
        kind: kind_of(relpath),
        bundle_id,
        executable,
        name,
        extension_point,
        encrypted: program.encrypted,
        dylibs: program.dylibs,
        problems,
        entitlement_keys,
        app_groups: profile::app_groups(&entitlements),
    }
}

pub fn inspect(tree: &mut Tree, warnings: &mut Vec<String>) -> Result<AppInfo, String> {
    let app = find_app(tree, warnings)?;
    let tree = &*tree;
    let info = read_info(tree, &app);
    let main_info = info.clone().unwrap_or_default();
    let main = read_bundle(tree, &app, "", info);
    if main.bundle_id.is_empty() {
        return Err("The app has no valid bundle identifier (CFBundleIdentifier).".into());
    }
    if main.problems.iter().any(|problem| problem == MISSING_EXECUTABLE) {
        return Err("The app's executable is missing from the IPA.".into());
    }
    let relpaths = nested_bundles(tree, &app);
    if relpaths.len() > limits::NESTED_BUNDLES {
        return Err("The app has too many extensions.".into());
    }
    // Programs are read into memory, so big ones do not all go at once.
    let sized: Vec<(String, Result<Dictionary, String>, u64)> = relpaths
        .into_iter()
        .map(|relpath| {
            let folder = format!("{app}/{relpath}");
            let info = read_info(tree, &folder);
            let executable = info.as_ref().map(|info| plists::text(info, &["CFBundleExecutable"])).unwrap_or_default();
            let size = tree.node(&format!("{folder}/{executable}")).map_or(0, |node| tree.size(node));
            (relpath, info, size)
        })
        .collect();
    let mut bundles = vec![main];
    for batch in crate::batches(&sized, |(_, _, size)| *size, limits::PROGRAM_BYTES) {
        let read = batch.par_iter().map(|(relpath, info, _)| read_bundle(tree, &app, relpath, info.clone()));
        bundles.par_extend(read);
    }

    let main = &bundles[0];
    let some_or = |keys: &[&str], default: &str| {
        let text = plists::text(&main_info, keys);
        if text.is_empty() { default.to_owned() } else { text }
    };
    let redirects = |library: &String| APP_GROUP_REDIRECTORS.iter().any(|name| file_name(library).contains(name));
    Ok(AppInfo {
        name: main.name.clone(),
        bundle_id: main.bundle_id.clone(),
        version: some_or(&["CFBundleShortVersionString", "CFBundleVersion"], "1.0"),
        build: some_or(&["CFBundleVersion"], ""),
        minimum_os: some_or(&["MinimumOSVersion"], ""),
        injected_dylibs: main
            .dylibs
            .iter()
            .filter(|library| !SYSTEM_LIBRARIES.iter().any(|prefix| library.starts_with(prefix)))
            .cloned()
            .collect(),
        redirects_app_groups: bundles.iter().any(|bundle| bundle.dylibs.iter().any(redirects)),
        folder: app,
        bundles,
    })
}
