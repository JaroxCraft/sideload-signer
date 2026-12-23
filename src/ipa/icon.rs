//! Finding the app's icon and making it viewable in a web browser.
//!
//! Apple's tools repack an app's pictures into "CgBI", an iPhone-only variant of PNG: colours in a
//! different order, see-through pixels pre-darkened, and no header on the compressed data. Those are
//! turned back into ordinary PNGs. Icons that exist only inside `Assets.car` are not supported.

use std::io::Write;

use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use plist::{Dictionary, Value};

use super::plists;
use super::tree::Tree;
use crate::limits;

const PNG_START: &[u8] = b"\x89PNG\r\n\x1a\n";
const HEAD_BYTES: usize = 64;
const RGB: u8 = 2;
const RGBA: u8 = 6;

/// Names of the icon from Info.plist without their variants, in Apple's order of preference.
pub fn icon_names(info: &Dictionary) -> Vec<String> {
    let mut names = Vec::new();
    for key in ["CFBundleIcons", "CFBundleIcons~ipad"] {
        let primary = info
            .get(key)
            .and_then(Value::as_dictionary)
            .and_then(|icons| icons.get("CFBundlePrimaryIcon"))
            .and_then(Value::as_dictionary);
        if let Some(primary) = primary {
            names.extend(plists::texts(primary.get("CFBundleIconFiles"), 64));
            names.push(plists::text(primary, &["CFBundleIconName"]));
        }
    }
    names.extend(plists::texts(info.get("CFBundleIconFiles"), 64));
    names.push(plists::text(info, &["CFBundleIconFile"]));
    let mut unique: Vec<String> = Vec::new();
    for name in names {
        let name = name.strip_suffix(".png").unwrap_or(&name).to_owned();
        if !name.is_empty() && !unique.contains(&name) {
            unique.push(name);
        }
    }
    unique
}

/// Whether a file is one of the named icons: the name itself, or with the size, scale and device that
/// Apple's tools add, as in `AppIcon83.5x83.5@2x~ipad.png`. `IconHelp.png` is not a variant of `Icon`.
pub fn is_icon_file(file: &str, names: &[String]) -> bool {
    let Some(full) = file.strip_suffix(".png") else { return false };
    let any_device = full.strip_suffix("~ipad").or(full.strip_suffix("~iphone")).unwrap_or(full);
    let any_scale = any_device.strip_suffix("@2x").or(any_device.strip_suffix("@3x")).unwrap_or(any_device);
    let is_size = |text: &str| {
        let number = |side: &str| side.starts_with(|first: char| first.is_ascii_digit()) && side.parse::<f32>().is_ok();
        text.split_once('x').is_some_and(|(width, height)| number(width) && number(height))
    };
    names.iter().any(|name| {
        [full, any_device, any_scale].contains(&name.as_str())
            || any_scale.strip_prefix(name.as_str()).is_some_and(is_size)
    })
}

fn u32_be(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().unwrap()))
}

/// Width and height of a PNG or CgBI picture, if it is one of a sensible size.
fn dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let mut at = data.starts_with(PNG_START).then_some(PNG_START.len())?;
    if data.get(at + 4..at + 8)? == b"CgBI" {
        at += 12 + u32_be(data, at)? as usize;
    }
    if data.get(at + 4..at + 8)? != b"IHDR" {
        return None;
    }
    let (width, height) = (u32_be(data, at + 8)?, u32_be(data, at + 12)?);
    let sensible = |side| (1..=limits::ICON_SIDE_PIXELS).contains(&side);
    (sensible(width) && sensible(height)).then_some((width, height))
}

/// The app's largest declared icon as a standard PNG.
pub fn find(tree: &Tree, app_folder: &str, info: &Dictionary) -> Option<Vec<u8>> {
    let mut names = icon_names(info);
    if names.is_empty() {
        names = vec!["AppIcon".into(), "Icon".into()];
    }
    let (_, path) = tree
        .directly_in(app_folder)
        .filter(|(name, _)| is_icon_file(name, &names))
        .filter_map(|(_, path)| {
            let (width, height) = dimensions(&tree.head(tree.node(path)?, HEAD_BYTES).ok()?)?;
            Some((width as u64 * height as u64, path))
        })
        .max_by_key(|(pixels, _)| *pixels)?;
    let data = tree.read(path, limits::ICON_FILE_BYTES).ok()?;
    let icon = standard_png(&data);
    if icon.is_none() {
        log::warn!("Could not decode the icon {path}");
    }
    icon
}

