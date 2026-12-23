//! Signing a whole app and packing it into an IPA in one pass.
//!
//! Order matters: a bundle's signature covers every file inside it, including the signed programs of
//! the bundles it contains, so signing goes from the innermost bundle to the app itself. Each file is
//! read, hashed and packed exactly once. Files that signing does not touch keep their compressed form.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufWriter};
use std::path::Path;

use plist::{Dictionary, Value};
use rayon::prelude::*;

use super::codesign::{self, Entitlements, Layout, LibraryChanges, SignRequest};
use crate::apple::identity::SigningIdentity;
use crate::archive::{ArchiveWriter, DEFLATED, Packed, deflate_piece};
use crate::hashing::{Hasher, Hashes, PageHasher};
use crate::ipa::icon::icon_names;
use crate::ipa::inspect::read_info;
use crate::ipa::macho;
use crate::ipa::model::{AppInfo, BundleKind, file_name};
use crate::ipa::plists;
use crate::ipa::profile::ProfileInfo;
use crate::ipa::tree::{Node, Tree};
use crate::limits;
use crate::splice::{self, BlockReader, Boundary};

const APP_GROUPS: &str = "com.apple.security.application-groups";
const SIGNED_FOLDERS: [&str; 4] = [".app", ".appex", ".framework", ".xctest"];
/// Files held in memory at the same time. A single larger file still goes through, on its own.
const BATCH_BYTES: u64 = 192 * 1024 * 1024;
/// Uncompressed files above this stay as they are instead of being read into memory.
const LARGEST_RECOMPRESSED: u64 = BATCH_BYTES;
/// Memory for a program that is signed as it streams by.
const STREAM_BYTES: u64 = 16 * 1024 * 1024;
const STREAM_BUFFER: usize = 256 * 1024;
/// Enough of a program to hold its load commands.
const HEAD_BYTES: usize = 256 * 1024;
/// Signing a byte takes about this many times as long as copying one.
const PROGRAM_WEIGHT: u64 = 4;

#[derive(Debug)]
pub enum SignError {
    Cancelled,
    Failed(String),
}

impl From<String> for SignError {
    fn from(message: String) -> Self {
        SignError::Failed(message)
    }
}

impl From<io::Error> for SignError {
    fn from(error: io::Error) -> Self {
        SignError::Failed(error.to_string())
    }
}

pub struct SignJob<'a> {
    pub tree: Tree,
    pub app: &'a AppInfo,
    pub identity: &'a SigningIdentity,
    /// The profile of every bundle, by its path inside the app; "" is the app itself.
    pub profiles: BTreeMap<String, ProfileInfo>,
    /// The app group every bundle should list first; empty for none.
    pub primary_group: String,
    /// Libraries to add: (file name, contents).
    pub add_libraries: Vec<(String, Vec<u8>)>,
    pub add_to_extensions: bool,
    pub remove_libraries: Vec<String>,
    pub icon: Option<Vec<u8>>,
    pub zip_level: u32,
    /// Compress every file again, even ones that are already compressed.
    pub recompress: bool,
}

/// Called with the share done (0 to 1) and what is being worked on; returns false to stop.
pub type Progress<'a> = &'a (dyn Fn(f64, &str) -> bool + Sync);

/// A folder with its own signature.
struct Unit {
    folder: String,
    relpath: String,
    identifier: String,
    program: String,
}

struct Signer<'a> {
    identity: &'a SigningIdentity,
    team_id: &'a str,
    entitlements: &'a BTreeMap<&'a str, Entitlements>,
}

impl Signer<'_> {
    /// Parts without a profile of their own, such as frameworks, are signed for the app.
    fn request<'r>(
        &'r self, identifier: Option<&'r str>, file_name: &'r str, relpath: &str, info_plist: Option<Hashes>,
        code_resources: Option<Hashes>,
    ) -> SignRequest<'r> {
        SignRequest {
            identity: self.identity,
            team_id: self.team_id,
            entitlements: self.entitlements.get(relpath).unwrap_or(&self.entitlements[""]),
            identifier,
            file_name,
            info_plist,
            code_resources,
        }
    }
}

struct Packing<'a> {
    output: ArchiveWriter<BufWriter<File>>,
    hashes: BTreeMap<String, Hashes>,
    done: u64,
    total: u64,
    progress: Progress<'a>,
}

