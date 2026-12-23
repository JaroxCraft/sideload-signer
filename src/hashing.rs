//! SHA-1 and SHA-256 for code signatures.
//!
//! A signature holds the SHA-256 hash of every 4 KB page of a program. Pages do not depend on each
//! other, so on processors without SHA instructions eight are hashed at once in vector registers.

use rayon::prelude::*;
use ring::digest::{Context, SHA1_FOR_LEGACY_USE_ONLY, SHA256, digest};

pub const PAGE: usize = 4096;
const LANES: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Hashes {
    pub sha1: [u8; 20],
    pub sha256: [u8; 32],
}

impl Hashes {
    pub fn of(data: &[u8]) -> Hashes {
        let mut hasher = Hasher::new();
        hasher.update(data);
        hasher.finish()
    }
}

/// Both hashes of data that arrives in pieces.
#[derive(Clone)]
pub struct Hasher {
    sha1: Context,
    sha256: Context,
}

impl Hasher {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Hasher {
        Hasher { sha1: Context::new(&SHA1_FOR_LEGACY_USE_ONLY), sha256: Context::new(&SHA256) }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.sha1.update(data);
        self.sha256.update(data);
    }

    pub fn finish(self) -> Hashes {
        const SIZES: &str = "SHA-1 has 20 bytes, SHA-256 has 32";
        Hashes {
            sha1: self.sha1.finish().as_ref().try_into().expect(SIZES),
            sha256: self.sha256.finish().as_ref().try_into().expect(SIZES),
        }
    }
}

const PAGES_PER_TASK: usize = 256;

/// The hash of every page, computed on all cores.
pub fn hash_pages(code: &[u8]) -> Vec<u8> {
    let hash = |pages: &[u8]| {
        let mut hasher = PageHasher::with_capacity(pages.len());
        hasher.update(pages);
        hasher.finish()
    };
    code.par_chunks(PAGE * PAGES_PER_TASK).map(hash).collect::<Vec<_>>().concat()
}

/// The hashes of every page of a program that arrives in pieces.
#[derive(Default)]
pub struct PageHasher {
    waiting: Vec<u8>,
    hashes: Vec<u8>,
}

impl PageHasher {
    pub fn with_capacity(bytes: usize) -> PageHasher {
        PageHasher { waiting: Vec::with_capacity(PAGE * LANES), hashes: Vec::with_capacity(bytes.div_ceil(PAGE) * 32) }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        const GROUP: usize = PAGE * LANES;
        if !self.waiting.is_empty() {
            let (now, rest) = data.split_at(data.len().min(GROUP - self.waiting.len()));
            self.waiting.extend_from_slice(now);
            data = rest;
            if self.waiting.len() < GROUP {
                return;
            }
            let full = std::mem::take(&mut self.waiting);
            self.group(&full);
            self.waiting = full;
            self.waiting.clear();
        }
        let (groups, rest) = data.as_chunks::<GROUP>();
        groups.iter().for_each(|group| self.group(group));
        self.waiting.extend_from_slice(rest);
    }

    /// All hashes in a row, 32 bytes each.
    pub fn finish(mut self) -> Vec<u8> {
        let rest = std::mem::take(&mut self.waiting);
        rest.chunks(PAGE).for_each(|page| self.single(page));
        self.hashes
    }

    fn single(&mut self, page: &[u8]) {
        self.hashes.extend_from_slice(digest(&SHA256, page).as_ref());
    }

    /// Eight whole pages.
    fn group(&mut self, pages: &[u8]) {
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") && !is_x86_feature_detected!("sha") {
            // SAFETY: the processor supports AVX2, as just checked.
            unsafe { vector::hash_pages(pages, &mut self.hashes) };
            return;
        }
        pages.chunks(PAGE).for_each(|page| self.single(page));
    }
}

#[cfg(target_arch = "x86_64")]
mod vector {
    use std::arch::x86_64::*;

    use super::{LANES, PAGE};

