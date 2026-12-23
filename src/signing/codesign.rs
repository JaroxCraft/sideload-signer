//! Writing a code signature into a program.
//!
//! A signature is a list of parts at the end of the program: a SHA-256 hash of every 4 KB page, the
//! entitlements in two formats, a rule describing who may replace the program, and a certificate-backed
//! signature over the hashes. The layout matches zsign's, which has proven itself on devices.

use std::sync::LazyLock;

use plist::{Dictionary, Value};
use rayon::prelude::*;
use sha2::{Digest, Sha256};

use crate::apple::der;
use crate::apple::identity::SigningIdentity;
use crate::hashing::{Hashes, PAGE, PageHasher};
use crate::ipa::macho::{self, Header, LC_CODE_SIGNATURE, LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, u32_le, u64_le};
use crate::ipa::plists;

const PAGES_PER_TASK: usize = 256;
const SEGMENT_ALIGNMENT: u64 = 16384;
const MAIN_BINARY: u64 = 1;
const ALLOW_UNSIGNED: u64 = 0x10;

/// The entitlements of one provisioning profile in the two forms a signature carries.
pub struct Entitlements {
    xml: Vec<u8>,
    der: Vec<u8>,
    debuggable: bool,
}

impl Entitlements {
    /// Libraries carry an empty list.
    fn none() -> &'static Entitlements {
        static NONE: LazyLock<Entitlements> = LazyLock::new(|| Entitlements {
            xml: blob(0xfade_7171, &plists::to_xml(&Dictionary::new().into())),
            der: Vec::new(),
            debuggable: false,
        });
        &NONE
    }

    pub fn new(entitlements: &Dictionary) -> Result<Entitlements, String> {
        let value = Value::Dictionary(entitlements.clone());
        let body = [der::tlv(der::INTEGER, &[1]), encode_entitlement(&value)?].concat();
        Ok(Entitlements {
            xml: blob(0xfade_7171, &plists::to_xml(&value)),
            der: blob(0xfade_7172, &der::tlv(0x70, &body)),
            debuggable: entitlements.get("get-task-allow").and_then(Value::as_boolean) == Some(true),
        })
    }
}

fn encode_entitlement(value: &Value) -> Result<Vec<u8>, String> {
    Ok(match value {
        Value::Boolean(on) => der::tlv(1, &[if *on { 0xff } else { 0 }]),
        Value::Integer(number) => {
            let number = number.as_signed().ok_or("an entitlement number is too large")?;
            let bytes = number.to_be_bytes();
            // Drop leading bytes that only repeat the sign.
            let extra = bytes
                .windows(2)
                .take_while(|pair| (pair[0] == 0 && pair[1] < 0x80) || (pair[0] == 0xff && pair[1] >= 0x80));
            der::tlv(der::INTEGER, &bytes[extra.count()..])
        }
        Value::String(text) => der::tlv(der::UTF8_STRING, text.as_bytes()),
        Value::Array(items) => {
            let items: Result<Vec<_>, _> = items.iter().map(encode_entitlement).collect();
            der::tlv(der::SEQUENCE, &items?.concat())
        }
        Value::Dictionary(dictionary) => {
            let mut entries: Vec<(&String, &Value)> = dictionary.iter().collect();
            entries.sort_by_key(|(key, _)| *key);
            let entries: Result<Vec<_>, String> = entries
                .into_iter()
                .map(|(key, value)| {
                    Ok(der::sequence(&[&der::tlv(der::UTF8_STRING, key.as_bytes()), &encode_entitlement(value)?]))
                })
                .collect();
            der::tlv(0xb0, &entries?.concat())
        }
        _ => return Err("the profile has an entitlement of an unsupported type".into()),
    })
}

/// What a signature says about the program it belongs to.
pub struct SignRequest<'a> {
    pub identity: &'a SigningIdentity,
    pub team_id: &'a str,
    pub entitlements: &'a Entitlements,
    /// The bundle ID. A loose library names its own, or goes by its file name.
    pub identifier: Option<&'a str>,
    pub file_name: &'a str,
    pub info_plist: Option<Hashes>,
    pub code_resources: Option<Hashes>,
}

