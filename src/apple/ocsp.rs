//! Asking Apple whether a certificate was revoked (OCSP).

use std::time::Duration;

use sha1::{Digest, Sha1};
use x509_parser::prelude::{FromDer, GeneralName, ParsedExtension, X509Certificate};

use super::der::{self, Reader, SEQUENCE, context, oid, sequence, tlv};
use super::identity::SigningIdentity;

const LARGEST_ANSWER: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revocation {
    /// "valid", "revoked" or "unknown".
    pub state: &'static str,
    pub revoked_at: String,
}

impl Revocation {
    const UNKNOWN: Revocation = Revocation { state: "unknown", revoked_at: String::new() };
}

pub fn check(identity: &SigningIdentity) -> Revocation {
    ask(identity).unwrap_or_else(|| {
        log::warn!("Apple did not say whether the signing certificate is still valid");
        Revocation::UNKNOWN
    })
}

fn ask(identity: &SigningIdentity) -> Option<Revocation> {
    let (_, ours) = X509Certificate::from_der(identity.certificate()).ok()?;
    let (_, issuer) = X509Certificate::from_der(identity.issuer_certificate()?).ok()?;
    let url = responder(&ours)?;
    let id = sequence(&[
        &sequence(&[&oid("1.3.14.3.2.26"), &tlv(der::NULL, &[])]),
        &tlv(der::OCTET_STRING, &Sha1::digest(issuer.subject().as_raw())),
        &tlv(der::OCTET_STRING, &Sha1::digest(&issuer.public_key().subject_public_key.data)),
        &tlv(der::INTEGER, ours.raw_serial()),
    ]);
    let request = sequence(&[&sequence(&[&sequence(&[&sequence(&[&id])])])]);
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).max_redirects(0).build().into();
    let mut response = agent.post(&url).header("Content-Type", "application/ocsp-request").send(&request).ok()?;
    let answer = response.body_mut().with_config().limit(LARGEST_ANSWER).read_to_vec().ok()?;
    read_answer(&answer, ours.raw_serial())
}

fn responder(certificate: &X509Certificate) -> Option<String> {
    certificate.extensions().iter().find_map(|extension| {
        let ParsedExtension::AuthorityInfoAccess(access) = extension.parsed_extension() else { return None };
        access.accessdescs.iter().find_map(|entry| match &entry.access_location {
            GeneralName::URI(url) if entry.access_method.to_id_string() == "1.3.6.1.5.5.7.48.1" => {
                Some((*url).to_owned())
            }
            _ => None,
        })
    })
}

fn read_answer(answer: &[u8], serial: &[u8]) -> Option<Revocation> {
    let mut outer = Reader::new(answer).expect(SEQUENCE)?.reader();
    if outer.expect(der::ENUMERATED)?.content != [0] {
        return None;
    }
    let mut wrapped = outer.expect(context(0))?.reader().expect(SEQUENCE)?.reader();
    wrapped.expect(der::OID)?;
    let basic = wrapped.expect(der::OCTET_STRING)?.content;
    let mut data = Reader::new(basic).expect(SEQUENCE)?.reader().expect(SEQUENCE)?.reader();
    data.optional(context(0)); // version
    data.next()?; // who answered
    data.expect(der::GENERALIZED_TIME)?;
    let mut answers = data.expect(SEQUENCE)?.reader();
    while let Some(single) = answers.next() {
        let mut parts = single.reader();
        let mut id = parts.expect(SEQUENCE)?.reader();
        for _ in 0..3 {
            id.next()?; // hash algorithm and the issuer's hashes
        }
        if id.expect(der::INTEGER)?.content != serial {
            continue;
        }
        let status = parts.next()?;
        return Some(match status.tag {
            0x80 => Revocation { state: "valid", revoked_at: String::new() },
            0xa1 => {
                let moment = status.reader().expect(der::GENERALIZED_TIME)?.content;
                let moment = jiff::civil::DateTime::strptime("%Y%m%d%H%M%SZ", moment).ok()?;
                Revocation { state: "revoked", revoked_at: moment.strftime("%d %b %Y").to_string() }
            }
            _ => Revocation::UNKNOWN,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: Vec<u8>) -> Vec<u8> {
        let id = sequence(&[&sequence(&[]), &tlv(4, b"n"), &tlv(4, b"k"), &tlv(2, &[5])]);
        let time = tlv(der::GENERALIZED_TIME, b"20261201120000Z");
        let data = sequence(&[&tlv(context(1), &[]), &time, &sequence(&[&sequence(&[&id, &status, &time])])]);
        let basic = sequence(&[&data]);
        let wrapped = sequence(&[&oid("1.3.6.1.5.5.7.48.1.1"), &tlv(4, &basic)]);
        sequence(&[&tlv(der::ENUMERATED, &[0]), &tlv(context(0), &wrapped)])
    }

    #[test]
    fn reads_valid_and_revoked_answers() {
        assert_eq!(read_answer(&answer(vec![0x80, 0]), &[5]).unwrap().state, "valid");
        let revoked = tlv(0xa1, &tlv(der::GENERALIZED_TIME, b"20261104080910Z"));
        let result = read_answer(&answer(revoked), &[5]).unwrap();
        assert_eq!((result.state, result.revoked_at.as_str()), ("revoked", "04 Nov 2026"));
        assert_eq!(read_answer(&answer(vec![0x80, 0]), &[6]), None);
    }
}
