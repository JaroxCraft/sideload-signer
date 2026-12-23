//! Turning tweak files into libraries that can be added to an app.
//!
//! * `.dylib`: added as it is.
//! * `.deb`: a jailbreak package. Its tweak libraries are added; `*.framework` and `*.bundle` folders
//!   are copied into the app so the libraries find what they need.
//!
//! Jailbreak tweaks expect a helper library (Cydia Substrate) at a place that does not exist on normal
//! phones. When the app ships its own copy, those paths are pointed at it; otherwise a warning is given.

use std::collections::BTreeMap;
use std::io::{self, Read};

use crate::ipa::macho;
use crate::ipa::model::{file_name, stem};
use crate::ipa::tree::Tree;
use crate::limits;

const SUBSTRATE_PATHS: [&str; 5] = [
    "/Library/Frameworks/CydiaSubstrate.framework/CydiaSubstrate",
    "/usr/lib/libsubstrate.dylib",
    "@rpath/libsubstrate.dylib",
    "/var/jb/Library/Frameworks/CydiaSubstrate.framework/CydiaSubstrate",
    "/var/jb/usr/lib/libsubstrate.dylib",
];
pub const SUBSTRATE_RPATH: &str = "@rpath/CydiaSubstrate.framework/CydiaSubstrate";
/// Where a package keeps its tweak libraries; "rootless" jailbreaks put everything under var/jb.
const LIBRARY_FOLDERS: [&str; 3] =
    ["Library/MobileSubstrate/DynamicLibraries", "Library/TweakInject", "usr/lib/TweakInject"];
const ROOTLESS: &str = "var/jb/";

pub struct TweakFile {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Default)]
pub struct PreparedTweaks {
    /// Libraries to add: (file name, contents).
    pub dylibs: Vec<(String, Vec<u8>)>,
    pub copied: Vec<String>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
}

/// Unpack tweak files, copy their resources into the app and return the libraries to add.
pub fn prepare_tweaks(files: Vec<TweakFile>, tree: &mut Tree, app: &str) -> Result<PreparedTweaks, String> {
    let mut result = PreparedTweaks::default();
    let mut libraries = Vec::new();
    for file in files {
        if file.name.to_ascii_lowercase().ends_with(".dylib") {
            libraries.push((file.name, file.data));
        } else {
            let package = unpack_deb(&file.data).map_err(|error| format!("{}: {error}", file.name))?;
            libraries.extend(add_package(&file.name, package, tree, app, &mut result));
        }
    }
    let has_substrate = tree.has_folder(&format!("{app}/Frameworks/CydiaSubstrate.framework"));
    for (name, mut data) in libraries {
        if !macho::inspect(&data).is_64_bit {
            return Err(format!("{name} is not a library for 64-bit iPhones"));
        }
        if has_substrate {
            if rewrite_library_paths(&mut data, &SUBSTRATE_PATHS, SUBSTRATE_RPATH, &mut result.warnings) > 0 {
                result.notes.push(format!("Pointed {name} to the app's own Cydia Substrate"));
            }
        } else if macho::inspect(&data).dylibs.iter().any(|library| SUBSTRATE_PATHS.contains(&library.as_str())) {
            result.warnings.push(format!(
                "{name} needs Cydia Substrate, which this app does not include. It will most likely crash on launch."
            ));
        }
        result.dylibs.retain(|(existing, _)| *existing != name);
        result.dylibs.push((name, data));
    }
    Ok(result)
}

type Package = BTreeMap<String, Vec<u8>>;

/// Copy a package's resource folders into the app and return its libraries.
fn add_package(
    name: &str, package: Package, tree: &mut Tree, app: &str, result: &mut PreparedTweaks,
) -> Vec<(String, Vec<u8>)> {
    let in_library_folder = |path: &str| {
        let path = path.strip_prefix(ROOTLESS).unwrap_or(path);
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        path.ends_with(".dylib") && LIBRARY_FOLDERS.contains(&folder)
    };
    let mut libraries = Vec::new();
    let mut added: Vec<String> = Vec::new();
    for (path, data) in package {
        if in_library_folder(&path) {
            libraries.push((file_name(&path).to_owned(), data));
            continue;
        }
        // The outermost .framework or .bundle folder this file is in.
        let mut start = 0;
        let resource = path.split('/').find_map(|part| {
            let at = start;
            start += part.len() + 1;
            (path.len() > at + part.len() && (part.ends_with(".framework") || part.ends_with(".bundle")))
                .then_some((part, at))
        });
        let Some((folder, at)) = resource else { continue };
        let parent = if folder.ends_with(".framework") { "Frameworks/" } else { "" };
        let target = format!("{parent}{folder}");
        if !added.contains(&target) {
            if tree.has_folder(&format!("{app}/{target}")) {
                continue; // the app's own copy wins
            }
            added.push(target.clone());
        }
        tree.write(&format!("{app}/{parent}{}", &path[at..]), data);
    }
    if libraries.is_empty() {
        result.warnings.push(format!("{}: no tweak library found in the package", stem(name)));
    }
    result.copied.extend(added);
    libraries
}

