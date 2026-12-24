//! Reading a .p12 file: the signing certificate with its private key, protected by a password. Also
//! writing one, for certificates made here.
//!
//! The file itself says how often the password must be scrambled. A crafted one could ask for
//! billions of rounds, so every request is checked against a budget before the work starts.

use aes::cipher::{BlockModeDecrypt, InnerIvInit, KeyIvInit, block_padding::Pkcs7};
use ring::digest::{self, digest};
use ring::{hmac, pbkdf2};

use super::der::{self, Item, OCTET_STRING, OID, Reader, SEQUENCE, context};
use crate::limits;

pub struct KeyAndCertificates {
    /// The private key in PKCS#8 form.
    pub key: Vec<u8>,
    pub certificates: Vec<Vec<u8>>,
}

const DAMAGED: &str = "The .p12 file is damaged";
const WRONG_PASSWORD: &str = "The .p12 password is wrong";

struct Password<'a> {
    text: &'a str,
    /// Some tools treat an empty password as no text at all, others as an empty text.
    absent: bool,
    rounds_left: u64,
}

pub fn read(data: &[u8], password: &str) -> Result<KeyAndCertificates, String> {
    let mut password = Password { text: password, absent: false, rounds_left: limits::KEY_DERIVATION_ROUNDS_TOTAL };
    match parse(data, &mut password) {
        Err(error) if error == WRONG_PASSWORD && password.text.is_empty() => {
            password.absent = true;
            parse(data, &mut password)
        }
        result => result,
    }
}

/// A .p12 for our own private folder. Its password only proves that the file is whole; the key is not
/// encrypted, as the password would be stored right next to it.
pub fn write(key: &[u8], certificate: &[u8], password: &str) -> Result<Vec<u8>, String> {
    const ROUNDS: u16 = 2048;
    let inside = |content: &[u8]| der::tlv(context(0), content);
    let data =
        |content: &[u8]| der::sequence(&[&der::oid("1.2.840.113549.1.7.1"), &inside(&der::tlv(OCTET_STRING, content))]);
    let certificate =
        der::sequence(&[&der::oid("1.2.840.113549.1.9.22.1"), &inside(&der::tlv(OCTET_STRING, certificate))]);
    let bags = der::sequence(&[
        &der::sequence(&[&der::oid("1.2.840.113549.1.12.10.1.1"), &inside(key)]),
        &der::sequence(&[&der::oid("1.2.840.113549.1.12.10.1.3"), &inside(&certificate)]),
    ]);
    let safes = der::sequence(&[&data(&bags)]);

    let salt = crate::random_bytes::<16>();
    let mut password = Password { text: password, absent: false, rounds_left: limits::KEY_DERIVATION_ROUNDS_TOTAL };
    let mac_key = password.derive(&digest::SHA256, &salt, ROUNDS.into(), 3, 32)?;
    let mac = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &mac_key), &safes);
    let algorithm = der::sequence(&[&der::oid("2.16.840.1.101.3.4.2.1"), &der::tlv(der::NULL, &[])]);
    Ok(der::sequence(&[
        &der::tlv(der::INTEGER, &[3]),
        &data(&safes),
        &der::sequence(&[
            &der::sequence(&[&algorithm, &der::tlv(OCTET_STRING, mac.as_ref())]),
            &der::tlv(OCTET_STRING, &salt),
            &der::tlv(der::INTEGER, &ROUNDS.to_be_bytes()),
        ]),
    ]))
}

