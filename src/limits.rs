//! Upper bounds for everything read from files other people made.
//!
//! IPAs, tweaks and certificates come from anywhere. Every size, count and depth such a file states
//! is checked against one of these before memory or time is spent on it.

const MB: u64 = 1024 * 1024;

pub const PLIST_BYTES: u64 = 16 * MB;
/// Values in one property list, counting every repetition of a shared reference.
pub const PLIST_VALUES: usize = 1_000_000;
/// Text and data in one property list, counting every repetition of a shared reference.
pub const PLIST_CONTENT_BYTES: usize = 32 * MB as usize;
pub const PLIST_DEPTH: usize = 64;
/// Longest name, version or bundle ID accepted from an app.
pub const TEXT_FIELD_CHARS: usize = 255;

pub const ICON_FILE_BYTES: u64 = 16 * MB;
pub const ICON_SIDE_PIXELS: u32 = 4096;

/// A program or library is signed in memory, so this also bounds the memory of one job.
pub const PROGRAM_BYTES: u64 = 640 * MB;
pub const LOAD_COMMANDS: u32 = 20_000;
pub const UNIVERSAL_SLICES: u32 = 32;
pub const SIGNATURE_PARTS: u32 = 64;
pub const LIBRARIES: usize = 4096;
pub const APP_GROUPS: usize = 256;

pub const ARCHIVE_ENTRIES: usize = 300_000;
/// Everything in an IPA together, once unpacked.
pub const ARCHIVE_BYTES: u64 = 32 * 1024 * MB;
pub const NESTED_BUNDLES: usize = 500;

pub const TWEAK_FILE_BYTES: u64 = 256 * MB;
/// Everything in one .deb together, once unpacked. It is held in memory.
pub const TWEAK_UNPACKED_BYTES: u64 = 256 * MB;
pub const TWEAK_ENTRIES: usize = 20_000;
/// Memory limit for unpacking an xz- or lzma-compressed .deb package.
pub const TWEAK_DECODER_MEMORY_KB: u32 = 128 * 1024;

/// Password rounds a .p12 may ask for. Real files use 1 to a few 100,000.
pub const KEY_DERIVATION_ROUNDS: u64 = 2_000_000;
/// Sum over all parts of one .p12, so many small parts cannot add up to a long wait either.
pub const KEY_DERIVATION_ROUNDS_TOTAL: u64 = 8_000_000;