impl Packing<'_> {
    fn add(&mut self, path: &str, executable: bool, packed: &Packed, hashes: Option<Hashes>) -> io::Result<()> {
        self.output.file(path, executable, packed)?;
        if let Some(hashes) = hashes {
            self.hashes.insert(path.to_owned(), hashes);
        }
        Ok(())
    }

    fn advance(&mut self, work: u64, label: &str) -> Result<(), SignError> {
        self.done += work;
        let share = self.done as f64 / self.total.max(1) as f64;
        if (self.progress)(share.min(1.0), label) { Ok(()) } else { Err(SignError::Cancelled) }
    }
}

/// Sign the app and write the IPA to `output`. Returns how many bundles, frameworks and libraries were signed.
pub fn sign(mut job: SignJob, output: &Path, progress: Progress) -> Result<usize, SignError> {
    if let Some(icon) = job.icon.take() {
        replace_icon(&mut job.tree, &job.app.folder, icon)?;
    }
    let library_names: Vec<String> = job.add_libraries.iter().map(|(name, _)| name.clone()).collect();
    for (name, data) in std::mem::take(&mut job.add_libraries) {
        job.tree.write(&job.app.path(&name), data);
    }
    for library in &job.remove_libraries {
        if let Some(name) = library.strip_prefix("@executable_path/") {
            job.tree.remove_file(&job.app.path(name));
        }
    }
    for (relpath, profile) in &job.profiles {
        job.tree.write(&format!("{}/embedded.mobileprovision", job.app.path(relpath)), profile.data.to_vec());
    }
    let main_profile = job.profiles.get("").ok_or_else(|| "the app has no provisioning profile".to_owned())?;
    let team_id = main_profile.team_id.clone();
    let mut entitlements = BTreeMap::new();
    for (relpath, profile) in &job.profiles {
        entitlements.insert(relpath.as_str(), Entitlements::new(&with_group_first(profile, &job.primary_group))?);
    }

    let units = find_units(&job.tree, &job.app.folder);
    for unit in &units {
        job.tree.remove_folder(&format!("{}/_CodeSignature", unit.folder));
    }
    let job = &job;
    let tree = &job.tree;
    let unit_programs: BTreeSet<&str> = units.iter().map(|unit| unit.program.as_str()).collect();
    let (programs, others) = split_programs(tree, &job.app.folder, &unit_programs)?;

    let weigh = |files: &[(&String, &Node)]| files.iter().map(|(_, node)| tree.size(node)).sum::<u64>();
    let unit_bytes: u64 = units.iter().filter_map(|unit| tree.node(&unit.program)).map(|node| tree.size(node)).sum();
    let mut packing = Packing {
        output: ArchiveWriter::new(BufWriter::with_capacity(1 << 20, File::create(output)?)),
        hashes: BTreeMap::new(),
        done: 0,
        total: weigh(&others) + (weigh(&programs) + unit_bytes) * PROGRAM_WEIGHT,
        progress,
    };
    for folder in tree.folders() {
        packing.output.directory(folder)?;
    }
    pack_unchanged(job, &others, &mut packing)?;

    // Loose libraries: not the program of a bundle, so nothing seals them but the bundle around them.
    let signer = Signer { identity: job.identity, team_id: &team_id, entitlements: &entitlements };
    // Programs that can be signed as they stream by need little memory, so many go at once.
    let memory = |node: &Node| if can_stream(job, node) { STREAM_BYTES } else { tree.size(node) * 2 };
    for batch in crate::batches(&programs, |(_, node)| memory(node), BATCH_BYTES) {
        let signed: Vec<_> = largest_first(
            batch,
            |(_, node)| tree.size(node),
            |(path, node)| {
                let request = signer.request(None, file_name(path), "", None, None);
                sign_node(job, path, node, &request, &LibraryChanges::default())
            },
        )?;
        for ((path, node), (packed, hashes)) in batch.iter().zip(&signed) {
            packing.add(path, node.executable, packed, Some(*hashes))?;
        }
        packing.advance(weigh(batch) * PROGRAM_WEIGHT, file_name(batch[batch.len() - 1].0))?;
    }

    let depth = |unit: &Unit| unit.folder.matches('/').count();
    let program = |unit: &Unit| tree.node(&unit.program).expect("units have a program");
    for level in units.chunk_by(|a, b| depth(a) == depth(b)) {
        for batch in crate::batches(level, |unit| memory(program(unit)), BATCH_BYTES) {
            let hashes = &packing.hashes;
            let signed: Vec<_> = largest_first(
                batch,
                |unit| tree.size(program(unit)),
                |unit| {
                    let resources = code_resources(unit, hashes);
                    let seal = Hashes::of(&resources);
                    let info = hashes.get(&format!("{}/Info.plist", unit.folder)).copied();
                    let name = file_name(&unit.program);
                    let request = signer.request(Some(&unit.identifier), name, &unit.relpath, info, Some(seal));
                    let changes = library_changes(job, unit, &library_names);
                    let signed = sign_node(job, &unit.program, program(unit), &request, &changes)?;
                    Ok(((Packed::compress(resources, job.zip_level), seal), signed))
                },
            )?;
            for (unit, ((resources, seal), (packed, hashes))) in batch.iter().zip(&signed) {
                let folder = format!("{}/_CodeSignature", unit.folder);
                packing.output.directory(&folder)?;
                packing.add(&format!("{folder}/CodeResources"), false, resources, Some(*seal))?;
                packing.add(&unit.program, true, packed, Some(*hashes))?;
            }
            let bytes = batch.iter().map(|unit| tree.size(program(unit))).sum::<u64>();
            packing.advance(bytes * PROGRAM_WEIGHT, file_name(&batch[0].folder))?;
        }
    }
    packing.output.finish()?.into_inner().map_err(|error| error.into_error())?.sync_all()?;
    Ok(units.len() + programs.len())
}

