//! The Apple Distribution certificate from the .p12, and the signatures made with its key.

use jiff::Timestamp;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, RSA_PKCS1_SHA256, RsaKeyPair};
use sha2::{Digest, Sha256};
use x509_parser::prelude::{FromDer, X509Certificate};

use super::der::{self, context, oid, sequence, set, tlv};
use super::pkcs12;

/// Apple's own certificates, which complete the chain when the .p12 holds only ours.
const APPLE_CERTIFICATES: [&str; 7] = [
    include_str!("../../certs/wwdrg2.pem"),
    include_str!("../../certs/wwdrg3.pem"),
    include_str!("../../certs/wwdrg4.pem"),
    include_str!("../../certs/wwdrg5.pem"),
    include_str!("../../certs/wwdrg6.pem"),
    include_str!("../../certs/root.pem"),
    include_str!("../../certs/rootg3.pem"),
];
const LONGEST_CHAIN: usize = 6;

enum Key {
    Rsa(Box<RsaKeyPair>),
    P256(Box<EcdsaKeyPair>),
}

pub struct SigningIdentity {
    pub team_id: String,
    pub serial_hex: String,
    pub common_name: String,
    pub expires: Timestamp,
    /// Our certificate and the ones that vouch for it, up to Apple's root.
    chain: Vec<Vec<u8>>,
    issuer: Vec<u8>,
    serial: Vec<u8>,
    key: Key,
}

/// The base64 content of a PEM file with this label.
pub fn pem_content(text: &str, label: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let start = format!("-----BEGIN {label}-----");
    let body = text.split_once(&start)?.1.split_once(&format!("-----END {label}-----"))?.0;
    let compact: String = body.split_whitespace().collect();
    base64::engine::general_purpose::STANDARD.decode(compact).ok()
}

fn parse(certificate: &[u8]) -> Result<X509Certificate<'_>, String> {
    X509Certificate::from_der(certificate).map(|(_, parsed)| parsed).map_err(|_| "Unreadable certificate".into())
}

