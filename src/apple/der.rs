//! The little DER (binary ASN.1) that certificates, signatures and .p12 files need.

pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OCTET_STRING: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const ENUMERATED: u8 = 0x0a;
pub const UTF8_STRING: u8 = 0x0c;
pub const UTC_TIME: u8 = 0x17;
pub const GENERALIZED_TIME: u8 = 0x18;
pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;

/// `[number]` around other values.
pub const fn context(number: u8) -> u8 {
    0xa0 | number
}

/// A value: its tag, its length and its content.
pub fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(content.len() + 6);
    output.push(tag);
    if content.len() < 128 {
        output.push(content.len() as u8);
    } else {
        let length = content.len().to_be_bytes();
        let used = &length[length.iter().position(|&byte| byte != 0).unwrap()..];
        output.push(0x80 | used.len() as u8);
        output.extend(used);
    }
    output.extend(content);
    output
}

pub fn sequence(items: &[&[u8]]) -> Vec<u8> {
    tlv(SEQUENCE, &items.concat())
}

/// A SET OF, whose members DER wants in byte order.
pub fn set(mut items: Vec<Vec<u8>>) -> Vec<u8> {
    items.sort();
    tlv(SET, &items.concat())
}

/// An object identifier such as "1.2.840.113549.1.7.2".
pub fn oid(dotted: &str) -> Vec<u8> {
    let numbers: Vec<u64> = dotted.split('.').map(|part| part.parse().expect("a valid OID")).collect();
    let mut content = Vec::new();
    for number in std::iter::once(numbers[0] * 40 + numbers[1]).chain(numbers[2..].iter().copied()) {
        let groups = (64 - number.max(1).leading_zeros()).div_ceil(7);
        for group in (0..groups).rev() {
            let bits = (number >> (group * 7)) as u8 & 0x7f;
            content.push(if group > 0 { bits | 0x80 } else { bits });
        }
    }
    tlv(OID, &content)
}

/// Reads values one after another. Lengths are checked against the data that is really there.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    data: &'a [u8],
}

pub struct Item<'a> {
    pub tag: u8,
    pub content: &'a [u8],
    /// The value including its tag and length.
    pub whole: &'a [u8],
}

impl<'a> Item<'a> {
    pub fn reader(&self) -> Reader<'a> {
        Reader::new(self.content)
    }

    /// A non-negative whole number that fits 64 bits.
    pub fn number(&self) -> Option<u64> {
        let digits = self.content.strip_prefix(&[0]).unwrap_or(self.content);
        let valid = self.tag == INTEGER && !self.content.is_empty() && self.content[0] < 0x80 && digits.len() <= 8;
        valid.then(|| digits.iter().fold(0, |value, &byte| value << 8 | byte as u64))
    }
}

#[allow(clippy::should_implement_trait)] // reads the next value, but is no iterator
impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    pub fn next(&mut self) -> Option<Item<'a>> {
        let (&tag, &first) = (self.data.first()?, self.data.get(1)?);
        let (length, start) = if first < 0x80 {
            (first as usize, 2)
        } else {
            let count = (first & 0x7f) as usize;
            if count == 0 || count > 4 {
                return None; // indefinite lengths are not DER
            }
            let bytes = self.data.get(2..2 + count)?;
            (bytes.iter().fold(0, |value, &byte| value << 8 | byte as usize), 2 + count)
        };
        let end = start.checked_add(length)?;
        let item = Item { tag, content: self.data.get(start..end)?, whole: &self.data[..end] };
        self.data = &self.data[end..];
        Some(item)
    }

    /// The next value, if it has this tag.
    pub fn expect(&mut self, tag: u8) -> Option<Item<'a>> {
        self.next().filter(|item| item.tag == tag)
    }

    /// The next value if it has this tag; otherwise nothing is consumed.
    pub fn optional(&mut self, tag: u8) -> Option<Item<'a>> {
        if self.data.first() == Some(&tag) { self.next() } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_long_values() {
        let value = tlv(OCTET_STRING, &[7; 300]);
        assert_eq!(value[..4], [OCTET_STRING, 0x82, 1, 44]);
        assert_eq!(Reader::new(&value).expect(OCTET_STRING).unwrap().content, [7; 300]);
        assert!(Reader::new(&value[..200]).next().is_none());
    }

    #[test]
    fn encodes_object_identifiers() {
        assert_eq!(oid("1.2.840.113635.100.9.1"), [6, 9, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x63, 0x64, 9, 1]);
    }
}