/// The profile's entitlements, with the shared app group moved to the front.
///
/// Apple lists a profile's groups in any order, but tweaks such as zxPluginsInject redirect all shared
/// data to the first one, so it has to be the same everywhere.
fn with_group_first(profile: &ProfileInfo, group: &str) -> Dictionary {
    let mut entitlements = profile.entitlements.clone();
    if let Some(Value::Array(groups)) = entitlements.get_mut(APP_GROUPS)
        && let Some(position) = groups.iter().position(|item| item.as_string() == Some(group))
    {
        groups[..=position].rotate_right(1);
    }
    entitlements
}

/// Every folder with its own signature, innermost first. The app itself is last.
fn find_units(tree: &Tree, app: &str) -> Vec<Unit> {
    let prefix = format!("{app}/");
    let mut units: Vec<Unit> = tree
        .folders()
        .filter(|folder| *folder == app || folder.starts_with(&prefix))
        .filter(|folder| SIGNED_FOLDERS.iter().any(|ending| folder.ends_with(ending)))
        .filter_map(|folder| {
            let info = read_info(tree, folder).ok()?;
            let identifier = plists::text(&info, &["CFBundleIdentifier"]);
            let program = format!("{folder}/{}", plists::text(&info, &["CFBundleExecutable"]));
            let head = tree.head(tree.node(&program)?, 8).ok()?;
            let relpath = folder.strip_prefix(&prefix).unwrap_or_default().to_owned();
            (!identifier.is_empty() && macho::looks_like_program(&head)).then(|| Unit {
                folder: folder.clone(),
                relpath,
                identifier,
                program,
            })
        })
        .collect();
    units.sort_by_key(|unit| std::cmp::Reverse(unit.folder.matches('/').count()));
    units
}

type Files<'a> = Vec<(&'a String, &'a Node)>;

/// Loose programs of the app that need a signature, and all files that do not.
fn split_programs<'a>(tree: &'a Tree, app: &str, skip: &BTreeSet<&str>) -> io::Result<(Files<'a>, Files<'a>)> {
    let prefix = format!("{app}/");
    let files: Files = tree.files().filter(|(path, _)| !skip.contains(path.as_str())).collect();
    let is_program: Vec<bool> = files
        .par_iter()
        .map(|(path, node)| {
            if !path.starts_with(&prefix) || path.contains(".dSYM") || path.contains("_WatchKitStub") {
                return Ok(false);
            }
            let head = tree.head(node, 8)?;
            if !macho::looks_like_program(&head) {
                return Ok(false);
            }
            // Java classes start like universal programs; only a file that really holds some is signed.
            Ok(!macho::slices(&head).is_empty()
                || !macho::slices(&tree.contents(node, limits::PROGRAM_BYTES)?).is_empty())
        })
        .collect::<io::Result<_>>()?;
    let (mut programs, mut others) = (Vec::new(), Vec::new());
    for (file, is_program) in files.into_iter().zip(is_program) {
        if is_program { programs.push(file) } else { others.push(file) }
    }
    Ok((programs, others))
}