/// Libraries to add to and remove from a program's load commands.
#[derive(Default)]
pub struct LibraryChanges {
    pub add: Vec<String>,
    pub remove: Vec<String>,
}

impl LibraryChanges {
    pub fn is_empty(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty()
    }
}

fn blob(magic: u32, content: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(content.len() + 8);
    output.extend(magic.to_be_bytes());
    output.extend((content.len() as u32 + 8).to_be_bytes());
    output.extend(content);
    output
}

fn put_u32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(data: &mut [u8], at: usize, value: u64) {
    data[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

const NOT_A_PROGRAM: &str = "not a readable Mach-O program";

/// Sign every slice of a program and return the finished file.
pub fn sign_program(mut data: Vec<u8>, request: &SignRequest, changes: &LibraryChanges) -> Result<Vec<u8>, String> {
    let slices = macho::slices(&data);
    match slices.as_slice() {
        [] => Err(NOT_A_PROGRAM.into()),
        [only] if only.start == 0 => {
            sign_slice(&mut data, request, changes)?;
            Ok(data)
        }
        _ => {
            // (processor type and variant, signed slice)
            let mut parts = Vec::with_capacity(slices.len());
            for range in slices {
                let mut slice = data[range].to_vec();
                let processor = (u32_le(&slice, 4).ok_or(NOT_A_PROGRAM)?, u32_le(&slice, 8).ok_or(NOT_A_PROGRAM)?);
                sign_slice(&mut slice, request, changes)?;
                parts.push((processor, slice));
            }
            drop(data);
            join_slices(parts)
        }
    }
}

fn join_slices(parts: Vec<((u32, u32), Vec<u8>)>) -> Result<Vec<u8>, String> {
    let align = |offset: usize| offset.next_multiple_of(SEGMENT_ALIGNMENT as usize);
    let mut header = 0xcafe_babe_u32.to_be_bytes().to_vec();
    header.extend((parts.len() as u32).to_be_bytes());
    let mut offset = align(8 + parts.len() * 20);
    for ((kind, variant), slice) in &parts {
        for number in [*kind, *variant, offset as u32, slice.len() as u32, SEGMENT_ALIGNMENT.trailing_zeros()] {
            header.extend(number.to_be_bytes());
        }
        offset = align(offset + slice.len());
    }
    if offset > u32::MAX as usize {
        return Err("the program is too large".into());
    }
    let mut output = header;
    for (_, slice) in parts {
        output.resize(align(output.len()), 0);
        output.extend(slice);
    }
    Ok(output)
}

fn sign_slice(slice: &mut Vec<u8>, request: &SignRequest, changes: &LibraryChanges) -> Result<(), String> {
    let total = slice.len();
    let layout = Layout::plan(slice, total, request, changes)?.expect("the whole program is there");
    slice.resize(layout.code_length, 0);
    let pages = hash_pages(slice);
    let signature = layout.signature(request, &pages)?;
    slice.extend(signature);
    Ok(())
}

/// Everything about a program's signature that is known before its pages are hashed.
///
/// Planning only needs the start of the program, so large programs can be signed as they stream by.
pub struct Layout {
    /// Where the program's content ends and its signature starts.
    pub code_length: usize,
    /// Bytes from the start of the program that signing may have changed.
    pub changed: usize,
    /// Size of the signature including its padding.
    pub room: usize,
    identifier: String,
    requirements: Vec<u8>,
    slots: SpecialSlots,
    is_executable: bool,
    text_size: u64,
    flags: u64,
}

impl Layout {
    /// Apply all changes to `head`, the start of a program of `total` bytes, and plan its signature.
    /// Returns None when more of the program is needed for that.
    pub fn plan(
        head: &mut [u8], total: usize, request: &SignRequest, changes: &LibraryChanges,
    ) -> Result<Option<Layout>, String> {
        let before = Header::read(head).ok_or(NOT_A_PROGRAM)?.commands_end();
        if before > head.len() {
            return if head.len() < total { Ok(None) } else { Err(NOT_A_PROGRAM.into()) };
        }
        remove_libraries(head, &changes.remove)?;
        for library in &changes.add {
            add_library(head, library)?;
        }
        let (header, commands) = macho::commands(head).ok_or(NOT_A_PROGRAM)?;
        let old_signature = commands.iter().find(|command| command.kind == LC_CODE_SIGNATURE && command.size >= 16);
        let code_length = match old_signature {
            Some(command) => u32_le(head, command.at + 8).ok_or(NOT_A_PROGRAM)? as usize,
            None => total.next_multiple_of(16),
        };
        if code_length < header.commands_end() || (old_signature.is_some() && code_length > total) {
            return Err(NOT_A_PROGRAM.into());
        }

        let mut embedded = None;
        if request.info_plist.is_none() || request.identifier.is_none() {
            match embedded_info_plist(head, total, &header) {
                Some(range) if range.end > head.len() => return Ok(None),
                Some(range) => embedded = Some(&head[range]),
                None => {}
            }
        }
        let own_name = || {
            let info = plists::parse_dictionary(embedded?).ok()?;
            Some(plists::text(&info, &["CFBundleIdentifier"])).filter(|id| !id.is_empty())
        };
        let identifier = match request.identifier {
            Some(identifier) => identifier.to_owned(),
            None => own_name().unwrap_or_else(|| request.file_name.to_owned()),
        };
        let is_executable = header.file_type == macho::EXECUTABLE;
        let entitlements = if is_executable { request.entitlements } else { Entitlements::none() };
        let requirements = requirements(&identifier, &request.identity.common_name);
        let slots = SpecialSlots {
            info_plist: request.info_plist.or(embedded.map(Hashes::of)),
            requirements: Hashes::of(&requirements),
            code_resources: request.code_resources,
            entitlements: Hashes::of(&entitlements.xml),
            der_entitlements: is_executable.then(|| Hashes::of(&entitlements.der)),
        };

        // The size of the signature is part of what gets hashed, so it has to be fixed beforehand.
        let names = identifier.len() + request.team_id.len() + 2;
        let directory = 88 + names + (code_length.div_ceil(PAGE) + 7) * 32;
        let fixed = 12 + 5 * 8 + requirements.len() + entitlements.xml.len() + entitlements.der.len();
        let room = (fixed + directory + request.identity.signature_size_limit()).next_multiple_of(16);
        if code_length + room > u32::MAX as usize {
            return Err("the program is too large".into());
        }
        reserve_signature_space(head, code_length, room)?;
        let after = Header::read(head).ok_or(NOT_A_PROGRAM)?.commands_end();
        Ok(Some(Layout {
            code_length,
            changed: before.max(after),
            room,
            identifier,
            requirements,
            slots,
            is_executable,
            text_size: segment(head, b"__TEXT").map_or(0, |segment| segment.memory_size),
            flags: if is_executable { MAIN_BINARY } else { 0 }
                | if entitlements.debuggable { ALLOW_UNSIGNED } else { 0 },
        }))
    }

    /// The finished signature, padded to the planned size.
    pub fn signature(&self, request: &SignRequest, pages: &[u8]) -> Result<Vec<u8>, String> {
        let entitlements = if self.is_executable { request.entitlements } else { Entitlements::none() };
        let directory = self.directory(request.team_id, pages);
        let hash: [u8; 32] = Sha256::digest(&directory).into();
        let mut hashes = Dictionary::new();
        hashes.insert("cdhashes".into(), Value::Array(vec![Value::Data(hash[..20].to_vec())]));
        let cms = request.identity.sign_code(&directory, &plists::to_xml(&hashes.into()), &hash)?;
        let cms = blob(0xfade_0b01, &cms);

        let mut parts: Vec<(u32, &[u8])> = vec![(0, &directory), (2, &self.requirements), (5, &entitlements.xml)];
        if self.is_executable {
            parts.push((7, &entitlements.der));
        }
        parts.push((0x10000, &cms));
        let mut offset = 12 + parts.len() * 8;
        let length = offset + parts.iter().map(|(_, part)| part.len()).sum::<usize>();
        if length > self.room {
            return Err("the signature does not fit the space reserved for it".into());
        }
        let mut output = Vec::with_capacity(self.room);
        for number in [0xfade_0cc0, length as u32, parts.len() as u32] {
            output.extend(number.to_be_bytes());
        }
        for (kind, part) in &parts {
            output.extend(kind.to_be_bytes());
            output.extend((offset as u32).to_be_bytes());
            offset += part.len();
        }
        parts.iter().for_each(|(_, part)| output.extend(*part));
        output.resize(self.room, 0);
        Ok(output)
    }
}

struct Segment {
    at: usize,
    memory_size: u64,
}

/// Find a segment, one of the big areas a program consists of, by name.
fn segment(slice: &[u8], name: &[u8]) -> Option<Segment> {
    let (header, commands) = macho::commands(slice)?;
    let (kind, smallest) = if header.is_64 { (macho::LC_SEGMENT_64, 72) } else { (macho::LC_SEGMENT, 56) };
    let found = commands.iter().find(|command| {
        let stored = &slice[command.at + 8..(command.at + 24).min(slice.len())];
        command.kind == kind
            && command.size >= smallest
            && stored.starts_with(name)
            && stored.get(name.len()) == Some(&0)
    })?;
    let memory_size = if header.is_64 { u64_le(slice, found.at + 32)? } else { u32_le(slice, found.at + 28)? as u64 };
    Some(Segment { at: found.at, memory_size })
}

/// The sections of `__TEXT` as (name, offset in the file, size).
fn text_sections(slice: &[u8], header: &Header) -> Vec<(Vec<u8>, usize, usize)> {
    let Some(text) = segment(slice, b"__TEXT") else { return Vec::new() };
    let command_size = u32_le(slice, text.at + 4).unwrap_or(0) as usize;
    let (count_at, first, step) = if header.is_64 { (64, 72, 80) } else { (48, 56, 68) };
    let count = u32_le(slice, text.at + count_at).unwrap_or(0) as usize;
    (0..count.min(command_size.saturating_sub(first) / step))
        .filter_map(|index| {
            let at = text.at + first + index * step;
            let name = slice.get(at..at + 16)?.split(|&byte| byte == 0).next()?.to_vec();
            let (offset, size) = if header.is_64 {
                (u32_le(slice, at + 48)? as usize, usize::try_from(u64_le(slice, at + 40)?).ok()?)
            } else {
                (u32_le(slice, at + 40)? as usize, u32_le(slice, at + 36)? as usize)
            };
            Some((name, offset, size))
        })
        .collect()
}

/// Loose programs can carry their Info.plist inside.
fn embedded_info_plist(slice: &[u8], total: usize, header: &Header) -> Option<std::ops::Range<usize>> {
    let (_, offset, size) = text_sections(slice, header).into_iter().find(|(name, ..)| name == b"__info_plist")?;
    let end = offset.checked_add(size)?;
    (size > 0 && end <= total).then_some(offset..end)
}

/// Bytes between the last load command and the first content.
fn free_space(slice: &[u8], header: &Header) -> usize {
    let end = header.commands_end().min(slice.len());
    let first =
        text_sections(slice, header).into_iter().map(|(_, offset, _)| offset).filter(|&offset| offset > 0).min();
    match first {
        Some(first) => first.min(slice.len()).saturating_sub(end),
        // A few programs do not say where their content starts; unused space is filled with zeros.
        None => slice[end..].iter().take(PAGE).take_while(|&&byte| byte == 0).count(),
    }
}

fn append_command(slice: &mut [u8], command: &[u8]) -> Result<(), String> {
    let header = Header::read(slice).ok_or(NOT_A_PROGRAM)?;
    if free_space(slice, &header) < command.len() {
        return Err("there is no room left in the program's header".into());
    }
    let end = header.commands_end();
    slice[end..end + command.len()].copy_from_slice(command);
    put_u32(slice, 16, header.commands + 1);
    put_u32(slice, 20, header.commands_size + command.len() as u32);
    Ok(())
}

fn add_library(slice: &mut [u8], path: &str) -> Result<(), String> {
    let (_, commands) = macho::commands(slice).ok_or(NOT_A_PROGRAM)?;
    let existing = commands.iter().find(|command| {
        matches!(command.kind, LC_LOAD_DYLIB | LC_LOAD_WEAK_DYLIB) && command.library(slice).as_deref() == Some(path)
    });
    if let Some(command) = existing {
        put_u32(slice, command.at, LC_LOAD_DYLIB);
        return Ok(());
    }
    let size = (24 + path.len() + 1).next_multiple_of(8);
    let mut command = Vec::with_capacity(size);
    for number in [LC_LOAD_DYLIB, size as u32, 24, 2, 0, 0] {
        command.extend(number.to_le_bytes());
    }
    command.extend(path.as_bytes());
    command.resize(size, 0);
    append_command(slice, &command)
}

fn remove_libraries(slice: &mut [u8], paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let (header, commands) = macho::commands(slice).ok_or(NOT_A_PROGRAM)?;
    let unwanted = |command: &&macho::Command| {
        let named = command.library(slice).is_some_and(|name| paths.contains(&name));
        !(matches!(command.kind, LC_LOAD_DYLIB | LC_LOAD_WEAK_DYLIB) && named)
    };
    let kept: Vec<&macho::Command> = commands.iter().filter(unwanted).collect();
    let list: Vec<u8> = kept.iter().flat_map(|command| slice[command.at..command.at + command.size].to_vec()).collect();
    let (count, start) = (kept.len() as u32, header.size());
    slice[start..header.commands_end()].fill(0);
    slice[start..start + list.len()].copy_from_slice(&list);
    put_u32(slice, 16, count);
    put_u32(slice, 20, list.len() as u32);
    Ok(())
}

/// Point the program at its new signature and make room for it in the last segment.
fn reserve_signature_space(slice: &mut [u8], code_length: usize, room: usize) -> Result<(), String> {
    let (header, commands) = macho::commands(slice).ok_or(NOT_A_PROGRAM)?;
    match commands.iter().find(|command| command.kind == LC_CODE_SIGNATURE && command.size >= 16) {
        Some(command) => {
            put_u32(slice, command.at + 8, code_length as u32);
            put_u32(slice, command.at + 12, room as u32);
        }
        None => {
            let numbers = [LC_CODE_SIGNATURE, 16, code_length as u32, room as u32];
            append_command(slice, &numbers.map(u32::to_le_bytes).concat())?;
        }
    }
    let Some(segment) = segment(slice, b"__LINKEDIT") else {
        return Err("the program has no __LINKEDIT segment".into());
    };
    let start =
        if header.is_64 { u64_le(slice, segment.at + 40) } else { u32_le(slice, segment.at + 32).map(u64::from) };
    let end = (code_length + room) as u64;
    let file_size = start.and_then(|start| end.checked_sub(start)).ok_or(NOT_A_PROGRAM)?;
    let memory_size = file_size.next_multiple_of(SEGMENT_ALIGNMENT);
    if header.is_64 {
        put_u64(slice, segment.at + 32, memory_size);
        put_u64(slice, segment.at + 48, file_size);
    } else {
        put_u32(slice, segment.at + 28, memory_size as u32);
        put_u32(slice, segment.at + 36, file_size as u32);
    }
    Ok(())
}

/// The hash of every page, computed on all cores.
fn hash_pages(code: &[u8]) -> Vec<u8> {
    let hash = |pages: &[u8]| {
        let mut hasher = PageHasher::with_capacity(pages.len());
        hasher.update(pages);
        hasher.finish()
    };
    code.par_chunks(PAGE * PAGES_PER_TASK).map(hash).collect::<Vec<_>>().concat()
}

struct SpecialSlots {
    info_plist: Option<Hashes>,
    requirements: Hashes,
    code_resources: Option<Hashes>,
    entitlements: Hashes,
    der_entitlements: Option<Hashes>,
}

impl Layout {
    /// The list of hashes the certificate signs.
    fn directory(&self, team_id: &str, pages: &[u8]) -> Vec<u8> {
        let (slots, identifier) = (&self.slots, &self.identifier);
        const HEADER: usize = 88;
        const HASH: usize = 32;
        let hash = |hashes: Option<Hashes>| hashes.map_or([0; HASH], |hashes| hashes.sha256);
        // Stored from the highest slot number down to 1, right in front of the page hashes.
        let mut special = Vec::new();
        if slots.der_entitlements.is_some() {
            special.push(hash(slots.der_entitlements)); // 7
            special.push(hash(None)); // 6
        }
        special.extend([
            hash(Some(slots.entitlements)), // 5
            hash(None),                     // 4
            hash(slots.code_resources),     // 3
            hash(Some(slots.requirements)), // 2
            hash(slots.info_plist),         // 1
        ]);
        let identifier_at = HEADER;
        let team_at = identifier_at + identifier.len() + 1;
        let pages_at = team_at + team_id.len() + 1 + special.len() * HASH;
        let mut output = Vec::with_capacity(pages_at + pages.len());
        let numbers = [
            0xfade_0c02,
            (pages_at + pages.len()) as u32,
            0x20400, // version with the executable segment fields
            0,       // flags
            pages_at as u32,
            identifier_at as u32,
            special.len() as u32,
            (pages.len() / HASH) as u32,
            self.code_length as u32,
        ];
        numbers.iter().for_each(|number: &u32| output.extend(number.to_be_bytes()));
        output.extend([HASH as u8, 2, 0, PAGE.trailing_zeros() as u8]);
        output.extend([0; 8]); // spare, scatter offset
        output.extend((team_at as u32).to_be_bytes());
        output.extend([0; 12]); // spare, 64-bit code limit
        output.extend(0u64.to_be_bytes());
        output.extend(self.text_size.to_be_bytes());
        output.extend(self.flags.to_be_bytes());
        output.extend(identifier.as_bytes());
        output.push(0);
        output.extend(team_id.as_bytes());
        output.push(0);
        special.iter().for_each(|hash| output.extend(hash));
        output.extend(pages);
        output
    }
}

/// The rule for who may replace this program:
/// `identifier "<id>" and anchor apple generic and certificate leaf[subject.CN] = "<name>"
/// and certificate 1[field.1.2.840.113635.100.6.2.1] exists`
fn requirements(identifier: &str, common_name: &str) -> Vec<u8> {
    fn number(output: &mut Vec<u8>, value: u32) {
        output.extend(value.to_be_bytes());
    }
    fn text(output: &mut Vec<u8>, value: &[u8]) {
        number(output, value.len() as u32);
        output.extend(value);
        output.resize(output.len().next_multiple_of(4), 0);
    }
    const AND: u32 = 6;
    let mut rule = Vec::new();
    number(&mut rule, 1); // an expression follows
    number(&mut rule, AND);
    number(&mut rule, 2); // identifier
    text(&mut rule, identifier.as_bytes());
    number(&mut rule, AND);
    number(&mut rule, 15); // anchor apple generic
    number(&mut rule, AND);
    number(&mut rule, 11); // certificate field
    number(&mut rule, 0); // of our certificate
    text(&mut rule, b"subject.CN");
    number(&mut rule, 1); // equals
    text(&mut rule, common_name.as_bytes());
    number(&mut rule, 14); // certificate extension
    number(&mut rule, 1); // of the certificate that issued ours
    text(&mut rule, &der::oid("1.2.840.113635.100.6.2.1")[2..]);
    number(&mut rule, 0); // exists

    let mut content = Vec::new();
    number(&mut content, 1); // one rule
    number(&mut content, 3); // the designated one
    number(&mut content, 20); // where it starts
    content.extend(blob(0xfade_0c00, &rule));
    blob(0xfade_0c01, &content)
}