/// `data` as a PNG every browser can show, or None when it is not a picture.
pub fn standard_png(data: &[u8]) -> Option<Vec<u8>> {
    let (width, height) = dimensions(data)?;
    let chunks = chunks(data)?;
    if chunks.first()?.0 == b"CgBI" { decode_cgbi(&chunks, width, height) } else { Some(data.to_vec()) }
}

type Chunk<'a> = (&'a [u8], &'a [u8]);

/// The labelled blocks a PNG is made of, which must run up to its end marker.
fn chunks(data: &[u8]) -> Option<Vec<Chunk<'_>>> {
    let mut at = PNG_START.len();
    let mut chunks = Vec::new();
    loop {
        let length = u32_be(data, at)? as usize;
        let kind = data.get(at + 4..at + 8)?;
        chunks.push((kind, data.get(at + 8..at.checked_add(8)?.checked_add(length)?)?));
        at += 12 + length;
        if kind == b"IEND" {
            return Some(chunks);
        }
    }
}

fn decode_cgbi(chunks: &[Chunk], width: u32, height: u32) -> Option<Vec<u8>> {
    let header = chunks.iter().find(|(kind, _)| *kind == b"IHDR")?.1;
    let (depth, colour, interlaced) = (*header.get(8)?, *header.get(9)?, *header.get(12)?);
    if depth != 8 || !matches!(colour, RGB | RGBA) || interlaced != 0 {
        return None;
    }
    let channels = if colour == RGBA { 4 } else { 3 };
    let row = width as usize * channels;
    let compressed: Vec<u8> =
        chunks.iter().filter(|(kind, _)| *kind == b"IDAT").flat_map(|(_, data)| data.iter().copied()).collect();
    let mut pixels = inflate_exactly(&compressed, (row + 1) * height as usize)?;

    let mut previous = vec![0u8; row];
    for line in pixels.chunks_exact_mut(row + 1) {
        let (filter, line) = line.split_first_mut()?;
        unfilter(*filter, line, &previous, channels)?;
        *filter = 0;
        previous.copy_from_slice(line);
        for pixel in line.chunks_exact_mut(channels) {
            pixel.swap(0, 2); // CgBI stores blue first, PNG red first
            if let [red, green, blue, alpha @ 1..=254] = pixel {
                let restore = |channel: u8| (channel as u32 * 255 / *alpha as u32).min(255) as u8;
                (*red, *green, *blue) = (restore(*red), restore(*green), restore(*blue));
            }
        }
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(6));
    encoder.write_all(&pixels).ok()?;
    let mut png = PNG_START.to_vec();
    for (kind, content) in [(b"IHDR", header), (b"IDAT", encoder.finish().ok()?.as_slice()), (b"IEND", &[])] {
        png.extend((content.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend(kind);
        png.extend(content);
        let checksum = crc32fast::hash(&png[start..]);
        png.extend(checksum.to_be_bytes());
    }
    Some(png)
}

/// Unpack raw deflate data that must give exactly `size` bytes.
fn inflate_exactly(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut output = vec![0; size + 1]; // one spare byte shows when there is more than expected
    let mut inflater = Decompress::new(false);
    loop {
        let (consumed, produced) = (inflater.total_in() as usize, inflater.total_out() as usize);
        let status = inflater.decompress(&data[consumed..], &mut output[produced..], FlushDecompress::None).ok()?;
        if inflater.total_out() as usize > size {
            return None;
        }
        // Apple's tools sometimes leave out the final marker.
        let stuck = (inflater.total_in() as usize, inflater.total_out() as usize) == (consumed, produced);
        if status == Status::StreamEnd || stuck {
            output.truncate(size);
            return (inflater.total_out() as usize == size).then_some(output);
        }
    }
}

/// Undo a row's filter, which stores each byte as the difference to its neighbours.
fn unfilter(filter: u8, line: &mut [u8], above: &[u8], channels: usize) -> Option<()> {
    for index in 0..line.len() {
        let left = if index >= channels { line[index - channels] } else { 0 };
        let up = above[index];
        let predicted = match filter {
            0 => return Some(()),
            1 => left,
            2 => up,
            3 => ((left as u16 + up as u16) / 2) as u8,
            4 => paeth(left, up, if index >= channels { above[index - channels] } else { 0 }),
            _ => return None,
        };
        line[index] = line[index].wrapping_add(predicted);
    }
    Some(())
}

/// Whichever neighbour is closest to `left + up - corner`.
fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let estimate = left as i16 + up as i16 - corner as i16;
    let distance = |value: u8| (estimate - value as i16).abs();
    if distance(left) <= distance(up) && distance(left) <= distance(corner) {
        left
    } else if distance(up) <= distance(corner) {
        up
    } else {
        corner
    }
}
