//! Reading and writing ZIP archives (an IPA is one).
//!
//! The reader maps the file into memory and hands out entries without ever touching the disk, so an
//! entry's name can never decide where something is written. The writer copies entries that did not
//! change in their compressed form and compresses the rest on all CPU cores.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use memmap2::Mmap;
use rayon::prelude::*;

use crate::limits;

const LOCAL_HEADER: u32 = 0x0403_4b50;
const CENTRAL_HEADER: u32 = 0x0201_4b50;
const END_RECORD: u32 = 0x0605_4b50;
const END_RECORD_64: u32 = 0x0606_4b50;
const END_LOCATOR_64: u32 = 0x0706_4b50;
const END_RECORD_SIZE: usize = 22;
const UTF8_NAME: u16 = 0x800;
const ENCRYPTED: u16 = 1;
pub const STORED: u16 = 0;
pub const DEFLATED: u16 = 8;
/// Deflate cannot shrink data further than this, so a larger claim is a lie.
const MAX_DEFLATE_RATIO: u64 = 1032;
/// Input is compressed in pieces of this size, each on whichever core is free.
const COMPRESS_PIECE: usize = 1024 * 1024;
const STREAM_BUFFER: usize = 256 * 1024;

const FILE_TYPE_MASK: u32 = 0o170_000;
const SYMLINK: u32 = 0o120_000;
const REGULAR: u32 = 0o100_000;
const DIRECTORY: u32 = 0o040_000;