fn parse(data: &[u8], password: &mut Password) -> Result<KeyAndCertificates, String> {
    let mut file = Reader::new(data).expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    file.expect(der::INTEGER).ok_or(DAMAGED)?;
    let safes = plain_content(file.expect(SEQUENCE).ok_or(DAMAGED)?).ok_or(DAMAGED)?;
    let mac = file.optional(SEQUENCE).ok_or("The .p12 file has no password check")?;
    check_mac(mac, safes, password)?;

    let mut found = KeyAndCertificates { key: Vec::new(), certificates: Vec::new() };
    let mut contents = Reader::new(safes).expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    while let Some(safe) = contents.next() {
        let mut parts = safe.reader();
        let kind = parts.expect(OID).ok_or(DAMAGED)?.whole;
        if kind == der::oid("1.2.840.113549.1.7.1") {
            read_bags(plain_content(safe).ok_or(DAMAGED)?, password, &mut found)?;
        } else if kind == der::oid("1.2.840.113549.1.7.6") {
            let decrypted = decrypt_safe(parts, password)?;
            read_bags(&decrypted, password, &mut found)?;
        }
    }
    if found.key.is_empty() || found.certificates.is_empty() {
        return Err("The .p12 needs a certificate and private key".into());
    }
    Ok(found)
}

/// The bytes inside a ContentInfo that holds plain data.
fn plain_content<'a>(info: Item<'a>) -> Option<&'a [u8]> {
    let mut parts = info.reader();
    parts.expect(OID)?;
    Some(parts.expect(context(0))?.reader().expect(OCTET_STRING)?.content)
}

fn decrypt_safe(mut parts: Reader, password: &mut Password) -> Result<Vec<u8>, String> {
    let mut encrypted =
        parts.expect(context(0)).and_then(|content| content.reader().expect(SEQUENCE)).ok_or(DAMAGED)?.reader();
    encrypted.expect(der::INTEGER).ok_or(DAMAGED)?;
    let mut info = encrypted.expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    info.expect(OID).ok_or(DAMAGED)?;
    let algorithm = info.expect(SEQUENCE).ok_or(DAMAGED)?;
    let content = info.expect(0x80).ok_or(DAMAGED)?.content;
    decrypt(algorithm, content, password)
}

fn read_bags(data: &[u8], password: &mut Password, found: &mut KeyAndCertificates) -> Result<(), String> {
    let mut bags = Reader::new(data).expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    while let Some(bag) = bags.next() {
        let mut parts = bag.reader();
        let kind = parts.expect(OID).ok_or(DAMAGED)?.whole;
        let value = parts.expect(context(0)).ok_or(DAMAGED)?;
        if kind == der::oid("1.2.840.113549.1.12.10.1.1") {
            found.key = value.content.to_vec();
        } else if kind == der::oid("1.2.840.113549.1.12.10.1.2") {
            let mut protected = value.reader().expect(SEQUENCE).ok_or(DAMAGED)?.reader();
            let algorithm = protected.expect(SEQUENCE).ok_or(DAMAGED)?;
            let content = protected.expect(OCTET_STRING).ok_or(DAMAGED)?.content;
            found.key = decrypt(algorithm, content, password)?;
        } else if kind == der::oid("1.2.840.113549.1.12.10.1.3") {
            let mut certificate = value.reader().expect(SEQUENCE).ok_or(DAMAGED)?.reader();
            certificate.expect(OID).ok_or(DAMAGED)?;
            let content = certificate.expect(context(0)).ok_or(DAMAGED)?;
            found.certificates.push(content.reader().expect(OCTET_STRING).ok_or(DAMAGED)?.content.to_vec());
        }
    }
    Ok(())
}