/// Hash and pack everything that is not a program.
fn pack_unchanged(job: &SignJob, files: &Files, packing: &mut Packing) -> Result<(), SignError> {
    let tree = &job.tree;
    let app = format!("{}/", job.app.folder);
    let keeps_form = |node: &Node| {
        tree.entry(node).is_some_and(|entry| {
            let compressed = entry.method == DEFLATED || job.zip_level == 0;
            (compressed && !job.recompress) || entry.size > LARGEST_RECOMPRESSED
        })
    };
    // Files that keep their form are streamed, so only the others count towards memory.
    let in_memory = |(_, node): &(&String, &Node)| if keeps_form(node) { 1 << 18 } else { tree.size(node) };
    for batch in crate::batches(files, in_memory, BATCH_BYTES) {
        let packed: Vec<(Packed, Option<Hashes>)> = batch
            .par_iter()
            .map(|(path, node)| {
                let sealed = path.starts_with(&app);
                match tree.entry(node) {
                    Some(entry) if keeps_form(node) => {
                        let hashes = if sealed { Some(hash_stream(tree, node)?) } else { None };
                        Ok((Packed::copy(tree.archive(), entry)?, hashes))
                    }
                    _ => {
                        let data = tree.contents(node, LARGEST_RECOMPRESSED)?;
                        let hashes = sealed.then(|| Hashes::of(&data));
                        Ok((Packed::compress(data, job.zip_level), hashes))
                    }
                }
            })
            .collect::<io::Result<_>>()?;
        for ((path, node), (contents, hashes)) in batch.iter().zip(&packed) {
            packing.add(path, node.executable, contents, *hashes)?;
        }
        packing.advance(batch.iter().map(|(_, node)| tree.size(node)).sum(), "Resources")?;
    }
    Ok(())
}

fn hash_stream(tree: &Tree, node: &Node) -> io::Result<Hashes> {
    let mut hasher = Hasher::new();
    tree.stream(node, |piece| {
        hasher.update(piece);
        Ok(())
    })?;
    Ok(hasher.finish())
}

/// Work on all items at once, starting with the largest so none is left alone at the end.
/// Results come back in the order of the items.
fn largest_first<T: Sync, R: Send>(
    items: &[T], size: impl Fn(&T) -> u64, work: impl Fn(&T) -> Result<R, SignError> + Sync,
) -> Result<Vec<R>, SignError> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&index| std::cmp::Reverse(size(&items[index])));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<R>>> = items.iter().map(|_| std::sync::Mutex::new(None)).collect();
    let run = |_| -> Result<(), SignError> {
        while let Some(&index) = order.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            *results[index].lock().unwrap() = Some(work(&items[index])?);
        }
        Ok(())
    };
    (0..rayon::current_num_threads()).into_par_iter().with_max_len(1).try_for_each(run)?;
    Ok(results.into_iter().map(|result| result.into_inner().unwrap().expect("every item was worked on")).collect())
}

/// Whether a program can be signed while it is unpacked, keeping its compressed form.
fn can_stream(job: &SignJob, node: &Node) -> bool {
    !job.recompress && job.zip_level > 0 && job.tree.entry(node).is_some_and(|entry| entry.method == DEFLATED)
}

fn sign_node<'t>(
    job: &'t SignJob, path: &str, node: &Node, request: &SignRequest, changes: &LibraryChanges,
) -> Result<(Packed<'t>, Hashes), SignError> {
    let failed = |error: String| SignError::Failed(format!("{}: {error}", file_name(path)));
    if can_stream(job, node)
        && let Some(signed) = sign_stream(job, node, request, changes).map_err(failed)?
    {
        return Ok(signed);
    }
    let data = job.tree.contents(node, limits::PROGRAM_BYTES)?.into_owned();
    let signed = codesign::sign_program(data, request, changes).map_err(failed)?;
    let hashes = Hashes::of(&signed);
    Ok((Packed::compress(signed, job.zip_level), hashes))
}