fn bad(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn u16_at(data: &[u8], at: usize) -> io::Result<u16> {
    let bytes = data.get(at..at.saturating_add(2)).ok_or_else(|| bad("truncated archive"))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], at: usize) -> io::Result<u32> {
    let bytes = data.get(at..at.saturating_add(4)).ok_or_else(|| bad("truncated archive"))?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

fn u64_at(data: &[u8], at: usize) -> io::Result<u64> {
    let bytes = data.get(at..at.saturating_add(8)).ok_or_else(|| bad("truncated archive"))?;
    Ok(u64::from_le_bytes(bytes.try_into().unwrap()))
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub method: u16,
    pub crc: u32,
    /// Unix permission bits, 0 when the archive has none.
    pub mode: u32,
    compressed_size: u64,
    header_at: u64,
    flags: u16,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    pub fn is_symlink(&self) -> bool {
        self.mode & FILE_TYPE_MASK == SYMLINK
    }

    pub fn is_executable(&self) -> bool {
        self.mode & 0o111 != 0
    }
}

pub struct Archive {
    map: Mmap,
    pub entries: Vec<Entry>,
}

impl Archive {
    pub fn open(path: &Path) -> io::Result<Archive> {
        let file = File::open(path)?;
        if file.metadata()?.len() < END_RECORD_SIZE as u64 {
            return Err(bad("not a ZIP archive"));
        }
        // SAFETY: the service owns its data folder; nothing truncates an upload while it is read.
        let map = unsafe { Mmap::map(&file)? };
        let entries = read_directory(&map)?;
        Ok(Archive { map, entries })
    }

    /// The bytes of an entry as they are stored in the archive.
    pub fn raw(&self, entry: &Entry) -> io::Result<&[u8]> {
        if entry.flags & ENCRYPTED != 0 {
            return Err(bad(format!("{} is password-protected", entry.name)));
        }
        let at = usize::try_from(entry.header_at).map_err(|_| bad("truncated archive"))?;
        if u32_at(&self.map, at)? != LOCAL_HEADER {
            return Err(bad("damaged archive"));
        }
        let start = at + 30 + u16_at(&self.map, at + 26)? as usize + u16_at(&self.map, at + 28)? as usize;
        let length = usize::try_from(entry.compressed_size).map_err(|_| bad("truncated archive"))?;
        let end = start.checked_add(length).ok_or_else(|| bad("truncated archive"))?;
        self.map.get(start..end).ok_or_else(|| bad("truncated archive"))
    }

    /// Unpack an entry piece by piece. Never produces more than the size the entry states.
    pub fn stream(&self, entry: &Entry, mut each: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
        let raw = self.raw(entry)?;
        let mut crc = crc32fast::Hasher::new();
        match entry.method {
            STORED => {
                if raw.len() as u64 != entry.size {
                    return Err(bad(format!("{} has the wrong size", entry.name)));
                }
                for piece in raw.chunks(STREAM_BUFFER) {
                    crc.update(piece);
                    each(piece)?;
                }
            }
            DEFLATED => {
                let mut buffer = vec![0; STREAM_BUFFER.min(entry.size as usize + 1)];
                let mut inflater = Decompress::new(false);
                loop {
                    let consumed = inflater.total_in() as usize;
                    let produced = inflater.total_out();
                    let status = inflater
                        .decompress(&raw[consumed..], &mut buffer, FlushDecompress::None)
                        .map_err(|_| bad(format!("{} is damaged", entry.name)))?;
                    let fresh = (inflater.total_out() - produced) as usize;
                    if inflater.total_out() > entry.size {
                        return Err(bad(format!("{} is larger than it claims", entry.name)));
                    }
                    crc.update(&buffer[..fresh]);
                    each(&buffer[..fresh])?;
                    if status == Status::StreamEnd {
                        break;
                    }
                    if fresh == 0 && inflater.total_in() as usize == consumed {
                        return Err(bad(format!("{} is truncated", entry.name)));
                    }
                }
                if inflater.total_out() != entry.size {
                    return Err(bad(format!("{} has the wrong size", entry.name)));
                }
            }
            method => return Err(bad(format!("{} uses an unsupported compression ({method})", entry.name))),
        }
        if crc.finalize() != entry.crc {
            return Err(bad(format!("{} is damaged (checksum)", entry.name)));
        }
        Ok(())
    }

    /// A whole entry in memory; refused when it is larger than `limit`.
    pub fn read(&self, entry: &Entry, limit: u64) -> io::Result<Vec<u8>> {
        if entry.size > limit {
            return Err(bad(format!("{} is too large ({} MB)", entry.name, entry.size / 1_000_000)));
        }
        let mut data = Vec::with_capacity(entry.size as usize);
        self.stream(entry, |piece| {
            data.extend_from_slice(piece);
            Ok(())
        })?;
        Ok(data)
    }

    /// The first bytes of an entry, for example to recognise its type.
    pub fn head(&self, entry: &Entry, count: usize) -> io::Result<Vec<u8>> {
        let raw = self.raw(entry)?;
        let mut data = vec![0; count.min(entry.size as usize)];
        match entry.method {
            STORED => {
                let available = data.len().min(raw.len());
                data.truncate(available);
                data.copy_from_slice(&raw[..available]);
            }
            DEFLATED => {
                let mut inflater = Decompress::new(false);
                while (inflater.total_out() as usize) < data.len() {
                    let (consumed, produced) = (inflater.total_in() as usize, inflater.total_out() as usize);
                    inflater
                        .decompress(&raw[consumed..], &mut data[produced..], FlushDecompress::None)
                        .map_err(|_| bad("damaged archive"))?;
                    if (inflater.total_in() as usize, inflater.total_out() as usize) == (consumed, produced) {
                        break;
                    }
                }
                data.truncate(inflater.total_out() as usize);
            }
            _ => return Err(bad("unsupported compression")),
        }
        Ok(data)
    }
}

fn read_directory(data: &[u8]) -> io::Result<Vec<Entry>> {
    let earliest = data.len().saturating_sub(END_RECORD_SIZE + 0xffff);
    let end = (earliest..=data.len() - END_RECORD_SIZE)
        .rev()
        .find(|&at| data[at..].starts_with(&END_RECORD.to_le_bytes()))
        .ok_or_else(|| bad("not a ZIP archive"))?;
    let mut count = u16_at(data, end + 10)? as u64;
    let mut size = u32_at(data, end + 12)? as u64;
    let mut offset = u32_at(data, end + 16)? as u64;
    let mut directory_end = end as u64;
    if let Some(locator) = end.checked_sub(20).filter(|&at| u32_at(data, at).ok() == Some(END_LOCATOR_64)) {
        let at = usize::try_from(u64_at(data, locator + 8)?).map_err(|_| bad("truncated archive"))?;
        if u32_at(data, at)? == END_RECORD_64 {
            count = u64_at(data, at.saturating_add(32))?;
            size = u64_at(data, at.saturating_add(40))?;
            offset = u64_at(data, at.saturating_add(48))?;
            directory_end = at as u64;
        }
    }
    if count > limits::ARCHIVE_ENTRIES as u64 {
        return Err(bad("the archive has too many files"));
    }
    let start = directory_end.checked_sub(size).ok_or_else(|| bad("damaged archive"))?;
    // Bytes put in front of the archive (a self-extractor, say) shift every stored position.
    let shift = start.checked_sub(offset).ok_or_else(|| bad("damaged archive"))?;

    let mut entries = Vec::with_capacity(count as usize);
    let mut at = start as usize;
    let mut total = 0u64;
    for _ in 0..count {
        if u32_at(data, at)? != CENTRAL_HEADER {
            return Err(bad("damaged archive"));
        }
        let flags = u16_at(data, at + 8)?;
        let name_length = u16_at(data, at + 28)? as usize;
        let extra_length = u16_at(data, at + 30)? as usize;
        let comment_length = u16_at(data, at + 32)? as usize;
        let name_start = at + 46;
        let extra_start = name_start + name_length;
        let raw_name = data.get(name_start..extra_start).ok_or_else(|| bad("truncated archive"))?;
        let extra = data.get(extra_start..extra_start + extra_length).ok_or_else(|| bad("truncated archive"))?;
        let mut entry = Entry {
            name: decode_name(raw_name, flags),
            size: u32_at(data, at + 24)? as u64,
            method: u16_at(data, at + 10)?,
            crc: u32_at(data, at + 16)?,
            mode: u32_at(data, at + 38)? >> 16,
            compressed_size: u32_at(data, at + 20)? as u64,
            header_at: u32_at(data, at + 42)? as u64,
            flags,
        };
        apply_zip64_sizes(&mut entry, extra)?;
        entry.header_at = entry.header_at.checked_add(shift).ok_or_else(|| bad("damaged archive"))?;
        if entry.size > entry.compressed_size.saturating_mul(MAX_DEFLATE_RATIO).saturating_add(1024) {
            return Err(bad(format!("{} claims an impossible size", entry.name)));
        }
        total = total.saturating_add(entry.size);
        if total > limits::ARCHIVE_BYTES {
            return Err(bad("the archive is too large once unpacked"));
        }
        entries.push(entry);
        at = extra_start + extra_length + comment_length;
    }
    Ok(entries)
}

/// Sizes of 4 GB and more are stored in an extra field, in this order and only where needed.
fn apply_zip64_sizes(entry: &mut Entry, extra: &[u8]) -> io::Result<()> {
    let mut at = 0;
    while at + 4 <= extra.len() {
        let (kind, length) = (u16_at(extra, at)?, u16_at(extra, at + 2)? as usize);
        if kind == 1 {
            let mut field = at + 4;
            for value in [&mut entry.size, &mut entry.compressed_size, &mut entry.header_at] {
                if *value == u32::MAX as u64 {
                    *value = u64_at(extra, field)?;
                    field += 8;
                }
            }
            return Ok(());
        }
        at += 4 + length;
    }
    Ok(())
}

/// Many tools store UTF-8 names without saying so; the old DOS character set is the fallback.
fn decode_name(raw: &[u8], flags: u16) -> String {
    const CP437: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    match std::str::from_utf8(raw) {
        Ok(name) => name.to_owned(),
        Err(_) if flags & UTF8_NAME != 0 => String::from_utf8_lossy(raw).into_owned(),
        Err(_) => {
            let table: Vec<char> = CP437.chars().collect();
            raw.iter().map(|&byte| if byte < 128 { byte as char } else { table[byte as usize - 128] }).collect()
        }
    }
}

/// File contents ready to be written into an archive.
pub struct Packed<'a> {
    method: u16,
    crc: u32,
    size: u64,
    parts: Vec<Cow<'a, [u8]>>,
}