impl Password<'_> {
    fn spend(&mut self, rounds: u64) -> Result<u32, String> {
        const TOO_MUCH: &str = "The .p12 asks for an unreasonable number of password rounds";
        if rounds == 0 || rounds > limits::KEY_DERIVATION_ROUNDS {
            return Err(TOO_MUCH.into());
        }
        self.rounds_left = self.rounds_left.checked_sub(rounds).ok_or(TOO_MUCH)?;
        Ok(rounds as u32)
    }

    /// The key derivation of PKCS#12 itself (RFC 7292, appendix B). `purpose`: 1 key, 2 IV, 3 MAC.
    fn derive(
        &mut self, hash: &'static digest::Algorithm, salt: &[u8], rounds: u64, purpose: u8, length: usize,
    ) -> Result<Vec<u8>, String> {
        let block = hash.block_len();
        let fill = |source: &[u8]| -> Vec<u8> {
            source.iter().copied().cycle().take(source.len().div_ceil(block) * block).collect()
        };
        let text: Vec<u8> = if self.absent {
            Vec::new()
        } else {
            self.text.encode_utf16().chain([0]).flat_map(u16::to_be_bytes).collect()
        };
        let mut input = [fill(salt), fill(&text)].concat();
        let mut output = Vec::new();
        while output.len() < length {
            let rounds = self.spend(rounds)?;
            let mut result = digest(hash, &[&vec![purpose; block][..], &input].concat());
            for _ in 1..rounds {
                result = digest(hash, result.as_ref());
            }
            output.extend_from_slice(result.as_ref());
            let addend: Vec<u8> = result.as_ref().iter().copied().cycle().take(block).collect();
            for chunk in input.chunks_mut(block) {
                let mut carry = 1u16;
                for (byte, add) in chunk.iter_mut().zip(&addend).rev() {
                    carry += *byte as u16 + *add as u16;
                    *byte = carry as u8;
                    carry >>= 8;
                }
            }
        }
        output.truncate(length);
        Ok(output)
    }
}

fn check_mac(mac: Item, data: &[u8], password: &mut Password) -> Result<(), String> {
    let mut parts = mac.reader();
    let mut digest = parts.expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    let kind = digest.expect(SEQUENCE).and_then(|kind| kind.reader().expect(OID)).ok_or(DAMAGED)?.whole;
    let expected = digest.expect(OCTET_STRING).ok_or(DAMAGED)?.content;
    let salt = parts.expect(OCTET_STRING).ok_or(DAMAGED)?.content;
    let rounds = match parts.next() {
        Some(rounds) => rounds.number().ok_or(DAMAGED)?,
        None => 1,
    };
    let (algorithm, key) = if kind == der::oid("1.3.14.3.2.26") {
        (hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, password.derive(&digest::SHA1_FOR_LEGACY_USE_ONLY, salt, rounds, 3, 20)?)
    } else if kind == der::oid("2.16.840.1.101.3.4.2.1") {
        (hmac::HMAC_SHA256, password.derive(&digest::SHA256, salt, rounds, 3, 32)?)
    } else if kind == der::oid("2.16.840.1.101.3.4.2.2") {
        (hmac::HMAC_SHA384, password.derive(&digest::SHA384, salt, rounds, 3, 48)?)
    } else if kind == der::oid("2.16.840.1.101.3.4.2.3") {
        (hmac::HMAC_SHA512, password.derive(&digest::SHA512, salt, rounds, 3, 64)?)
    } else {
        return Err("The .p12 uses an unsupported password check".into());
    };
    hmac::verify(&hmac::Key::new(algorithm, &key), data, expected).map_err(|_| WRONG_PASSWORD.into())
}

fn decrypt(algorithm: Item, data: &[u8], password: &mut Password) -> Result<Vec<u8>, String> {
    let mut parts = algorithm.reader();
    let kind = parts.expect(OID).ok_or(DAMAGED)?.whole;
    let mut parameters = parts.expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    if kind == der::oid("1.2.840.113549.1.5.13") {
        return decrypt_modern(parameters, data, password);
    }
    let salt = parameters.expect(OCTET_STRING).ok_or(DAMAGED)?.content;
    let rounds = parameters.next().and_then(|rounds| rounds.number()).ok_or(DAMAGED)?;
    let mut derive =
        |purpose, length| password.derive(&digest::SHA1_FOR_LEGACY_USE_ONLY, salt, rounds, purpose, length);
    let iv = derive(2, 8)?;
    // The old ciphers "openssl pkcs12 -legacy" and older macOS versions use.
    if kind == der::oid("1.2.840.113549.1.12.1.3") {
        unpad(cbc::Decryptor::<des::TdesEde3>::new_from_slices(&derive(1, 24)?, &iv), data)
    } else if kind == der::oid("1.2.840.113549.1.12.1.4") {
        unpad(cbc::Decryptor::<des::TdesEde2>::new_from_slices(&derive(1, 16)?, &iv), data)
    } else if kind == der::oid("1.2.840.113549.1.12.1.5") || kind == der::oid("1.2.840.113549.1.12.1.6") {
        let length = if kind == der::oid("1.2.840.113549.1.12.1.5") { 16 } else { 5 };
        let cipher = rc2::Rc2::new_with_eff_key_len(&derive(1, length)?, length * 8);
        unpad(cbc::Decryptor::<rc2::Rc2>::inner_iv_slice_init(cipher, &iv), data)
    } else {
        Err("The .p12 uses an unsupported encryption".into())
    }
}