/// Sign a program piece by piece and reuse its compressed blocks between the header and the signature.
/// Returns None when the program needs to be in memory as a whole.
fn sign_stream<'t>(
    job: &'t SignJob, node: &Node, request: &SignRequest, changes: &LibraryChanges,
) -> Result<Option<(Packed<'t>, Hashes)>, String> {
    let text = |error: io::Error| error.to_string();
    let archive = job.tree.archive();
    let entry = job.tree.entry(node).expect("only archived files are streamed");
    if entry.size > limits::PROGRAM_BYTES {
        return Err("the program is too large".into());
    }
    let mut head = archive.head(entry, HEAD_BYTES).map_err(text)?;
    if macho::slices(&head) != [0..head.len()] {
        return Ok(None); // several programs in one file
    }
    let Some(layout) = Layout::plan(&mut head, entry.size as usize, request, changes)? else { return Ok(None) };
    let code_length = layout.code_length as u64;

    let raw = archive.raw(entry).map_err(text)?;
    let mut reader = BlockReader::new(raw).map_err(text)?;
    let mut buffer = vec![0; STREAM_BUFFER];
    let (mut old_crc, mut new_crc) = (crc32fast::Hasher::new(), crc32fast::Hasher::new());
    let mut hasher = Hasher::new();
    let mut pages = PageHasher::with_capacity(layout.code_length);
    let mut reused: Option<(Boundary, Boundary)> = None;
    // What has to be compressed again: everything up to the first reused block, then what follows the last.
    let (mut start, mut end) = (Vec::new(), Vec::new());
    while !reader.finished {
        let at = reader.unpacked;
        let (count, boundary) = reader.read(&mut buffer).map_err(text)?;
        if reader.unpacked > entry.size {
            return Err("the program is larger than it claims".into());
        }
        let piece = &mut buffer[..count];
        old_crc.update(piece);
        if at < layout.changed as u64 {
            let at = at as usize;
            let changed = count.min(layout.changed - at);
            piece[..changed].copy_from_slice(&head[at..at + changed]);
        }
        let piece = &piece[..count.min(code_length.saturating_sub(at) as usize)];
        new_crc.update(piece);
        hasher.update(piece);
        pages.update(piece);
        if reused.is_none() {
            start.extend_from_slice(piece)
        } else {
            end.extend_from_slice(piece)
        }
        if start.len().max(end.len()) as u64 > STREAM_BYTES {
            return Ok(None); // one enormous block; there is nothing to reuse
        }
        if let Some(boundary) = boundary.filter(|boundary| boundary.unpacked <= code_length) {
            match &mut reused {
                None if boundary.unpacked >= (layout.changed + splice::WINDOW) as u64 => {
                    reused = Some((boundary, boundary));
                }
                None => {}
                Some((_, last)) => {
                    *last = boundary;
                    end.clear();
                }
            }
        }
    }
    if reader.unpacked != entry.size || old_crc.finalize() != entry.crc {
        return Err("the program is damaged".into());
    }

    let mut rest = vec![0; code_length.saturating_sub(entry.size) as usize]; // padding
    pages.update(&rest);
    rest.extend(layout.signature(request, &pages.finish())?);
    new_crc.update(&rest);
    hasher.update(&rest);
    let level = job.zip_level;
    let parts = match reused {
        None => {
            start.extend(rest);
            vec![deflate_piece(&start, level, true).into()]
        }
        Some((from, to)) => {
            end.extend(rest);
            let (front, middle, behind) = splice::reuse(raw, from, to);
            vec![
                deflate_piece(&start, level, false).into(),
                front.into(),
                middle.into(),
                behind.into(),
                deflate_piece(&end, level, true).into(),
            ]
        }
    };
    let size = code_length + layout.room as u64;
    Ok(Some((Packed::from_parts(parts, size, new_crc.finalize()), hasher.finish())))
}

/// Tweak libraries sit next to the app's program. Extensions run on their own, so they reach them by
/// a path that leads back up to the app.
fn library_changes(job: &SignJob, unit: &Unit, names: &[String]) -> LibraryChanges {
    let kind = job.app.bundles.iter().find(|bundle| bundle.relpath == unit.relpath).map(|bundle| bundle.kind);
    let up = match kind {
        Some(BundleKind::App) => String::new(),
        Some(BundleKind::Extension) if job.add_to_extensions => "../".repeat(unit.relpath.matches('/').count() + 1),
        _ => return LibraryChanges::default(),
    };
    let qualified = |name: &String| if name.contains('/') { name.clone() } else { format!("@executable_path/{name}") };
    let remove =
        if unit.relpath.is_empty() { job.remove_libraries.iter().map(qualified).collect() } else { Vec::new() };
    LibraryChanges { add: names.iter().map(|name| format!("@executable_path/{up}{name}")).collect(), remove }
}

