//! Self-hosted iOS app re-signing with working push notifications and over-the-air install.

pub mod apple;
pub mod archive;
pub mod config;
pub mod hashing;
pub mod ipa;
pub mod jobs;
pub mod library;
pub mod limits;
pub mod logging;
pub mod pipeline;
pub mod services;
pub mod signing;
pub mod splice;
pub mod web;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Random bytes as hexadecimal text.
pub fn random_hex(bytes: usize) -> String {
    hex::encode(random_bytes(bytes))
}

pub fn random_bytes(count: usize) -> Vec<u8> {
    let mut bytes = vec![0; count];
    let random = ring::rand::SystemRandom::new();
    ring::rand::SecureRandom::fill(&random, &mut bytes).expect("the operating system provides random numbers");
    bytes
}

/// Compare secrets without revealing through timing how much of them is right.
pub fn same_secret(a: &[u8], b: &[u8]) -> bool {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &random_bytes(32));
    ring::hmac::verify(&key, a, ring::hmac::sign(&key, b).as_ref()).is_ok()
}

/// `1 profile`, `2 profiles`.
pub fn count(number: usize, noun: &str) -> String {
    format!("{number} {noun}{}", if number == 1 { "" } else { "s" })
}

/// Split `items` into groups whose sizes stay within `budget`; an item above it gets its own group.
pub fn batches<T>(items: &[T], size: impl Fn(&T) -> u64, budget: u64) -> Vec<&[T]> {
    let mut groups = Vec::new();
    let (mut start, mut total) = (0, 0u64);
    for (index, item) in items.iter().enumerate() {
        let next = size(item);
        if index > start && total + next > budget {
            groups.push(&items[start..index]);
            (start, total) = (index, 0);
        }
        total += next;
    }
    if start < items.len() {
        groups.push(&items[start..]);
    }
    groups
}