/// PBES2: PBKDF2 with AES or Triple DES.
fn decrypt_modern(mut parameters: Reader, data: &[u8], password: &mut Password) -> Result<Vec<u8>, String> {
    let mut derivation = parameters.expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    if derivation.expect(OID).ok_or(DAMAGED)?.whole != der::oid("1.2.840.113549.1.5.12") {
        return Err("The .p12 uses an unsupported key derivation".into());
    }
    let mut details = derivation.expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    let salt = details.expect(OCTET_STRING).ok_or(DAMAGED)?.content;
    let rounds = details.next().and_then(|rounds| rounds.number()).ok_or(DAMAGED)?;
    details.optional(der::INTEGER);
    let function = details.optional(SEQUENCE).and_then(|function| function.reader().expect(OID)).map(|oid| oid.whole);
    let hash = match function {
        None => pbkdf2::PBKDF2_HMAC_SHA1,
        Some(oid) if oid == der::oid("1.2.840.113549.2.7") => pbkdf2::PBKDF2_HMAC_SHA1,
        Some(oid) if oid == der::oid("1.2.840.113549.2.9") => pbkdf2::PBKDF2_HMAC_SHA256,
        Some(oid) if oid == der::oid("1.2.840.113549.2.10") => pbkdf2::PBKDF2_HMAC_SHA384,
        Some(oid) if oid == der::oid("1.2.840.113549.2.11") => pbkdf2::PBKDF2_HMAC_SHA512,
        Some(_) => return Err("The .p12 uses an unsupported key derivation".into()),
    };
    let mut cipher = parameters.expect(SEQUENCE).ok_or(DAMAGED)?.reader();
    let kind = cipher.expect(OID).ok_or(DAMAGED)?.whole;
    let iv = cipher.expect(OCTET_STRING).ok_or(DAMAGED)?.content;
    let mut derive = |length: usize| -> Result<Vec<u8>, String> {
        let rounds = std::num::NonZeroU32::new(password.spend(rounds)?).ok_or(DAMAGED)?;
        let mut key = vec![0; length];
        pbkdf2::derive(hash, rounds, salt, password.text.as_bytes(), &mut key);
        Ok(key)
    };
    if kind == der::oid("2.16.840.1.101.3.4.1.42") {
        unpad(cbc::Decryptor::<aes::Aes256>::new_from_slices(&derive(32)?, iv), data)
    } else if kind == der::oid("2.16.840.1.101.3.4.1.22") {
        unpad(cbc::Decryptor::<aes::Aes192>::new_from_slices(&derive(24)?, iv), data)
    } else if kind == der::oid("2.16.840.1.101.3.4.1.2") {
        unpad(cbc::Decryptor::<aes::Aes128>::new_from_slices(&derive(16)?, iv), data)
    } else if kind == der::oid("1.2.840.113549.3.7") {
        unpad(cbc::Decryptor::<des::TdesEde3>::new_from_slices(&derive(24)?, iv), data)
    } else {
        Err("The .p12 uses an unsupported encryption".into())
    }
}

fn unpad<C: BlockModeDecrypt, E>(cipher: Result<C, E>, data: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = cipher.map_err(|_| DAMAGED)?;
    cipher.decrypt_padded_vec::<Pkcs7>(data).map_err(|_| WRONG_PASSWORD.into())
}