impl<'a> Packed<'a> {
    /// An entry of another archive, taken over without unpacking it.
    pub fn copy(archive: &'a Archive, entry: &Entry) -> io::Result<Packed<'a>> {
        let raw = archive.raw(entry)?;
        Ok(Packed { method: entry.method, crc: entry.crc, size: entry.size, parts: vec![Cow::Borrowed(raw)] })
    }

    /// Compress `data` at `level` (0 stores it as it is), using every core for large files.
    pub fn compress(data: impl Into<Cow<'a, [u8]>>, level: u32) -> Packed<'a> {
        let data = data.into();
        let size = data.len() as u64;
        if level == 0 || data.is_empty() {
            return Packed { method: STORED, crc: crc32fast::hash(&data), size, parts: vec![data] };
        }
        let last = data.len().div_ceil(COMPRESS_PIECE) - 1;
        let pieces: Vec<(Vec<u8>, crc32fast::Hasher)> = data
            .par_chunks(COMPRESS_PIECE)
            .enumerate()
            .map(|(index, piece)| {
                let mut crc = crc32fast::Hasher::new();
                crc.update(piece);
                (deflate_piece(piece, level, index == last), crc)
            })
            .collect();
        let mut crc = crc32fast::Hasher::new();
        let mut parts = Vec::with_capacity(pieces.len());
        for (part, part_crc) in pieces {
            crc.combine(&part_crc);
            parts.push(Cow::Owned(part));
        }
        Packed { method: DEFLATED, crc: crc.finalize(), size, parts }
    }

    /// Contents that are already compressed, as parts that follow each other.
    pub fn from_parts(parts: Vec<Cow<'a, [u8]>>, size: u64, crc: u32) -> Packed<'a> {
        Packed { method: DEFLATED, crc, size, parts }
    }

    fn compressed_size(&self) -> u64 {
        self.parts.iter().map(|part| part.len() as u64).sum()
    }
}

/// One piece of a deflate stream. Pieces end on a byte boundary, so they can simply follow each other.
pub(crate) fn deflate_piece(piece: &[u8], level: u32, last: bool) -> Vec<u8> {
    let flush = if last { FlushCompress::Finish } else { FlushCompress::Sync };
    let mut deflater = Compress::new(Compression::new(level), false);
    let mut output = Vec::with_capacity(piece.len() / 2 + 1024);
    loop {
        let consumed = deflater.total_in() as usize;
        let status = deflater.compress_vec(&piece[consumed..], &mut output, flush).expect("deflate state is valid");
        let finished = if last {
            status == Status::StreamEnd
        } else {
            deflater.total_in() as usize == piece.len() && output.len() < output.capacity()
        };
        if finished {
            return output;
        }
        output.reserve(piece.len() / 4 + 1024);
    }
}

pub struct ArchiveWriter<W: Write> {
    output: W,
    position: u64,
    directory: Vec<u8>,
    count: u64,
    date: u16,
    time: u16,
}

impl<W: Write> ArchiveWriter<W> {
    pub fn new(output: W) -> Self {
        let now = jiff::ZonedDateTime::now();
        let year = (now.year() - 1980).clamp(0, 127) as u16;
        ArchiveWriter {
            output,
            position: 0,
            directory: Vec::new(),
            count: 0,
            date: year << 9 | (now.month() as u16) << 5 | now.day() as u16,
            time: (now.hour() as u16) << 11 | (now.minute() as u16) << 5 | (now.second() as u16 / 2),
        }
    }

    pub fn directory(&mut self, name: &str) -> io::Result<()> {
        let empty = Packed { method: STORED, crc: 0, size: 0, parts: Vec::new() };
        self.entry(&format!("{name}/"), DIRECTORY | 0o755, &empty)
    }

    pub fn file(&mut self, name: &str, executable: bool, contents: &Packed) -> io::Result<()> {
        self.entry(name, REGULAR | if executable { 0o755 } else { 0o644 }, contents)
    }

    fn entry(&mut self, name: &str, mode: u32, contents: &Packed) -> io::Result<()> {
        let name_length = u16::try_from(name.len()).map_err(|_| bad("file name too long"))?;
        let compressed = contents.compressed_size();
        let large = compressed >= u32::MAX as u64 || contents.size >= u32::MAX as u64;
        let far = self.position >= u32::MAX as u64;
        let version: u16 = if large || far { 45 } else { 20 };
        let short = |value: u64| if large { u32::MAX } else { value as u32 };

        let mut common = Vec::with_capacity(22);
        common.extend(UTF8_NAME.to_le_bytes());
        common.extend(contents.method.to_le_bytes());
        common.extend(self.time.to_le_bytes());
        common.extend(self.date.to_le_bytes());
        common.extend(contents.crc.to_le_bytes());
        common.extend(short(compressed).to_le_bytes());
        common.extend(short(contents.size).to_le_bytes());
        common.extend(name_length.to_le_bytes());

        let mut extra = Vec::new();
        if large {
            extra.extend(1u16.to_le_bytes());
            extra.extend(16u16.to_le_bytes());
            extra.extend(contents.size.to_le_bytes());
            extra.extend(compressed.to_le_bytes());
        }
        let mut header = Vec::with_capacity(30 + name.len() + extra.len());
        header.extend(LOCAL_HEADER.to_le_bytes());
        header.extend(version.to_le_bytes());
        header.extend(&common);
        header.extend((extra.len() as u16).to_le_bytes());
        header.extend(name.as_bytes());
        header.extend(&extra);
        self.output.write_all(&header)?;
        for part in &contents.parts {
            self.output.write_all(part)?;
        }

        if far {
            if extra.is_empty() {
                extra.extend(1u16.to_le_bytes());
                extra.extend(0u16.to_le_bytes());
            }
            extra.extend(self.position.to_le_bytes());
            let length = (extra.len() - 4) as u16;
            extra[2..4].copy_from_slice(&length.to_le_bytes());
        }
        self.directory.extend(CENTRAL_HEADER.to_le_bytes());
        self.directory.extend((3u16 << 8 | version).to_le_bytes()); // made on Unix, so the mode counts
        self.directory.extend(version.to_le_bytes());
        self.directory.extend(&common);
        self.directory.extend((extra.len() as u16).to_le_bytes());
        self.directory.extend([0; 6]); // comment length, disk number, internal attributes
        self.directory.extend((mode << 16).to_le_bytes());
        self.directory.extend((if far { u32::MAX } else { self.position as u32 }).to_le_bytes());
        self.directory.extend(name.as_bytes());
        self.directory.extend(&extra);
        self.position += header.len() as u64 + compressed;
        self.count += 1;
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        let start = self.position;
        let size = self.directory.len() as u64;
        self.output.write_all(&self.directory)?;
        let mut end = Vec::new();
        if start >= u32::MAX as u64 || self.count >= u16::MAX as u64 {
            end.extend(END_RECORD_64.to_le_bytes());
            end.extend(44u64.to_le_bytes());
            end.extend((3u16 << 8 | 45).to_le_bytes());
            end.extend(45u16.to_le_bytes());
            end.extend([0; 8]);
            end.extend(self.count.to_le_bytes());
            end.extend(self.count.to_le_bytes());
            end.extend(size.to_le_bytes());
            end.extend(start.to_le_bytes());
            end.extend(END_LOCATOR_64.to_le_bytes());
            end.extend(0u32.to_le_bytes());
            end.extend((start + size).to_le_bytes());
            end.extend(1u32.to_le_bytes());
        }
        let count = self.count.min(u16::MAX as u64) as u16;
        end.extend(END_RECORD.to_le_bytes());
        end.extend([0; 4]);
        end.extend(count.to_le_bytes());
        end.extend(count.to_le_bytes());
        end.extend((size.min(u32::MAX as u64) as u32).to_le_bytes());
        end.extend((start.min(u32::MAX as u64) as u32).to_le_bytes());
        end.extend([0; 2]);
        self.output.write_all(&end)?;
        self.output.flush()?;
        Ok(self.output)
    }
}