/// The seal of a bundle: the hash of every file in it except its own program and this list itself.
fn code_resources(unit: &Unit, hashes: &BTreeMap<String, Hashes>) -> Vec<u8> {
    let (start, end) = (format!("{}/", unit.folder), format!("{}0", unit.folder));
    let (mut files, mut files2) = (Dictionary::new(), Dictionary::new());
    for (path, hash) in hashes.range(start.clone()..end) {
        let name = &path[start.len()..];
        if *path == unit.program || name.ends_with(".lproj/locversion.plist") {
            continue;
        }
        let localized = name.contains(".lproj/");
        let sha1 = Value::Data(hash.sha1.to_vec());
        let entry =
            if localized { dictionary([("hash", sha1.clone()), ("optional", true.into())]) } else { sha1.clone() };
        files.insert(name.to_owned(), entry);
        if !matches!(name, "Info.plist" | "PkgInfo") && !name.ends_with(".DS_Store") {
            let mut entry = Dictionary::new();
            entry.insert("hash".into(), sha1);
            entry.insert("hash2".into(), Value::Data(hash.sha256.to_vec()));
            if localized {
                entry.insert("optional".into(), true.into());
            }
            files2.insert(name.to_owned(), entry.into());
        }
    }
    let weight = |value: f64| ("weight", Value::Real(value));
    let (omit, optional) = (("omit", Value::Boolean(true)), ("optional", Value::Boolean(true)));
    let rules = [
        ("^.*", true.into()),
        ("^.*\\.lproj/", dictionary([optional.clone(), weight(1000.0)])),
        ("^.*\\.lproj/locversion.plist$", dictionary([omit.clone(), weight(1100.0)])),
        ("^Base\\.lproj/", dictionary([weight(1010.0)])),
        ("^version.plist$", true.into()),
    ];
    let rules2 = [
        (".*\\.dSYM($|/)", dictionary([weight(11.0)])),
        ("^(.*/)?\\.DS_Store$", dictionary([omit.clone(), weight(2000.0)])),
        ("^.*", true.into()),
        ("^.*\\.lproj/", dictionary([optional, weight(1000.0)])),
        ("^.*\\.lproj/locversion.plist$", dictionary([omit.clone(), weight(1100.0)])),
        ("^Base\\.lproj/", dictionary([weight(1010.0)])),
        ("^Info\\.plist$", dictionary([omit.clone(), weight(20.0)])),
        ("^PkgInfo$", dictionary([omit, weight(20.0)])),
        ("^embedded\\.provisionprofile$", dictionary([weight(20.0)])),
        ("^version\\.plist$", dictionary([weight(20.0)])),
    ];
    plists::to_xml(&dictionary([
        ("files", files.into()),
        ("files2", files2.into()),
        ("rules", dictionary(rules)),
        ("rules2", dictionary(rules2)),
    ]))
}

fn dictionary<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Dictionary(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

/// Put the user's picture in place of every declared icon file.
fn replace_icon(tree: &mut Tree, app: &str, icon: Vec<u8>) -> Result<(), String> {
    let mut info = read_info(tree, app)?;
    // iOS prefers the icon in Assets.car when it is named, so the name has to go.
    for key in ["CFBundleIcons", "CFBundleIcons~ipad"] {
        let primary = info
            .get_mut(key)
            .and_then(Value::as_dictionary_mut)
            .and_then(|icons| icons.get_mut("CFBundlePrimaryIcon"))
            .and_then(Value::as_dictionary_mut);
        if let Some(primary) = primary {
            primary.remove("CFBundleIconName");
        }
    }
    let mut names = icon_names(&info);
    if names.is_empty() {
        let files = Value::Array(vec!["AppIcon60x60".into()]);
        let icons = dictionary([("CFBundlePrimaryIcon", dictionary([("CFBundleIconFiles", files)]))]);
        info.insert("CFBundleIcons".into(), icons.clone());
        info.insert("CFBundleIcons~ipad".into(), icons);
        names.push("AppIcon60x60".into());
    }
    let is_icon = |name: &str| name.ends_with(".png") && names.iter().any(|prefix| name.starts_with(prefix.as_str()));
    let mut paths: Vec<String> =
        tree.directly_in(app).filter(|(name, _)| is_icon(name)).map(|(_, path)| path.clone()).collect();
    if paths.is_empty() {
        paths.push(format!("{app}/{}@2x.png", names[0]));
    }
    paths.iter().for_each(|path| tree.write(path, icon.clone()));
    let path = format!("{app}/Info.plist");
    let original = tree.read(&path, limits::PLIST_BYTES).map_err(|error| error.to_string())?.into_owned();
    tree.write(&path, plists::write_like(&original, &info));
    Ok(())
}