/// Replace library paths a program loads. Each path sits in a fixed space inside its load command, so
/// the new one is only written when it fits. Returns how many were replaced.
pub fn rewrite_library_paths(data: &mut [u8], old: &[&str], new: &str, warnings: &mut Vec<String>) -> usize {
    let mut replaced = 0;
    for range in macho::slices(data) {
        let slice = &mut data[range];
        let Some((_, commands)) = macho::commands(slice) else { continue };
        for command in commands.iter().filter(|command| command.loads_library()) {
            let (Some(current), Some(room)) = (command.library(slice), command.library_room(slice)) else { continue };
            if !old.contains(&current.as_str()) {
                continue;
            }
            if new.len() + 1 > room.len() {
                warnings.push(format!("Cannot rewrite {current}: the new path is longer than the load command"));
                continue;
            }
            let room = &mut slice[room];
            room.fill(0);
            room[..new.len()].copy_from_slice(new.as_bytes());
            replaced += 1;
        }
    }
    replaced
}

/// The files of a .deb package. It is an "ar" archive whose `data.tar.*` member holds them.
pub fn unpack_deb(data: &[u8]) -> Result<Package, String> {
    const HEADER: usize = 60;
    let mut rest = data.strip_prefix(b"!<arch>\n").ok_or("not a Debian package")?;
    while rest.len() >= HEADER {
        let (header, body) = rest.split_at(HEADER);
        let field = |range: std::ops::Range<usize>| std::str::from_utf8(&header[range]).unwrap_or_default().trim();
        // Parsed as an unsigned number: a negative length would send the reader back to where it was.
        let size: usize = field(48..58).parse().map_err(|_| "damaged package")?;
        let member = body.get(..size).ok_or("damaged package")?;
        let name = field(0..16).trim_end_matches('/');
        if name.starts_with("data.tar") {
            return unpack_tar(name, member);
        }
        rest = body.get(size + size % 2..).unwrap_or_default();
    }
    Err("no data.tar inside".into())
}

/// Passes data on until a limit is reached, then fails instead of ending quietly.
struct Limited<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.left = self
            .left
            .checked_sub(count as u64)
            .ok_or_else(|| io::Error::other("the package is too large once unpacked"))?;
        Ok(count)
    }
}

fn unpack_tar(name: &str, data: &[u8]) -> Result<Package, String> {
    let unreadable = |error: &dyn std::fmt::Display| format!("unreadable package: {error}");
    let plain: Box<dyn Read> = if name.ends_with(".gz") {
        Box::new(flate2::read::MultiGzDecoder::new(data))
    } else if name.ends_with(".xz") {
        Box::new(lzma_rust2::XzReader::new_mem_limit(data, true, limits::TWEAK_DECODER_MEMORY_KB))
    } else if name.ends_with(".lzma") {
        Box::new(
            lzma_rust2::LzmaReader::new_mem_limit(data, limits::TWEAK_DECODER_MEMORY_KB, None)
                .map_err(|error| unreadable(&error))?,
        )
    } else if name.ends_with(".zst") {
        Box::new(ruzstd::decoding::StreamingDecoder::new(data).map_err(|error| unreadable(&error))?)
    } else {
        Box::new(data)
    };
    let mut archive = tar::Archive::new(Limited { inner: plain, left: limits::TWEAK_UNPACKED_BYTES });
    let mut files = Package::new();
    for (count, entry) in archive.entries().map_err(|error| unreadable(&error))?.enumerate() {
        if count >= limits::TWEAK_ENTRIES {
            return Err("the package has too many files".into());
        }
        let mut entry = entry.map_err(|error| unreadable(&error))?;
        if !entry.header().entry_type().is_file() {
            continue; // links and devices have no place in an app
        }
        let path = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
        if parts.is_empty() || parts.contains(&"..") {
            continue;
        }
        let mut contents = Vec::new();
        entry.read_to_end(&mut contents).map_err(|error| unreadable(&error))?;
        files.insert(parts.join("/"), contents);
    }
    Ok(files)
}