    const CONSTANTS: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    const START: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];

    macro_rules! xor3 {
        ($a:expr, $b:expr, $c:expr) => {
            _mm256_xor_si256(_mm256_xor_si256($a, $b), $c)
        };
    }
    macro_rules! rotl {
        ($value:expr, $bits:literal) => {{
            let value = $value;
            _mm256_or_si256(_mm256_slli_epi32::<$bits>(value), _mm256_srli_epi32::<{ 32 - $bits }>(value))
        }};
    }
    macro_rules! sum {
        ($first:expr $(, $rest:expr)+) => {{
            let mut total = $first;
            $(total = _mm256_add_epi32(total, $rest);)+
            total
        }};
    }

    #[target_feature(enable = "avx2")]
    fn splat(value: u32) -> __m256i {
        _mm256_set1_epi32(value as i32)
    }

    /// Word `index` of a 64-byte block from each of the eight pages.
    #[target_feature(enable = "avx2")]
    fn words(pages: &[u8], block: usize, index: usize) -> __m256i {
        let word = |lane: usize| {
            let at = lane * PAGE + block * 64 + index * 4;
            i32::from_be_bytes([pages[at], pages[at + 1], pages[at + 2], pages[at + 3]])
        };
        _mm256_setr_epi32(word(0), word(1), word(2), word(3), word(4), word(5), word(6), word(7))
    }

    /// The first 16 message words of a block. After the page's own 64 blocks comes one with the length.
    #[target_feature(enable = "avx2")]
    fn message(pages: &[u8], block: usize) -> [__m256i; 16] {
        let mut message = [_mm256_setzero_si256(); 16];
        if block < PAGE / 64 {
            for (index, word) in message.iter_mut().enumerate() {
                *word = words(pages, block, index);
            }
        } else {
            message[0] = splat(0x8000_0000);
            message[15] = splat(PAGE as u32 * 8);
        }
        message
    }

    #[target_feature(enable = "avx2")]
    fn append(state: &[__m256i; 8], output: &mut Vec<u8>) {
        let mut lanes = [[0u32; LANES]; 8];
        for (vector, lane) in state.iter().zip(&mut lanes) {
            // SAFETY: a lane array is exactly as large as a vector, and the store needs no alignment.
            unsafe { _mm256_storeu_si256(lane.as_mut_ptr().cast(), *vector) };
        }
        for lane in 0..LANES {
            lanes.iter().for_each(|word| output.extend_from_slice(&word[lane].to_be_bytes()));
        }
    }

    #[target_feature(enable = "avx2")]
    pub fn hash_pages(pages: &[u8], hashes: &mut Vec<u8>) {
        assert_eq!(pages.len(), PAGE * LANES);
        let mut state = START.map(|word| splat(word));
        for block in 0..=PAGE / 64 {
            compress(&mut state, message(pages, block));
        }
        append(&state, hashes);
    }

    #[target_feature(enable = "avx2")]
    fn compress(state: &mut [__m256i; 8], mut w: [__m256i; 16]) {
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (index, constant) in CONSTANTS.iter().enumerate() {
            let slot = index % 16;
            if index >= 16 {
                let (early, late) = (w[(index + 1) % 16], w[(index + 14) % 16]);
                let small0 = xor3!(rotl!(early, 25), rotl!(early, 14), _mm256_srli_epi32::<3>(early));
                let small1 = xor3!(rotl!(late, 15), rotl!(late, 13), _mm256_srli_epi32::<10>(late));
                w[slot] = sum!(w[slot], small0, w[(index + 9) % 16], small1);
            }
            let big1 = xor3!(rotl!(e, 26), rotl!(e, 21), rotl!(e, 7));
            let choice = _mm256_xor_si256(_mm256_and_si256(e, f), _mm256_andnot_si256(e, g));
            let first = sum!(h, big1, choice, splat(*constant), w[slot]);
            let big0 = xor3!(rotl!(a, 30), rotl!(a, 19), rotl!(a, 10));
            let majority = _mm256_or_si256(_mm256_and_si256(a, b), _mm256_and_si256(c, _mm256_or_si256(a, b)));
            (h, g, f, e) = (g, f, e, _mm256_add_epi32(d, first));
            (d, c, b, a) = (c, b, a, sum!(first, big0, majority));
        }
        for (word, new) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *word = _mm256_add_epi32(*word, new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_hashes_match_one_by_one_hashing() {
        let data: Vec<u8> = (0..PAGE * 21 + 777).map(|index| (index * 31 % 251) as u8 ^ (index >> 9) as u8).collect();
        for step in [1000, PAGE, 100_000, data.len()] {
            let mut pages = PageHasher::with_capacity(data.len());
            data.chunks(step).for_each(|piece| pages.update(piece));
            let expected: Vec<u8> = data.chunks(PAGE).flat_map(|page| Hashes::of(page).sha256).collect();
            assert_eq!(pages.finish(), expected);
        }
    }
}
