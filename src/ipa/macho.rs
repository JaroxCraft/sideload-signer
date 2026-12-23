//! Mach-O, the file format of iOS programs: signatures, encryption and linked libraries.
//!
//! A "universal" file holds several programs ("slices"), one per processor type. Each starts with a
//! header and a list of "load commands" that say which libraries to load and where the signature is.
//! Everything a file states about itself is checked against the bytes that are really there.

use std::collections::HashSet;
use std::ops::Range;

use plist::Dictionary;

use super::plists;
use crate::limits;

pub const MAGIC_32: u32 = 0xfeed_face;
pub const MAGIC_64: u32 = 0xfeed_facf;
const UNIVERSAL: u32 = 0xcafe_babe;
const UNIVERSAL_64: u32 = 0xcafe_babf;
const SIGNATURE: u32 = 0xfade_0cc0;
const ENTITLEMENTS_SLOT: u32 = 5;

pub const LC_SEGMENT: u32 = 0x01;
pub const LC_LOAD_DYLIB: u32 = 0x0c;
pub const LC_SEGMENT_64: u32 = 0x19;
pub const LC_CODE_SIGNATURE: u32 = 0x1d;
const LC_ENCRYPTION_INFO: u32 = 0x21;
const LC_ENCRYPTION_INFO_64: u32 = 0x2c;
pub const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;
const LC_LOAD_UPWARD_DYLIB: u32 = 0x8000_0023;

pub const EXECUTABLE: u32 = 2;

pub fn u32_le(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().unwrap()))
}

pub fn u64_le(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at.checked_add(8)?)?.try_into().unwrap()))
}

pub fn u32_be(data: &[u8], at: usize) -> Option<u32> {
    u32_le(data, at).map(u32::swap_bytes)
}

fn u64_be(data: &[u8], at: usize) -> Option<u64> {
    u64_le(data, at).map(u64::swap_bytes)
}

/// Whether a file's first bytes look like a program. Java classes share one of the markers.
pub fn looks_like_program(head: &[u8]) -> bool {
    matches!(u32_le(head, 0), Some(MAGIC_32 | MAGIC_64)) || matches!(u32_be(head, 0), Some(UNIVERSAL | UNIVERSAL_64))
}

/// Where each program starts and ends in the file. Empty when it is not a (little-endian) Mach-O.
pub fn slices(data: &[u8]) -> Vec<Range<usize>> {
    if matches!(u32_le(data, 0), Some(MAGIC_32 | MAGIC_64)) {
        return vec![0..data.len()];
    }
    let wide = match u32_be(data, 0) {
        Some(UNIVERSAL) => false,
        Some(UNIVERSAL_64) => true,
        _ => return Vec::new(),
    };
    let count = u32_be(data, 4).unwrap_or(0);
    if count > limits::UNIVERSAL_SLICES {
        return Vec::new();
    }
    let slice = |index: usize| -> Option<Range<usize>> {
        let (start, size) = if wide {
            let entry = 8 + index * 32;
            (u64_be(data, entry + 8)?, u64_be(data, entry + 16)?)
        } else {
            let entry = 8 + index * 20;
            (u32_be(data, entry + 8)? as u64, u32_be(data, entry + 12)? as u64)
        };
        let (start, end) = (usize::try_from(start).ok()?, usize::try_from(start.checked_add(size)?).ok()?);
        let known = matches!(u32_le(data, start)?, MAGIC_32 | MAGIC_64);
        (known && end <= data.len()).then_some(start..end)
    };
    let found: Option<Vec<_>> = (0..count as usize).map(slice).collect();
    let mut found = found.unwrap_or_default();
    // Overlapping slices would let a small file stand for a lot of work.
    let mut sorted = found.clone();
    sorted.sort_by_key(|range| range.start);
    if sorted.windows(2).any(|pair| pair[0].end > pair[1].start) {
        found.clear();
    }
    found
}

#[derive(Debug, Clone, Copy)]
pub struct Header {
    pub is_64: bool,
    pub file_type: u32,
    pub commands: u32,
    pub commands_size: u32,
}

impl Header {
    pub fn size(&self) -> usize {
        if self.is_64 { 32 } else { 28 }
    }

    pub fn commands_end(&self) -> usize {
        self.size() + self.commands_size as usize
    }

    pub fn read(slice: &[u8]) -> Option<Header> {
        let is_64 = match u32_le(slice, 0)? {
            MAGIC_64 => true,
            MAGIC_32 => false,
            _ => return None,
        };
        Some(Header {
            is_64,
            file_type: u32_le(slice, 12)?,
            commands: u32_le(slice, 16)?,
            commands_size: u32_le(slice, 20)?,
        })
    }
}