impl SigningIdentity {
    pub fn from_p12(data: &[u8], password: &str) -> Result<SigningIdentity, String> {
        let file = pkcs12::read(data, password)?;
        let key = load_key(&file.key)?;
        let ours = file
            .certificates
            .iter()
            .find(|certificate| parse(certificate).is_ok_and(|parsed| key_matches(&key, &parsed)))
            .ok_or("The .p12 holds no certificate for its private key")?;
        let parsed = parse(ours)?;
        let first_text = |mut values: Box<dyn Iterator<Item = &x509_parser::x509::AttributeTypeAndValue> + '_>| {
            values.next().and_then(|value| value.as_str().ok()).unwrap_or_default().to_owned()
        };
        let team_id = first_text(Box::new(parsed.subject().iter_organizational_unit()));
        // The team ID becomes part of App IDs and file names.
        if team_id.is_empty() || !team_id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err("The certificate has no team identifier (OU); is it an Apple signing certificate?".into());
        }
        let chain = complete_chain(ours, &file.certificates);
        Ok(SigningIdentity {
            team_id,
            serial_hex: parsed.serial.to_str_radix(16).to_uppercase(),
            common_name: first_text(Box::new(parsed.subject().iter_common_name())),
            expires: Timestamp::from_second(parsed.validity().not_after.timestamp()).unwrap_or(Timestamp::MIN),
            issuer: parsed.issuer().as_raw().to_vec(),
            serial: tlv(der::INTEGER, parsed.raw_serial()),
            chain,
            key,
        })
    }

    pub fn certificate(&self) -> &[u8] {
        &self.chain[0]
    }

    /// The certificate that issued ours, when it is known.
    pub fn issuer_certificate(&self) -> Option<&[u8]> {
        self.chain.get(1).map(Vec::as_slice)
    }

    /// How many bytes a signature made by [`Self::sign_code`] takes at most.
    pub fn signature_size_limit(&self) -> usize {
        self.chain.iter().map(Vec::len).sum::<usize>() + self.issuer.len() + 4096
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        let random = SystemRandom::new();
        match &self.key {
            Key::Rsa(key) => {
                let mut signature = vec![0; key.public().modulus_len()];
                key.sign(&RSA_PKCS1_SHA256, &random, message, &mut signature).map_err(|_| "Signing failed")?;
                Ok(signature)
            }
            Key::P256(key) => Ok(key.sign(&random, message).map_err(|_| "Signing failed")?.as_ref().to_vec()),
        }
    }

    /// The signature block (CMS SignedData) over a program's code directory.
    ///
    /// The directory's hash is tied in twice more, in the two forms iOS looks for.
    pub fn sign_code(&self, directory: &[u8], hashes_plist: &[u8], hash: &[u8]) -> Result<Vec<u8>, String> {
        if self.chain.len() < 2 {
            return Err("No Apple intermediate certificate matches the signing certificate. \
                        Export the .p12 again with its certificate chain."
                .into());
        }
        let sha256 = oid("2.16.840.1.101.3.4.2.1");
        let data = oid("1.2.840.113549.1.7.1");
        let attribute = |kind: &str, value: Vec<u8>| sequence(&[&oid(kind), &set(vec![value])]);
        let now = Timestamp::now().strftime("%y%m%d%H%M%SZ").to_string();
        let attributes = set(vec![
            attribute("1.2.840.113549.1.9.3", data.clone()),
            attribute("1.2.840.113549.1.9.5", tlv(der::UTC_TIME, now.as_bytes())),
            attribute("1.2.840.113549.1.9.4", tlv(der::OCTET_STRING, &Sha256::digest(directory))),
            attribute("1.2.840.113635.100.9.1", tlv(der::OCTET_STRING, hashes_plist)),
            attribute("1.2.840.113635.100.9.2", sequence(&[&sha256, &tlv(der::OCTET_STRING, hash)])),
        ]);
        let signature = self.sign(&attributes)?;
        let algorithm = match self.key {
            Key::Rsa(_) => sequence(&[&oid("1.2.840.113549.1.1.1"), &tlv(der::NULL, &[])]),
            Key::P256(_) => sequence(&[&oid("1.2.840.10045.4.3.2")]),
        };
        // Signed as a SET, but stored under the tag [0].
        let mut stored_attributes = attributes;
        stored_attributes[0] = context(0);
        let version = tlv(der::INTEGER, &[1]);
        let signer = sequence(&[
            &version,
            &sequence(&[&self.issuer, &self.serial]),
            &sequence(&[&sha256]),
            &stored_attributes,
            &algorithm,
            &tlv(der::OCTET_STRING, &signature),
        ]);
        let mut certificates = set(self.chain.clone());
        certificates[0] = context(0);
        let signed = sequence(&[
            &version,
            &set(vec![sequence(&[&sha256])]),
            &sequence(&[&data]),
            &certificates,
            &set(vec![signer]),
        ]);
        Ok(sequence(&[&oid("1.2.840.113549.1.7.2"), &tlv(context(0), &signed)]))
    }
}

fn load_key(pkcs8: &[u8]) -> Result<Key, String> {
    if let Ok(key) = RsaKeyPair::from_pkcs8(pkcs8) {
        return Ok(Key::Rsa(Box::new(key)));
    }
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8, &SystemRandom::new())
        .map(|key| Key::P256(Box::new(key)))
        .map_err(|_| "The .p12 needs an RSA (2048 bits or more) or P-256 private key".into())
}

fn key_matches(key: &Key, certificate: &X509Certificate) -> bool {
    use ring::signature::KeyPair;
    let public: &[u8] = match key {
        Key::Rsa(key) => key.public_key().as_ref(),
        Key::P256(key) => key.public_key().as_ref(),
    };
    certificate.public_key().subject_public_key.data.as_ref() == public
}

/// Follow the issuers from our certificate up to a root, preferring certificates from the .p12.
fn complete_chain(ours: &[u8], from_file: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let apple = APPLE_CERTIFICATES.iter().filter_map(|text| pem_content(text, "CERTIFICATE"));
    let known: Vec<Vec<u8>> = from_file.iter().cloned().chain(apple).collect();
    let mut chain = vec![ours.to_vec()];
    while chain.len() < LONGEST_CHAIN {
        let Ok(last) = parse(chain.last().unwrap()) else { break };
        if last.issuer().as_raw() == last.subject().as_raw() {
            break;
        }
        let issuer = known.iter().find(|candidate| {
            !chain.contains(candidate)
                && parse(candidate).is_ok_and(|parsed| parsed.subject().as_raw() == last.issuer().as_raw())
        });
        match issuer {
            Some(issuer) => chain.push(issuer.clone()),
            None => break,
        }
    }
    chain
}
