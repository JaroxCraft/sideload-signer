//! Property lists (Apple's settings files) from untrusted apps.
//!
//! A binary list can point at the same value many times, so a few hundred bytes can stand for
//! gigabytes once every reference is followed. The reader here counts what it produces and stops.

use plist::{Dictionary, Integer, Uid, Value};

use crate::limits;

const BINARY_START: &[u8] = b"bplist00";
/// Seconds between 1970 and 2001, where Apple's dates start.
const APPLE_EPOCH: f64 = 978_307_200.0;

pub fn is_binary(data: &[u8]) -> bool {
    data.starts_with(b"bplist")
}

/// A property list that must hold a dictionary.
pub fn parse_dictionary(data: &[u8]) -> Result<Dictionary, String> {
    match parse(data)? {
        Value::Dictionary(dictionary) => Ok(dictionary),
        _ => Err("not a dictionary".into()),
    }
}

pub fn parse(data: &[u8]) -> Result<Value, String> {
    if data.len() as u64 > limits::PLIST_BYTES {
        return Err("too large".into());
    }
    if is_binary(data) {
        return Binary::parse(data);
    }
    check_xml_depth(data)?;
    plist::from_reader_xml(data).map_err(|error| error.to_string())
}

/// Write a list in the format the original had.
pub fn write_like(original: &[u8], value: &Dictionary) -> Vec<u8> {
    let mut output = Vec::new();
    let value = Value::Dictionary(value.clone());
    let result =
        if is_binary(original) { value.to_writer_binary(&mut output) } else { value.to_writer_xml(&mut output) };
    result.expect("writing a property list to memory succeeds");
    output
}

pub fn to_xml(value: &Value) -> Vec<u8> {
    let mut output = Vec::new();
    value.to_writer_xml(&mut output).expect("writing a property list to memory succeeds");
    output
}

/// The first of `keys` holding a real, reasonably short text. Anything else is ignored, never converted.
pub fn text(info: &Dictionary, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|key| info.get(key)?.as_string())
        .find(|value| !value.is_empty() && value.chars().count() <= limits::TEXT_FIELD_CHARS)
        .unwrap_or_default()
        .to_owned()
}

/// The texts of a list, skipping anything that is not one.
pub fn texts(value: Option<&Value>, most: usize) -> Vec<String> {
    let items = value.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    items
        .iter()
        .filter_map(Value::as_string)
        .filter(|text| text.chars().count() <= limits::TEXT_FIELD_CHARS)
        .take(most)
        .map(str::to_owned)
        .collect()
}

/// Values are freed recursively, so a list nested a million levels deep would overflow the stack.
fn check_xml_depth(data: &[u8]) -> Result<(), String> {
    let mut depth = 0usize;
    let mut at = 0;
    while let Some(found) = data[at..].iter().position(|&byte| byte == b'<') {
        at += found + 1;
        let rest = &data[at..];
        let opens = |tag: &[u8]| {
            rest.starts_with(tag)
                && rest.get(tag.len()).is_some_and(|next| matches!(next, b'>' | b' ' | b'\t' | b'\r' | b'\n'))
        };
        if opens(b"dict") || opens(b"array") {
            depth += 1;
            if depth > limits::PLIST_DEPTH {
                return Err("nested too deeply".into());
            }
        } else if rest.starts_with(b"/dict") || rest.starts_with(b"/array") {
            depth = depth.saturating_sub(1);
        }
    }
    Ok(())
}

struct Binary<'a> {
    data: &'a [u8],
    offset_size: usize,
    reference_size: usize,
    count: usize,
    table: usize,
    values_left: usize,
    bytes_left: usize,
}

const DAMAGED: &str = "damaged binary property list";