/// A load command: its kind and where it sits in the slice.
#[derive(Debug, Clone, Copy)]
pub struct Command {
    pub kind: u32,
    pub at: usize,
    pub size: usize,
}

impl Command {
    pub fn loads_library(&self) -> bool {
        matches!(self.kind, LC_LOAD_DYLIB | LC_LOAD_WEAK_DYLIB | LC_REEXPORT_DYLIB | LC_LOAD_UPWARD_DYLIB)
    }

    /// Where the library's path is stored; the rest of the command is room for it.
    pub fn library_room(&self, slice: &[u8]) -> Option<Range<usize>> {
        let offset = u32_le(slice, self.at + 8)? as usize;
        (offset >= 12 && offset < self.size).then_some(self.at + offset..self.at + self.size)
    }

    pub fn library(&self, slice: &[u8]) -> Option<String> {
        let room = &slice[self.library_room(slice)?];
        let end = room.iter().position(|&byte| byte == 0).unwrap_or(room.len());
        Some(String::from_utf8_lossy(&room[..end]).into_owned())
    }
}

/// The load commands of a slice. None when the list does not fit the file or itself.
pub fn commands(slice: &[u8]) -> Option<(Header, Vec<Command>)> {
    let header = Header::read(slice)?;
    let end = header.commands_end();
    if header.commands > limits::LOAD_COMMANDS || end > slice.len() {
        return None;
    }
    let mut commands = Vec::with_capacity(header.commands as usize);
    let mut at = header.size();
    for _ in 0..header.commands {
        if at + 8 > end {
            return None;
        }
        let (kind, size) = (u32_le(slice, at)?, u32_le(slice, at + 4)? as usize);
        if size < 8 || size > end - at {
            return None;
        }
        commands.push(Command { kind, at, size });
        at += size;
    }
    Some((header, commands))
}

/// What we know about one program file, over all its 64-bit slices.
#[derive(Debug, Default)]
pub struct Program {
    pub is_64_bit: bool,
    pub encrypted: bool,
    pub entitlements_per_slice: Vec<Dictionary>,
    pub dylibs: Vec<String>,
}

impl Program {
    /// The entitlements of the first slice that has any.
    pub fn entitlements(&self) -> Option<&Dictionary> {
        self.entitlements_per_slice.iter().find(|entitlements| !entitlements.is_empty())
    }
}

/// Entitlements come from the signature itself: many apps also carry their original ones as plain
/// data, so searching the file for `<plist>` gives wrong answers.
pub fn inspect(data: &[u8]) -> Program {
    let mut program = Program::default();
    let mut seen = HashSet::new();
    for range in slices(data) {
        let slice = &data[range];
        let Some((header, commands)) = commands(slice) else { continue };
        program.encrypted |= commands.iter().any(|command| {
            matches!(command.kind, LC_ENCRYPTION_INFO | LC_ENCRYPTION_INFO_64)
                && command.size >= 20
                && u32_le(slice, command.at + 16) != Some(0)
        });
        if !header.is_64 {
            continue;
        }
        program.is_64_bit = true;
        for command in commands.iter().filter(|command| command.loads_library()) {
            let Some(name) = command.library(slice) else { continue };
            let fits = name.len() <= 1024 && program.dylibs.len() < limits::LIBRARIES;
            if fits && seen.insert(name.clone()) {
                program.dylibs.push(name);
            }
        }
        // Only the first signature counts, so repeating the command does not repeat the work.
        let signature = commands.iter().find(|command| command.kind == LC_CODE_SIGNATURE && command.size >= 16);
        let entitlements = signature
            .and_then(|command| slice.get(u32_le(slice, command.at + 8)? as usize..))
            .and_then(entitlements_in);
        program.entitlements_per_slice.push(entitlements.unwrap_or_default());
    }
    program
}

/// The parts of a signature: (kind, content including its 8-byte header).
pub fn signature_parts(signature: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    if u32_be(signature, 0)? != SIGNATURE {
        return None;
    }
    let count = u32_be(signature, 8)?.min(limits::SIGNATURE_PARTS) as usize;
    (0..count)
        .map(|index| {
            let kind = u32_be(signature, 12 + index * 8)?;
            let start = u32_be(signature, 16 + index * 8)? as usize;
            let length = u32_be(signature, start.checked_add(4)?)? as usize;
            Some((kind, signature.get(start..start.checked_add(length)?)?))
        })
        .collect()
}

fn entitlements_in(signature: &[u8]) -> Option<Dictionary> {
    let parts = signature_parts(signature)?;
    let (_, part) = parts.iter().find(|(kind, _)| *kind == ENTITLEMENTS_SLOT)?;
    plists::parse_dictionary(part.get(8..)?).ok()
}
