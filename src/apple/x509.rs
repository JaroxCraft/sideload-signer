//! The few things we need to know from a certificate.

use jiff::Timestamp;
use jiff::civil::DateTime;

use super::der::{self, Item, OID, Reader, SEQUENCE, SET, context, oid};

pub struct Certificate<'a> {
    /// Who issued it and whom it names, as stored.
    pub issuer: &'a [u8],
    pub subject: &'a [u8],
    pub serial: &'a [u8],
    pub public_key: &'a [u8],
    pub expires: Timestamp,
    /// Where to ask whether it was revoked.
    pub ocsp_url: Option<&'a str>,
}

impl<'a> Certificate<'a> {
    pub fn parse(data: &'a [u8]) -> Option<Certificate<'a>> {
        let mut parts = Reader::new(data).expect(SEQUENCE)?.reader().expect(SEQUENCE)?.reader();
        parts.optional(context(0)); // version
        let serial = parts.expect(der::INTEGER)?.content;
        parts.expect(SEQUENCE)?; // signature algorithm
        let issuer = parts.expect(SEQUENCE)?.whole;
        let mut validity = parts.expect(SEQUENCE)?.reader();
        validity.next()?;
        let expires = moment(validity.next()?)?;
        let subject = parts.expect(SEQUENCE)?.whole;
        let mut key = parts.expect(SEQUENCE)?.reader();
        key.expect(SEQUENCE)?;
        let public_key = key.expect(der::BIT_STRING)?.content.get(1..)?; // after the count of unused bits
        let extensions = std::iter::from_fn(|| parts.next()).find(|part| part.tag == context(3));
        let ocsp_url = extensions.and_then(|part| ocsp_url(part.reader().expect(SEQUENCE)?.reader()));
        Some(Certificate { issuer, subject, serial, public_key, expires, ocsp_url })
    }

    /// A part of the subject, such as "2.5.4.3" for the common name.
    pub fn name(&self, kind: &str) -> String {
        let kind = oid(kind);
        let mut parts = Reader::new(self.subject).expect(SEQUENCE).map(|subject| subject.reader());
        std::iter::from_fn(|| parts.as_mut()?.expect(SET)?.reader().expect(SEQUENCE))
            .find_map(|part| {
                let mut part = part.reader();
                (part.expect(OID)?.whole == kind).then_some(())?;
                Some(String::from_utf8_lossy(part.next()?.content).into_owned())
            })
            .unwrap_or_default()
    }
}

fn moment(item: Item) -> Option<Timestamp> {
    let format = if item.tag == der::UTC_TIME { "%y%m%d%H%M%SZ" } else { "%Y%m%d%H%M%SZ" };
    let moment = DateTime::strptime(format, item.content).ok()?;
    Some(moment.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?.timestamp())
}

fn ocsp_url<'a>(mut extensions: Reader<'a>) -> Option<&'a str> {
    let access = std::iter::from_fn(|| extensions.next()).find_map(|extension| {
        let mut parts = extension.reader();
        (parts.expect(OID)?.whole == oid("1.3.6.1.5.5.7.1.1")).then_some(())?;
        std::iter::from_fn(|| parts.next()).find(|part| part.tag == der::OCTET_STRING)
    })?;
    let mut entries = access.reader().expect(SEQUENCE)?.reader();
    std::iter::from_fn(|| entries.next()).find_map(|entry| {
        let mut parts = entry.reader();
        let is_ocsp = parts.expect(OID)?.whole == oid("1.3.6.1.5.5.7.48.1");
        let address = parts.next().filter(|part| is_ocsp && part.tag == 0x86)?;
        std::str::from_utf8(address.content).ok()
    })
}