impl<'a> Binary<'a> {
    fn parse(data: &'a [u8]) -> Result<Value, String> {
        if !data.starts_with(BINARY_START) || data.len() < BINARY_START.len() + 32 {
            return Err(DAMAGED.into());
        }
        let trailer = &data[data.len() - 32..];
        let number = |at: usize| u64::from_be_bytes(trailer[at..at + 8].try_into().unwrap());
        let (count, top, table) = (number(8), number(16), number(24));
        let (offset_size, reference_size) = (trailer[6] as usize, trailer[7] as usize);
        let fits = count
            .checked_mul(offset_size as u64)
            .and_then(|size| size.checked_add(table))
            .is_some_and(|end| end <= data.len() as u64);
        if !fits || !(1..=8).contains(&offset_size) || !(1..=8).contains(&reference_size) {
            return Err(DAMAGED.into());
        }
        let mut reader = Binary {
            data,
            offset_size,
            reference_size,
            count: count as usize,
            table: table as usize,
            values_left: limits::PLIST_VALUES,
            bytes_left: limits::PLIST_CONTENT_BYTES,
        };
        reader.value(top as usize, 0)
    }

    fn slice(&self, at: usize, length: usize) -> Result<&'a [u8], String> {
        at.checked_add(length).and_then(|end| self.data.get(at..end)).ok_or_else(|| DAMAGED.into())
    }

    fn number(&self, at: usize, size: usize) -> Result<usize, String> {
        let value = self.slice(at, size)?.iter().fold(0u64, |value, &byte| value << 8 | byte as u64);
        usize::try_from(value).map_err(|_| DAMAGED.into())
    }

    fn content(&mut self, at: usize, length: usize) -> Result<&'a [u8], String> {
        self.bytes_left = self.bytes_left.checked_sub(length).ok_or("too large once expanded")?;
        self.slice(at, length)
    }

    /// The length of a value and where its content starts.
    fn length(&self, at: usize, marker: u8) -> Result<(usize, usize), String> {
        if marker & 0xf != 0xf {
            return Ok((marker as usize & 0xf, at + 1));
        }
        let kind = self.slice(at + 1, 1)?[0];
        if kind >> 4 != 1 || kind & 0xf > 3 {
            return Err(DAMAGED.into());
        }
        let size = 1 << (kind & 0xf);
        Ok((self.number(at + 2, size)?, at + 2 + size))
    }

    fn value(&mut self, index: usize, depth: usize) -> Result<Value, String> {
        if depth > limits::PLIST_DEPTH {
            return Err("nested too deeply".into());
        }
        self.values_left = self.values_left.checked_sub(1).ok_or("too large once expanded")?;
        if index >= self.count {
            return Err(DAMAGED.into());
        }
        let at = self.number(self.table + index * self.offset_size, self.offset_size)?;
        let marker = self.slice(at, 1)?[0];
        Ok(match marker >> 4 {
            0 if marker == 8 => Value::Boolean(false),
            0 if marker == 9 => Value::Boolean(true),
            1 => {
                let size = 1usize << (marker & 0xf);
                let bytes = self.slice(at + 1, size)?;
                match size {
                    1 | 2 | 4 => Value::Integer(Integer::from(self.number(at + 1, size)? as u64)),
                    8 => Value::Integer(Integer::from(i64::from_be_bytes(bytes.try_into().unwrap()))),
                    16 => {
                        let wide = i128::from_be_bytes(bytes.try_into().unwrap());
                        Value::Integer(match u64::try_from(wide) {
                            Ok(value) => Integer::from(value),
                            Err(_) => Integer::from(i64::try_from(wide).map_err(|_| DAMAGED)?),
                        })
                    }
                    _ => return Err(DAMAGED.into()),
                }
            }
            2 => Value::Real(self.real(at, marker)?),
            3 => {
                let seconds = self.real(at, marker)? + APPLE_EPOCH;
                if !seconds.is_finite() || seconds.abs() > 1e12 {
                    return Err(DAMAGED.into());
                }
                let span = std::time::Duration::from_secs_f64(seconds.abs());
                let epoch = std::time::SystemTime::UNIX_EPOCH;
                let moment = if seconds < 0.0 { epoch.checked_sub(span) } else { epoch.checked_add(span) };
                Value::Date(moment.ok_or(DAMAGED)?.into())
            }
            4 => {
                let (length, start) = self.length(at, marker)?;
                Value::Data(self.content(start, length)?.to_vec())
            }
            5 | 7 => {
                let (length, start) = self.length(at, marker)?;
                Value::String(String::from_utf8_lossy(self.content(start, length)?).into_owned())
            }
            6 => {
                let (length, start) = self.length(at, marker)?;
                let bytes = self.content(start, length.checked_mul(2).ok_or(DAMAGED)?)?;
                let units: Vec<u16> =
                    bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
                Value::String(String::from_utf16_lossy(&units))
            }
            8 => {
                let size = (marker as usize & 0xf) + 1;
                Value::Uid(Uid::new(self.number(at + 1, size)? as u64))
            }
            0xa => {
                let (length, start) = self.length(at, marker)?;
                self.slice(start, length.checked_mul(self.reference_size).ok_or(DAMAGED)?)?;
                let mut items = Vec::new();
                for item in 0..length {
                    let reference = self.number(start + item * self.reference_size, self.reference_size)?;
                    items.push(self.value(reference, depth + 1)?);
                }
                Value::Array(items)
            }
            0xd => {
                let (length, start) = self.length(at, marker)?;
                let keys = length.checked_mul(self.reference_size).ok_or(DAMAGED)?;
                self.slice(start, keys.checked_mul(2).ok_or(DAMAGED)?)?;
                let mut dictionary = Dictionary::new();
                for item in 0..length {
                    let key_at = start + item * self.reference_size;
                    let key = self.value(self.number(key_at, self.reference_size)?, depth + 1)?;
                    let value = self.value(self.number(key_at + keys, self.reference_size)?, depth + 1)?;
                    dictionary.insert(key.into_string().ok_or(DAMAGED)?, value);
                }
                Value::Dictionary(dictionary)
            }
            _ => return Err(DAMAGED.into()),
        })
    }

    fn real(&self, at: usize, marker: u8) -> Result<f64, String> {
        match marker & 0xf {
            2 => Ok(f32::from_be_bytes(self.slice(at + 1, 4)?.try_into().unwrap()) as f64),
            3 => Ok(f64::from_be_bytes(self.slice(at + 1, 8)?.try_into().unwrap())),
            _ => Err(DAMAGED.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists that each hold the next one twice: 40 of them stand for 2^40 values.
    fn doubling_list() -> Vec<u8> {
        let mut data = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        for index in 0..40u8 {
            offsets.push(data.len() as u8);
            data.extend([0xa2, index + 1, index + 1]);
        }
        offsets.push(data.len() as u8);
        data.extend([0x51, b'x']);
        let table = data.len() as u64;
        data.extend(&offsets);
        data.extend([0, 0, 0, 0, 0, 0, 1, 1]);
        data.extend((offsets.len() as u64).to_be_bytes());
        data.extend(0u64.to_be_bytes());
        data.extend(table.to_be_bytes());
        data
    }

    #[test]
    fn shared_references_cannot_expand_without_bound() {
        assert_eq!(parse(&doubling_list()).unwrap_err(), "too large once expanded");
    }

    #[test]
    fn deep_nesting_is_refused() {
        let xml = format!("<plist>{}{}</plist>", "<array>".repeat(100_000), "</array>".repeat(100_000));
        assert_eq!(parse(xml.as_bytes()).unwrap_err(), "nested too deeply");
    }

    #[test]
    fn reads_what_the_plist_crate_writes() {
        let mut info = Dictionary::new();
        info.insert("Text".into(), "Grüße".into());
        info.insert("Number".into(), Value::Integer((-5i64).into()));
        info.insert("Yes".into(), true.into());
        info.insert("Real".into(), Value::Real(1.5));
        info.insert("Data".into(), Value::Data(vec![1; 300]));
        info.insert("List".into(), Value::Array(vec!["a".into(), "b".into()]));
        info.insert("Date".into(), Value::Date(std::time::SystemTime::UNIX_EPOCH.into()));
        let mut binary = Vec::new();
        Value::Dictionary(info.clone()).to_writer_binary(&mut binary).unwrap();
        assert_eq!(parse_dictionary(&binary).unwrap(), info);
    }

    #[test]
    fn only_short_texts_count_as_text() {
        let mut info = Dictionary::new();
        info.insert("CFBundleDisplayName".into(), Value::Array(vec!["x".into(); 5]));
        info.insert("CFBundleName".into(), "Demo".into());
        assert_eq!(text(&info, &["CFBundleDisplayName", "CFBundleName"]), "Demo");
        info.insert("CFBundleName".into(), "x".repeat(1000).into());
        assert_eq!(text(&info, &["CFBundleName"]), "");
    }
}
